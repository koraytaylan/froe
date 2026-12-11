//! `cmsxform.c` (lcms2 2.17, MIT): `cmsCreateExtendedTransform` with the
//! checks it makes before and after linking the profiles, the optimised
//! evaluator `AllocEmptyTransform` installs, and `cmsDoTransform` over
//! 8-bit pixels through the 16-bit formatters of `cmspack.c`.
//!
//! Ported from upstream lcms2 2.17 for the formats the JPEG reader's glue
//! asks for (`PT_ANY` 8- and 16-bit chunky pixels) and for the 16-bit to
//! `Lab` double transform black point detection builds. Written
//! clean-room; no JDK or prior-port source consulted.

use super::link::{Link, chain_spaces, link};
use super::number::{from_8_to_16, from_16_to_8, space};
use super::optimize::{Evaluator, optimize};
use super::pipeline::Pipeline;
use super::signal;

/// `cmsSigMediaWhitePointTag`.
const MEDIA_WHITE_POINT: u32 = 0x7774_7074;
/// `cmsSigColorantTableTag`.
const COLORANT_TABLE: u32 = 0x636C_7274;
/// `cmsSigColorantTableOutTag`.
const COLORANT_TABLE_OUT: u32 = 0x636C_6F74;
/// `PT_Lab`.
const PT_LAB: u32 = 10;
/// `PT_LabV2`.
const PT_LAB_V2: u32 = 30;
/// lcms2's `cmsSigLinkClass`.
const LINK_CLASS: u32 = 0x6C69_6E6B;

/// The parts of a `cmsUInt32Number` pixel format the transforms read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Format {
    /// `T_CHANNELS`.
    pub(super) channels: usize,
    /// `T_BYTES`: 1 or 2, or 0 for `double`.
    pub(super) bytes: usize,
    /// `T_COLORSPACE` (`PT_ANY` is 0).
    pub(super) pixel_type: u32,
}

impl Format {
    /// `_cmsFormatterIsFloat` for the formats used here (`double` only).
    fn is_float(self) -> bool {
        self.bytes == 0
    }
}

/// Who builds the transform, which fixes its `dwFlags`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Purpose {
    /// The JDK's transforms: no flags.
    Convert,
    /// `BlackPointAsDarkerColorant`: `cmsFLAGS_NOOPTIMIZE |
    /// cmsFLAGS_NOCACHE`, then `cmsDoTransform` of the space's black.
    BlackPoint,
}

/// A built transform (`_cmsTRANSFORM`) over integer formats.
pub(in super::super) struct Transform {
    /// `Lut ->Eval16Fn` after optimisation.
    evaluator: Evaluator,
    /// `InputFormat`.
    input: Format,
    /// `OutputFormat`.
    output: Format,
}

/// `IsProperColorSpace`.
fn proper_color_space(check: u32, format: Format) -> bool {
    let pixel = space::pixel_type(check);
    match format.pixel_type {
        0 => format.channels as u32 == space::channels_of(check),
        wanted => {
            wanted == pixel
                || (wanted == PT_LAB_V2 && pixel == PT_LAB)
                || (wanted == PT_LAB && pixel == PT_LAB_V2)
        }
    }
}

/// `cmsCreateExtendedTransform` for one intent across `chain`.
pub(super) fn create(
    chain: &mut [Link<'_>],
    intent: u32,
    input: Format,
    output: Format,
    purpose: Purpose,
) -> Option<Transform> {
    let no_cache = purpose == Purpose::BlackPoint || input.is_float() || output.is_float();
    let (entry, exit) = chain_spaces(chain);
    if !proper_color_space(entry, input) {
        signal(9, "Wrong input color space on transform");
        return None;
    }
    if !proper_color_space(exit, output) {
        signal(9, "Wrong output color space on transform");
        return None;
    }
    // `cmsDetectRGBProfileGamma` only ever sees the built-in sRGB here
    // (16-bit RGB input is the `fromRGB` transform), whose gamma keeps
    // the optimisations on.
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
    if purpose == Purpose::BlackPoint {
        // `PreOptimize` alone changes nothing a float evaluation shows.
        touch_tags(chain);
        black_point(&lut, entry);
        return None;
    }
    let evaluator = optimize(lut, input, output);
    touch_tags(chain);
    let transform = Transform {
        evaluator,
        input,
        output,
    };
    if !no_cache {
        let zero = [0u16; 16];
        let mut cached = [0u16; 16];
        transform.evaluator.evaluate(&zero, &mut cached);
    }
    Some(transform)
}

/// The tags `cmsCreateExtendedTransform` reads once the pipeline exists:
/// the white points of both ends and the colorant tables.
fn touch_tags(chain: &mut [Link<'_>]) {
    let last = chain.len() - 1;
    chain[0].touch_tag(MEDIA_WHITE_POINT);
    chain[last].touch_tag(MEDIA_WHITE_POINT);
    if chain[0].has_tag(COLORANT_TABLE) {
        chain[0].touch_tag(COLORANT_TABLE);
    }
    let out_tag = if chain[last].class() == LINK_CLASS {
        COLORANT_TABLE_OUT
    } else {
        COLORANT_TABLE
    };
    if chain[last].has_tag(out_tag) {
        chain[last].touch_tag(out_tag);
    }
}

/// `cmsDoTransform` of the black of `entry` through a float transform
/// (`Unroll16ToFloat`, `_LUTevalFloat`); the `Lab` it yields is unused.
fn black_point(lut: &Pipeline, entry: u32) {
    let Some((black, _)) = super::pcs::black_point_by_space(entry) else {
        return;
    };
    let mut values = [0f32; 16];
    for (value, &sample) in values.iter_mut().zip(black) {
        *value = f32::from(sample) / 65535.0f32;
    }
    let mut result = [0f32; 128];
    lut.evaluate_float(&values, &mut result);
}

impl Transform {
    /// `CachedXFORM` over chunky 8-bit pixels: each pixel's samples
    /// expanded to 16 bits (`FROM_8_TO_16`), evaluated, and reduced
    /// (`FROM_16_TO_8`) in place.
    pub(in super::super) fn apply8(&self, pixels: &mut [u8]) {
        let (inputs, outputs) = (self.input.channels, self.output.channels);
        debug_assert_eq!(inputs, outputs);
        let mut previous: Option<([u16; 16], [u16; 16])> = None;
        for pixel in pixels.chunks_exact_mut(inputs) {
            let mut wide = [0u16; 16];
            for (slot, &sample) in wide.iter_mut().zip(pixel.iter()) {
                *slot = from_8_to_16(sample);
            }
            let result = match previous {
                Some((input, output)) if input == wide => output,
                _ => {
                    let mut output = [0u16; 16];
                    self.evaluator.evaluate(&wide, &mut output);
                    previous = Some((wide, output));
                    output
                }
            };
            for (sample, &value) in pixel.iter_mut().zip(&result[..outputs]) {
                *sample = from_16_to_8(value);
            }
        }
    }
}
