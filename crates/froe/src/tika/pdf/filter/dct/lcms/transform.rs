//! `cmsxform.c`: `cmsCreateExtendedTransform` over the chains the JDK
//! builds, and applying an 8-bit RGB transform to samples.

use super::link::{Link, chain_spaces, link};
use super::number::{from_8_to_16, from_16_to_8, space};
use super::optimize::{Evaluator, optimize};
use super::profile::{LINK_CLASS, Profile};
use super::{begin, finish, signal};

/// `cmsSigMediaWhitePointTag`.
const WHITE_POINT: u32 = 0x7774_7074;
/// `cmsSigColorantTableTag`.
const COLORANT_TABLE: u32 = 0x636C_7274;
/// `cmsSigColorantTableOutTag`.
const COLORANT_TABLE_OUT: u32 = 0x636C_6F74;
/// `PT_Lab`.
const PT_LAB: u32 = 10;
/// `PT_LabV2`.
const PT_LAB_V2: u32 = 30;

/// The parts of a pixel format word the transforms look at.
#[derive(Clone, Copy)]
pub(super) struct Format {
    /// `T_CHANNELS`.
    pub(super) channels: usize,
    /// `T_BYTES`.
    pub(super) bytes: u32,
    /// `T_COLORSPACE`: 0 for `PT_ANY`.
    pub(super) pixel_type: u32,
}

/// What a transform is built for, which decides whether its pipeline
/// is optimised and evaluated.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Purpose {
    /// `ColorSpace.fromRGB`: only whether it can be built matters.
    FromRgb,
    /// `ColorConvertOp` on 8-bit samples.
    Pixels,
    /// `BlackPointAsDarkerColorant` (`cmsFLAGS_NOOPTIMIZE`).
    BlackPoint,
}

/// `IsProperColorSpace`.
fn proper(signature: u32, format: Format) -> bool {
    let wanted = format.pixel_type;
    let actual = space::pixel_type(signature);
    if wanted == 0 {
        return format.channels == space::channels_of(signature) as usize;
    }
    wanted == actual
        || (wanted == PT_LAB_V2 && actual == PT_LAB)
        || (wanted == PT_LAB && actual == PT_LAB_V2)
}

/// `cmsCreateExtendedTransform` with one intent across the chain and no
/// flags beyond the purpose's: `None` when it cannot be built, else the
/// evaluator for [`Purpose::Pixels`].
#[expect(
    clippy::option_option,
    reason = "failing to build differs from building what nothing evaluates"
)]
pub(super) fn create(
    chain: &mut [Link<'_>],
    intent: u32,
    input: Format,
    output: Format,
    purpose: Purpose,
) -> Option<Option<Evaluator>> {
    let (entry, exit) = chain_spaces(chain);
    if !proper(entry, input) {
        signal(9, "Wrong input color space on transform");
        return None;
    }
    if !proper(exit, output) {
        signal(9, "Wrong output color space on transform");
        return None;
    }
    let Some(lut) = link(chain, intent) else {
        signal(13, "Couldn't link the profiles");
        return None;
    };
    if space::channels_of_color_space(entry) != lut.inputs as i32
        || space::channels_of_color_space(exit) != lut.outputs as i32
    {
        signal(13, "Channel count doesn't match. Profile is corrupted");
        return None;
    }
    let evaluator = (purpose == Purpose::Pixels).then(|| optimize(lut, input, output));
    let last = chain.len() - 1;
    chain[0].touch_tag(WHITE_POINT);
    chain[last].touch_tag(WHITE_POINT);
    if chain[0].has_tag(COLORANT_TABLE) {
        chain[0].touch_tag(COLORANT_TABLE);
    }
    let out_table = if chain[last].class() == LINK_CLASS {
        COLORANT_TABLE_OUT
    } else {
        COLORANT_TABLE
    };
    if chain[last].has_tag(out_table) {
        chain[last].touch_tag(out_table);
    }
    Some(evaluator)
}

/// The built-in sRGB profile (`sRGB.pf` of the JDK).
fn srgb() -> Profile {
    Profile::open(include_bytes!("sRGB.pf")).expect("the JDK's sRGB profile opens")
}

/// The `LCMS error ..` message a native call left, if any.
fn outcome<T>(value: Option<T>) -> Result<T, String> {
    match (finish(), value) {
        (Some(message), _) => Err(message),
        (None, Some(value)) => Ok(value),
        (None, None) => Err(String::from("Cannot get color transform")),
    }
}

/// The transform `ColorConvertOp` builds from a profile to sRGB for
/// 8-bit RGB samples.
pub(crate) struct Transform {
    /// The optimised pipeline.
    evaluator: Evaluator,
}

impl Transform {
    /// `LCMS.createNativeTransform([profile, sRGB], intent)` with
    /// 3-channel 8-bit formats: the intent is relative colorimetric for an
    /// output (`prtr`) profile and perceptual otherwise. The error is the
    /// `CMMException` message.
    pub(crate) fn to_srgb(profile: &mut Profile) -> Result<Self, String> {
        begin();
        let intent = u32::from(profile.class == super::profile::OUTPUT_CLASS);
        let mut srgb = srgb();
        let format = Format {
            channels: 3,
            bytes: 1,
            pixel_type: 0,
        };
        let mut chain = [Link::Profile(profile), Link::Profile(&mut srgb)];
        let evaluator = create(&mut chain, intent, format, format, Purpose::Pixels).flatten();
        outcome(evaluator).map(|evaluator| Self { evaluator })
    }

    /// `cmsDoTransform` over interleaved 8-bit triples.
    pub(crate) fn apply(&self, samples: &mut [u8]) {
        for pixel in samples.chunks_exact_mut(3) {
            let input = [
                from_8_to_16(pixel[0]),
                from_8_to_16(pixel[1]),
                from_8_to_16(pixel[2]),
            ];
            let mut output = [0u16; 16];
            self.evaluator.evaluate(&input, &mut output);
            for (sample, value) in pixel.iter_mut().zip(output) {
                *sample = from_16_to_8(value);
            }
        }
    }
}

impl Profile {
    /// `LCMS.loadProfileNative`: `None` when `LittleCMS` cannot open it
    /// (Java then throws `IllegalArgumentException("Invalid profile
    /// data")`). Errors signalled on a successful open are dropped, as
    /// `loadProfileNative` throws only for a null handle.
    pub(crate) fn load(data: &[u8]) -> Option<Self> {
        begin();
        let profile = Self::open(data);
        finish();
        profile
    }

    /// `ICC_ColorSpace.fromRGB` reaching `LCMS.createNativeTransform([sRGB,
    /// profile], perceptual)` with 16-bit formats, the output of
    /// `components` channels: whether the transform could be built
    /// without an error.
    pub(crate) fn builds_from_rgb(&mut self, components: usize) -> bool {
        begin();
        let mut srgb = srgb();
        let input = Format {
            channels: 3,
            bytes: 2,
            pixel_type: 0,
        };
        let output = Format {
            channels: components,
            bytes: 2,
            pixel_type: 0,
        };
        let mut chain = [Link::Profile(&mut srgb), Link::Profile(self)];
        let built = create(&mut chain, 0, input, output, Purpose::FromRgb).is_some();
        finish().is_none() && built
    }

    /// `ICC_Profile.getData` (`LCMS.getProfileDataNative`): the
    /// `CMMException` message when `LittleCMS` cannot serialise the
    /// profile.
    pub(crate) fn data_error(&self) -> Option<String> {
        begin();
        let saved = self.save();
        match finish() {
            Some(message) => Some(message),
            None if !saved => Some(String::from("Can not access specified profile.")),
            None => None,
        }
    }
}
