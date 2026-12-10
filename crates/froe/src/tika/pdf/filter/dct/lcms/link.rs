//! `cmscnvrt.c` (`DefaultICCintents` and what it calls) and the parts of
//! `cmssamp.c` black point compensation reaches: the pipeline that links
//! a chain of profiles.

use super::interpolate::TRILINEAR;
use super::lut::{is_matrix_shaper, read_device_link, read_input, read_output};
use super::number::space;
use super::pipeline::{Data, Pipeline, Stage};
use super::profile::{ABSTRACT_CLASS, LINK_CLASS, NAMED_CLASS, Profile};
use super::signal;
use super::transform::{Format, Purpose, create};

/// A profile of a chain: one of the caller's, or the built-in `Lab`
/// identity (`cmsCreateLab2Profile`).
pub(super) enum Link<'a> {
    /// A profile read from memory.
    Profile(&'a mut Profile),
    /// The abstract `Lab` v2.1 identity profile.
    Lab,
}

impl Link<'_> {
    /// `cmsGetDeviceClass`.
    pub(super) fn class(&self) -> u32 {
        match self {
            Self::Profile(profile) => profile.class,
            Self::Lab => ABSTRACT_CLASS,
        }
    }

    /// `cmsGetColorSpace`.
    pub(super) fn color_space(&self) -> u32 {
        match self {
            Self::Profile(profile) => profile.color_space,
            Self::Lab => space::LAB,
        }
    }

    /// `cmsGetPCS`.
    pub(super) fn pcs(&self) -> u32 {
        match self {
            Self::Profile(profile) => profile.pcs,
            Self::Lab => space::LAB,
        }
    }

    /// `cmsGetEncodedICCversion`.
    fn version(&self) -> u32 {
        match self {
            Self::Profile(profile) => profile.encoded_version(),
            Self::Lab => 0x0210_0000,
        }
    }

    /// `cmsReadTag` for its side effects: a built-in profile's tags are
    /// sound.
    pub(super) fn touch_tag(&mut self, signature: u32) {
        if let Self::Profile(profile) = self {
            profile.read_tag(signature);
        }
    }

    /// `cmsIsTag`.
    pub(super) fn has_tag(&self, signature: u32) -> bool {
        match self {
            Self::Profile(profile) => profile.has_tag(signature),
            Self::Lab => false,
        }
    }
}

/// `GetXFormColorSpaces`: the entry and exit spaces of the chain.
pub(super) fn chain_spaces(chain: &[Link<'_>]) -> (u32, u32) {
    let mut post = chain[0].color_space();
    let mut entry = post;
    for (index, link) in chain.iter().enumerate() {
        let is_input = post != space::XYZ && post != space::LAB;
        let (input, output) = if link.class() == NAMED_CLASS {
            (
                space::ONE_COLOR,
                if chain.len() > 1 {
                    link.pcs()
                } else {
                    link.color_space()
                },
            )
        } else if is_input || link.class() == LINK_CLASS {
            (link.color_space(), link.pcs())
        } else {
            (link.pcs(), link.color_space())
        };
        if index == 0 {
            entry = input;
        }
        post = output;
    }
    (entry, post)
}

/// `ColorSpaceIsCompatible`.
fn compatible(a: u32, b: u32) -> bool {
    a == b
        || matches!(
            (a, b),
            (space::FOUR_COLOR, space::CMYK)
                | (space::CMYK, space::FOUR_COLOR)
                | (space::XYZ, space::LAB)
                | (space::LAB, space::XYZ)
        )
}

/// `AddConversion` with no black point compensation to add (an empty
/// layer: the matrix stages never go in).
fn add_conversion(result: &mut Pipeline, from: u32, to: u32) -> bool {
    match (from, to) {
        (space::XYZ, space::XYZ) | (space::LAB, space::LAB) => true,
        (space::XYZ, space::LAB) => result.append(Some(Stage::xyz_to_lab())),
        (space::LAB, space::XYZ) => result.append(Some(Stage::lab_to_xyz())),
        (space::XYZ | space::LAB, _) => false,
        _ => from == to,
    }
}

/// `_cmsLinkProfiles` and `DefaultICCintents` for one intent across the
/// chain, with black point compensation only where v4 forces it.
pub(super) fn link(chain: &mut [Link<'_>], intent: u32) -> Option<Pipeline> {
    let forced: Vec<bool> = chain
        .iter()
        .map(|link| (intent == 0 || intent == 2) && link.version() >= 0x0400_0000)
        .collect();
    let mut result = Pipeline::new(0, 0)?;
    let mut current = chain[0].color_space();
    for index in 0..chain.len() {
        let class = chain[index].class();
        let device_link = class == LINK_CLASS || class == ABSTRACT_CLASS;
        let is_input = if index == 0 && !device_link {
            true
        } else {
            current != space::XYZ && current != space::LAB
        };
        let (input, output) = if is_input || device_link {
            (chain[index].color_space(), chain[index].pcs())
        } else {
            (chain[index].pcs(), chain[index].color_space())
        };
        if !compatible(input, current) {
            signal(9, "ColorSpace mismatch");
            return None;
        }
        let lut = if device_link || (class == NAMED_CLASS && chain.len() == 1) {
            let lut = match &mut chain[index] {
                Link::Profile(profile) => read_device_link(profile, intent)?,
                Link::Lab => lab_identity()?,
            };
            // An abstract profile past the first computes a conversion
            // with black point compensation only where `BPC[i]` is set,
            // which never happens for these (v2.1 `Lab`, or an intent
            // with no compensation for v4).
            if !add_conversion(&mut result, current, input) {
                return None;
            }
            lut
        } else if is_input {
            let Link::Profile(profile) = &mut chain[index] else {
                return None;
            };
            read_input(profile, intent)?
        } else {
            let lut = {
                let Link::Profile(profile) = &mut chain[index] else {
                    return None;
                };
                read_output(profile, intent)?
            };
            if forced[index] {
                compensate(chain, index);
            }
            if !add_conversion(&mut result, current, input) {
                return None;
            }
            lut
        };
        if !result.concatenate(&lut) {
            return None;
        }
        current = output;
    }
    Some(result)
}

/// The pipeline `_cmsReadDevicelinkLUT` reads from the built-in `Lab`
/// profile: its `lut16` identity CLUT between the v4/v2 encodings.
fn lab_identity() -> Option<Pipeline> {
    let mut lut = Pipeline::new(3, 3)?;
    let mut table = Stage::identity_table(3)?;
    if let Data::Table16(_, params) = &mut table.data {
        let flags = params.flags | TRILINEAR;
        params.set_flags(flags);
    }
    let ok = lut.append(Some(Stage::lab_v4_to_v2()))
        && lut.append(Some(table))
        && lut.append(Some(Stage::lab_v2_to_v4()));
    ok.then_some(lut)
}

/// What `ComputeConversion`'s black point compensation does to the
/// profiles: `cmsDetectBlackPoint` of the previous one (only ever the
/// built-in sRGB, which it cannot change) and
/// `cmsDetectDestinationBlackPoint` of this one. The points themselves
/// never matter here, as nothing reads the values the transform gives.
/// Compensation is only ever forced for a v4 profile under the
/// perceptual or saturation intent, whose destination black point is
/// the darker colorant of a matrix shaper and a constant otherwise.
fn compensate(chain: &mut [Link<'_>], index: usize) {
    let Link::Profile(profile) = &mut chain[index] else {
        return;
    };
    let class = profile.class;
    if class == LINK_CLASS || class == ABSTRACT_CLASS || class == NAMED_CLASS {
        return;
    }
    if is_matrix_shaper(profile) {
        darker_colorant(profile);
    }
}

/// `BlackPointAsDarkerColorant(profile, INTENT_RELATIVE_COLORIMETRIC)` of
/// a matrix-shaper profile: the transform to the built-in `Lab` profile
/// it builds, for what that reads and signals.
fn darker_colorant(profile: &mut Profile) {
    let color_space = profile.color_space;
    let Some((_, channels)) = super::pcs::black_point_by_space(color_space) else {
        return;
    };
    let input = Format {
        channels: space::channels_of(color_space) as usize,
        bytes: 2,
        pixel_type: space::pixel_type(color_space),
    };
    if channels != input.channels {
        return;
    }
    let output = Format {
        channels: 3,
        bytes: 0,
        pixel_type: space::pixel_type(space::LAB),
    };
    let mut chain = [Link::Profile(profile), Link::Lab];
    let _ = create(&mut chain, 1, input, output, Purpose::BlackPoint);
}
