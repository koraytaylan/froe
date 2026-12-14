//! libjpeg 6b's output side for the JDK's settings (no scaling, no
//! quantisation, `JDCT_ISLOW`, fancy upsampling, block smoothing on): the
//! coefficients of every component through block smoothing
//! (`jdcoefct.c`, progressive only), the integer IDCT (`jidctint.c`),
//! upsampling (`jdsample.c`, with `jdmainct.c`'s context rows) and colour
//! conversion (`jdcolor.c`) — a port of the Independent JPEG Group's
//! release 6b (IJG licence, see `THIRD-PARTY.md`), whose code the image's
//! JDK bundles unchanged in these files.
//!
//! `INT32` is `int` on the JDK's LP64 build and `MULTIPLY` is a plain
//! product, so the IDCT wraps at 32 bits. Its range limit masks to 10 bits:
//! an output wraps around before it saturates.

use super::native::{Component, Decompress};
use super::scan::ImageDecoder;
use crate::tika::pdf::cos::PdfResult;

/// The colour conversion `jinit_color_deconverter` chose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Conversion {
    /// `null_convert`: the components as they are.
    Copy(usize),
    /// `grayscale_convert`: the first component.
    Grayscale,
    /// `gray_rgb_convert`.
    GrayToRgb,
    /// `ycc_rgb_convert`.
    YccToRgb,
    /// `ycck_cmyk_convert`.
    YcckToCmyk,
}

impl Conversion {
    /// `output_components`.
    pub(super) fn components(self) -> usize {
        match self {
            Self::Copy(count) => count,
            Self::Grayscale => 1,
            Self::GrayToRgb | Self::YccToRgb => 3,
            Self::YcckToCmyk => 4,
        }
    }
}

/// One component's upsampling method.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Upsampling {
    /// `fullsize_upsample`.
    Full,
    /// `h2v1_fancy_upsample`.
    FancyHorizontal,
    /// `h2v2_fancy_upsample`.
    FancyBoth,
    /// `int_upsample` (also `h2v1_upsample`, `h2v2_upsample`): replication.
    Replicate(usize, usize),
}

/// The upsampling methods `jinit_upsampler` chose.
#[derive(Debug)]
pub(super) struct Sampling {
    /// Each component's method.
    methods: Vec<Upsampling>,
}

impl Sampling {
    /// `jinit_upsampler`, or `JERR_FRACT_SAMPLE_NOTIMPL`.
    pub(super) fn select(decompress: &Decompress<'_>) -> PdfResult<Self> {
        let count = decompress.frame.component_count as usize;
        let components = decompress.frame.components.as_deref().unwrap_or(&[]);
        let (horizontal_out, vertical_out) = (
            decompress.input.maximum_horizontal,
            decompress.input.maximum_vertical,
        );
        let mut methods = Vec::with_capacity(count);
        for component in &components[..count] {
            let (horizontal, vertical) =
                (component.horizontal_sampling, component.vertical_sampling);
            let wide = component.downsampled_width > 2;
            let method = if horizontal == horizontal_out && vertical == vertical_out {
                Upsampling::Full
            } else if horizontal * 2 == horizontal_out && vertical == vertical_out {
                if wide {
                    Upsampling::FancyHorizontal
                } else {
                    Upsampling::Replicate(2, 1)
                }
            } else if horizontal * 2 == horizontal_out && vertical * 2 == vertical_out {
                if wide {
                    Upsampling::FancyBoth
                } else {
                    Upsampling::Replicate(2, 2)
                }
            } else if horizontal_out % horizontal == 0 && vertical_out % vertical == 0 {
                Upsampling::Replicate(
                    (horizontal_out / horizontal) as usize,
                    (vertical_out / vertical) as usize,
                )
            } else {
                return Err(super::native::library_error(
                    "Fractional sampling not implemented yet".to_owned(),
                ));
            };
            methods.push(method);
        }
        Ok(Self { methods })
    }
}

/// A component's samples after the IDCT: `width_in_blocks * 8` wide.
struct Plane {
    /// The samples, row by row.
    samples: Vec<u8>,
    /// The row length.
    width: usize,
}

/// The final pass's output: `output_components` samples per pixel, row by
/// row.
pub(super) fn render(
    decompress: &Decompress<'_>,
    mut image: ImageDecoder,
    conversion: Conversion,
    sampling: &Sampling,
) -> Vec<u8> {
    let width = decompress.frame.width as usize;
    let height = decompress.frame.height as usize;
    let count = decompress.frame.component_count as usize;
    let components = decompress.frame.components.as_deref().unwrap_or(&[]);
    let latch = smoothing_latch(decompress);
    let mut upsampled = Vec::with_capacity(count);
    for (index, component) in components[..count].iter().enumerate() {
        let blocks = std::mem::take(&mut image.coefficients[index]);
        let plane = inverse_transform(
            &blocks,
            image.stride[index],
            component,
            latch.as_ref().map(|latch| latch[index]),
        );
        drop(blocks);
        let upsampled_plane = upsample(&plane, component, sampling.methods[index], (width, height));
        drop(plane);
        upsampled.push(upsampled_plane);
    }
    drop(image);
    convert(&upsampled, conversion, width * height)
}

/// `smoothing_ok`: the latched `coef_bits[1..=5]` of every component, when
/// a progressive image has the tables and coefficients smoothing needs.
pub(super) fn smoothing_latch(decompress: &Decompress<'_>) -> Option<Vec<[i32; 6]>> {
    if !decompress.frame.progressive {
        return None;
    }
    let bits = decompress.input.coefficient_bits.as_ref()?;
    let count = decompress.frame.component_count as usize;
    let components = decompress.frame.components.as_deref().unwrap_or(&[]);
    let mut useful = false;
    let mut latch = Vec::with_capacity(count);
    for (index, component) in components[..count].iter().enumerate() {
        let table = component.quantization.as_ref()?;
        if [0, 1, 8, 16, 9, 2]
            .iter()
            .any(|&position| table[position] == 0)
        {
            return None;
        }
        if bits[index][0] < 0 {
            return None;
        }
        let mut saved = [0; 6];
        saved[1..6].copy_from_slice(&bits[index][1..6]);
        useful |= saved[1..6].iter().any(|&bit| bit != 0);
        latch.push(saved);
    }
    useful.then_some(latch)
}

/// The IDCT of every block of a component (smoothed first when `latch`).
fn inverse_transform(
    blocks: &[[i16; 64]],
    stride: usize,
    component: &Component,
    latch: Option<[i32; 6]>,
) -> Plane {
    let columns = component.width_in_blocks as usize;
    let rows = component.height_in_blocks as usize;
    let width = columns * 8;
    let mut plane = Plane {
        samples: vec![0; width * rows * 8],
        width,
    };
    let table = component.quantization.unwrap_or([0; 64]);
    for row in 0..rows {
        for column in 0..columns {
            let block = &blocks[row * stride + column];
            let smoothed;
            let input = if let Some(latch) = latch {
                let neighbours = Neighbours::around(blocks, stride, (row, column), (rows, columns));
                smoothed = smooth(block, &neighbours, &table, &latch);
                &smoothed
            } else {
                block
            };
            idct_islow(input, &table, &mut plane, (row * 8, column * 8));
        }
    }
    plane
}

/// The DC values of a block's neighbours, edges replicated
/// (`DC1`..`DC9` of `decompress_smooth_data`).
struct Neighbours {
    /// Row above: left, centre, right.
    above: [i32; 3],
    /// This row.
    middle: [i32; 3],
    /// Row below.
    below: [i32; 3],
}

impl Neighbours {
    /// The neighbourhood of the block at `(row, column)`.
    fn around(
        blocks: &[[i16; 64]],
        stride: usize,
        (row, column): (usize, usize),
        (rows, columns): (usize, usize),
    ) -> Self {
        let dc = |row: usize, column: usize| i32::from(blocks[row * stride + column][0]);
        let line = |row: usize| {
            [
                dc(row, column.saturating_sub(1)),
                dc(row, column),
                dc(row, (column + 1).min(columns - 1)),
            ]
        };
        Self {
            above: line(row.saturating_sub(1)),
            middle: line(row),
            below: line((row + 1).min(rows - 1)),
        }
    }
}

/// One of `decompress_smooth_data`'s predictions: `numerator` over the
/// quantiser, rounded, capped below `1 << Al`, the sign restored.
fn predict(numerator: i32, quantizer: i32, approximation: i32) -> i16 {
    let cap = |prediction: i32| {
        if approximation > 0 && prediction >= 1 << approximation {
            (1 << approximation) - 1
        } else {
            prediction
        }
    };
    let rounding = quantizer << 7;
    let divisor = quantizer << 8;
    let prediction = if numerator >= 0 {
        cap(rounding.wrapping_add(numerator) / divisor)
    } else {
        -cap(rounding.wrapping_sub(numerator) / divisor)
    };
    prediction as i16
}

/// `decompress_smooth_data`'s estimate of the five lowest AC coefficients
/// that are still zero and not yet fully known.
fn smooth(
    block: &[i16; 64],
    around: &Neighbours,
    table: &[u16; 64],
    latch: &[i32; 6],
) -> [i16; 64] {
    let mut workspace = *block;
    let quantizer = |position: usize| i32::from(table[position]);
    let q00 = quantizer(0);
    let [dc1, dc2, dc3] = around.above;
    let [dc4, dc5, dc6] = around.middle;
    let [dc7, dc8, dc9] = around.below;
    let estimates = [
        (1, 1, 36i32.wrapping_mul(q00).wrapping_mul(dc4 - dc6)),
        (2, 8, 36i32.wrapping_mul(q00).wrapping_mul(dc2 - dc8)),
        (
            3,
            16,
            9i32.wrapping_mul(q00).wrapping_mul(dc2 + dc8 - 2 * dc5),
        ),
        (
            4,
            9,
            5i32.wrapping_mul(q00).wrapping_mul(dc1 - dc3 - dc7 + dc9),
        ),
        (
            5,
            2,
            9i32.wrapping_mul(q00).wrapping_mul(dc4 + dc6 - 2 * dc5),
        ),
    ];
    for (slot, position, numerator) in estimates {
        let approximation = latch[slot];
        if approximation != 0 && workspace[position] == 0 {
            workspace[position] = predict(numerator, quantizer(position), approximation);
        }
    }
    workspace
}

/// `CONST_BITS`.
const CONSTANT_BITS: u32 = 13;
/// `PASS1_BITS`.
const PASS1_BITS: u32 = 2;

/// `DESCALE`: a rounding arithmetic shift, wrapping like `int`.
fn descale(value: i32, bits: u32) -> i32 {
    value.wrapping_add(1 << (bits - 1)) >> bits
}

/// `range_limit[x & RANGE_MASK]` of `IDCT_range_limit`: the low 10 bits as
/// a signed value, plus 128, clamped.
fn range_limit(value: i32) -> u8 {
    let wrapped = ((value & 1023) ^ 512) - 512;
    (wrapped + 128).clamp(0, 255) as u8
}

/// The even and odd halves of one 8-point IDCT (`jpeg_idct_islow`'s
/// passes): returns the eight outputs before descaling.
fn idct_column(values: [i32; 8]) -> [i32; 8] {
    let multiply = i32::wrapping_mul;
    let [v0, v1, v2, v3, v4, v5, v6, v7] = values;
    let z1 = multiply(v2.wrapping_add(v6), 4433);
    // `tmp2`, `tmp3`, `tmp0`, `tmp1`, then `tmp10` .. `tmp13` in the C.
    let rotated_low = z1.wrapping_add(multiply(v6, -15137));
    let rotated_high = z1.wrapping_add(multiply(v2, 6270));
    let sum = v0.wrapping_add(v4).wrapping_shl(CONSTANT_BITS);
    let difference = v0.wrapping_sub(v4).wrapping_shl(CONSTANT_BITS);
    let even = [
        sum.wrapping_add(rotated_high),
        difference.wrapping_add(rotated_low),
        difference.wrapping_sub(rotated_low),
        sum.wrapping_sub(rotated_high),
    ];
    let (odd0, odd1, odd2, odd3) = (v7, v5, v3, v1);
    let z1 = odd0.wrapping_add(odd3);
    let z2 = odd1.wrapping_add(odd2);
    let z3 = odd0.wrapping_add(odd2);
    let z4 = odd1.wrapping_add(odd3);
    let z5 = multiply(z3.wrapping_add(z4), 9633);
    let z1 = multiply(z1, -7373);
    let z2 = multiply(z2, -20995);
    let z3 = multiply(z3, -16069).wrapping_add(z5);
    let z4 = multiply(z4, -3196).wrapping_add(z5);
    // The odd part's `tmp0` .. `tmp3`.
    let odd = [
        multiply(odd0, 2446).wrapping_add(z1).wrapping_add(z3),
        multiply(odd1, 16819).wrapping_add(z2).wrapping_add(z4),
        multiply(odd2, 25172).wrapping_add(z2).wrapping_add(z3),
        multiply(odd3, 12299).wrapping_add(z1).wrapping_add(z4),
    ];
    [
        even[0].wrapping_add(odd[3]),
        even[1].wrapping_add(odd[2]),
        even[2].wrapping_add(odd[1]),
        even[3].wrapping_add(odd[0]),
        even[3].wrapping_sub(odd[0]),
        even[2].wrapping_sub(odd[1]),
        even[1].wrapping_sub(odd[2]),
        even[0].wrapping_sub(odd[3]),
    ]
}

/// `jpeg_idct_islow` of one block into the plane at `(top, left)`.
fn idct_islow(
    block: &[i16; 64],
    table: &[u16; 64],
    plane: &mut Plane,
    (top, left): (usize, usize),
) {
    let mut workspace = [0i32; 64];
    for column in 0..8 {
        let dequantize = |row: usize| {
            i32::from(block[row * 8 + column]).wrapping_mul(i32::from(table[row * 8 + column]))
        };
        if (1..8).all(|row| block[row * 8 + column] == 0) {
            let dc = dequantize(0).wrapping_shl(PASS1_BITS);
            for row in 0..8 {
                workspace[row * 8 + column] = dc;
            }
            continue;
        }
        let outputs = idct_column(std::array::from_fn(dequantize));
        for (row, output) in outputs.into_iter().enumerate() {
            workspace[row * 8 + column] = descale(output, CONSTANT_BITS - PASS1_BITS);
        }
    }
    for row in 0..8 {
        let values: [i32; 8] = std::array::from_fn(|column| workspace[row * 8 + column]);
        let start = (top + row) * plane.width + left;
        let target = &mut plane.samples[start..start + 8];
        if values[1..].iter().all(|&value| value == 0) {
            target.fill(range_limit(descale(values[0], PASS1_BITS + 3)));
            continue;
        }
        let outputs = idct_column(values);
        for (sample, output) in target.iter_mut().zip(outputs) {
            *sample = range_limit(descale(output, CONSTANT_BITS + PASS1_BITS + 3));
        }
    }
}

/// A component upsampled to the output size, row by row.
fn upsample(
    plane: &Plane,
    component: &Component,
    method: Upsampling,
    (width, height): (usize, usize),
) -> Vec<u8> {
    let mut output = vec![0u8; width * height];
    let input_width = component.downsampled_width as usize;
    let last_input_row = (component.downsampled_height as usize).max(1) - 1;
    let row = |index: usize| &plane.samples[index * plane.width..index * plane.width + plane.width];
    for (y, target) in output
        .chunks_exact_mut(width.max(1))
        .enumerate()
        .take(height)
    {
        match method {
            Upsampling::Full => target.copy_from_slice(&row(y)[..width]),
            Upsampling::Replicate(horizontal, vertical) => {
                let source = row(y / vertical);
                for (x, sample) in target.iter_mut().enumerate() {
                    *sample = source[x / horizontal];
                }
            }
            Upsampling::FancyHorizontal => {
                let line = fancy_horizontal(&row(y)[..input_width]);
                target.copy_from_slice(&line[..width]);
            }
            Upsampling::FancyBoth => {
                let source = y / 2;
                let neighbour = if y % 2 == 0 {
                    source.saturating_sub(1)
                } else {
                    (source + 1).min(last_input_row)
                };
                let line = fancy_both(&row(source)[..input_width], &row(neighbour)[..input_width]);
                target.copy_from_slice(&line[..width]);
            }
        }
    }
    output
}

/// `h2v1_fancy_upsample` of one row (at least three samples).
fn fancy_horizontal(input: &[u8]) -> Vec<u8> {
    let sample = |index: usize| i32::from(input[index]);
    let last = input.len() - 1;
    let mut output = Vec::with_capacity(input.len() * 2);
    output.push(input[0]);
    output.push(((sample(0) * 3 + sample(1) + 2) >> 2) as u8);
    for index in 1..last {
        let value = sample(index) * 3;
        output.push(((value + sample(index - 1) + 1) >> 2) as u8);
        output.push(((value + sample(index + 1) + 2) >> 2) as u8);
    }
    output.push(((sample(last) * 3 + sample(last - 1) + 1) >> 2) as u8);
    output.push(input[last]);
    output
}

/// `h2v2_fancy_upsample` of one output row from its nearer and farther
/// input rows (at least three samples).
fn fancy_both(near: &[u8], far: &[u8]) -> Vec<u8> {
    let column = |index: usize| i32::from(near[index]) * 3 + i32::from(far[index]);
    let last = near.len() - 1;
    let mut output = Vec::with_capacity(near.len() * 2);
    let first = column(0);
    output.push(((first * 4 + 8) >> 4) as u8);
    output.push(((first * 3 + column(1) + 7) >> 4) as u8);
    for index in 1..last {
        let this = column(index);
        output.push(((this * 3 + column(index - 1) + 8) >> 4) as u8);
        output.push(((this * 3 + column(index + 1) + 7) >> 4) as u8);
    }
    let this = column(last);
    output.push(((this * 3 + column(last - 1) + 8) >> 4) as u8);
    output.push(((this * 4 + 7) >> 4) as u8);
    output
}

/// `SCALEBITS` of the YCC tables.
const SCALE_BITS: u32 = 16;

/// `build_ycc_rgb_table`'s entries for one chroma sample: `Cr_r`, `Cb_b`,
/// and the unshifted green sum's `Cr_g`, `Cb_g`.
fn ycc_terms(cb: u8, cr: u8) -> (i32, i32, i32) {
    let half = 1i32 << (SCALE_BITS - 1);
    let (cb, cr) = (i32::from(cb) - 128, i32::from(cr) - 128);
    let red = (91881 * cr + half) >> SCALE_BITS;
    let blue = (116_130 * cb + half) >> SCALE_BITS;
    let green = (-46802 * cr + (-22554 * cb + half)) >> SCALE_BITS;
    (red, green, blue)
}

/// `range_limit` of the sample range: a clamp.
fn clamp(value: i32) -> u8 {
    value.clamp(0, 255) as u8
}

/// The colour conversion, interleaving the components.
fn convert(planes: &[Vec<u8>], conversion: Conversion, pixels: usize) -> Vec<u8> {
    let mut output = Vec::with_capacity(pixels * conversion.components());
    for pixel in 0..pixels {
        match conversion {
            Conversion::Copy(count) => {
                output.extend(planes[..count].iter().map(|plane| plane[pixel]));
            }
            Conversion::Grayscale => output.push(planes[0][pixel]),
            Conversion::GrayToRgb => output.extend([planes[0][pixel]; 3]),
            Conversion::YccToRgb => {
                let y = i32::from(planes[0][pixel]);
                let (red, green, blue) = ycc_terms(planes[1][pixel], planes[2][pixel]);
                output.extend([clamp(y + red), clamp(y + green), clamp(y + blue)]);
            }
            Conversion::YcckToCmyk => {
                let y = i32::from(planes[0][pixel]);
                let (red, green, blue) = ycc_terms(planes[1][pixel], planes[2][pixel]);
                output.extend([
                    clamp(255 - (y + red)),
                    clamp(255 - (y + green)),
                    clamp(255 - (y + blue)),
                    planes[3][pixel],
                ]);
            }
        }
    }
    output
}
