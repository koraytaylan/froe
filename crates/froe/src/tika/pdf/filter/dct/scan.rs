//! Decoding an image once its header is read, as the JDK's native
//! `readImage` drives libjpeg 6b: `jpeg_start_decompress` (`jdmaster.c`'s
//! module selection and its checks), the input side of every scan
//! (`jdinput.c`'s `start_input_pass`, `per_scan_setup`,
//! `latch_quant_tables`; `jdcoefct.c`'s `consume_data` into a full-image
//! coefficient buffer), up to the end of the datastream; then the output
//! pass over all of it ([`super::output`]).
//!
//! The libjpeg parts are ports of the Independent JPEG Group's release 6b
//! (IJG licence, see `THIRD-PARTY.md`). When the JDK sees its first output
//! row, the moment its colour conversion starts, was established
//! clean-room from `docs/clean-room/spec-java-imageio-jpeg.md` §2.4–§2.5
//! and black-box probes (`tests/fixtures/clean-room/wp15-imageio-jpeg/`);
//! no JDK or prior-port source consulted.
//!
//! The output is computed only once the whole datastream is consumed: an
//! error anywhere loses the raster, and a progressive image's final pass
//! sees every scan.

use super::entropy::Entropy;
use super::markers::Reached;
use super::native::{ColorSpace, Decompress, library_error};
use super::output::{Conversion, Sampling, render, smoothing_latch};
use crate::tika::Undecidable;
use crate::tika::pdf::cos::{PdfError, PdfResult};
use crate::tika::pdf::filter::MAXIMUM_DECODED;

/// `D_MAX_BLOCKS_IN_MCU`.
const MAXIMUM_BLOCKS_IN_MCU: usize = 10;

/// The coefficient controller's full-image buffer and the input side's
/// position in the current scan.
#[derive(Debug)]
pub(super) struct ImageDecoder {
    /// Every component's blocks, padded to whole MCUs, row by row.
    pub(super) coefficients: Vec<Vec<[i16; 64]>>,
    /// Each component's row length in blocks.
    pub(super) stride: Vec<usize>,
    /// The current scan's entropy decoder.
    entropy: Option<Entropy>,
    /// `input_iMCU_row`.
    row: u32,
    /// Whether the next input is a scan's data (`consume_data`) rather
    /// than markers (`consume_markers`).
    in_data: bool,
}

/// `jinit_color_deconverter`'s checks and choice.
fn conversion(decompress: &Decompress<'_>, out: ColorSpace) -> PdfResult<Conversion> {
    let count = decompress.frame.component_count;
    let jpeg = decompress.frame.color_space;
    let bogus = match jpeg {
        ColorSpace::Grayscale => count != 1,
        ColorSpace::Rgb | ColorSpace::YCbCr => count != 3,
        ColorSpace::Cmyk | ColorSpace::Ycck => count != 4,
        ColorSpace::Unknown => count < 1,
    };
    if bogus {
        return Err(library_error("Bogus JPEG colorspace".to_owned()));
    }
    let chosen = match (out, jpeg) {
        (ColorSpace::Grayscale, ColorSpace::Grayscale | ColorSpace::YCbCr) => {
            Some(Conversion::Grayscale)
        }
        (ColorSpace::Rgb, ColorSpace::YCbCr) => Some(Conversion::YccToRgb),
        (ColorSpace::Rgb, ColorSpace::Grayscale) => Some(Conversion::GrayToRgb),
        (ColorSpace::Rgb, ColorSpace::Rgb) => Some(Conversion::Copy(3)),
        (ColorSpace::Cmyk, ColorSpace::Ycck) => Some(Conversion::YcckToCmyk),
        (ColorSpace::Cmyk, ColorSpace::Cmyk) => Some(Conversion::Copy(4)),
        (ColorSpace::Grayscale | ColorSpace::Rgb | ColorSpace::Cmyk, _) => None,
        _ if out == jpeg => Some(Conversion::Copy(count as usize)),
        _ => None,
    };
    chosen.ok_or_else(|| library_error("Unsupported color conversion request".to_owned()))
}

impl ImageDecoder {
    /// `jpeg_start_decompress` with `out` as the output colour space:
    /// `master_selection`'s modules in order, then the first scan's input
    /// pass.
    fn start(
        decompress: &mut Decompress<'_>,
        out: ColorSpace,
    ) -> PdfResult<(Self, Conversion, Sampling)> {
        decompress.frame.out_color_space = out;
        let conversion = conversion(decompress, out)?;
        let sampling = Sampling::select(decompress)?;
        if decompress.frame.arithmetic {
            return Err(library_error(
                "Sorry, there are legal restrictions on arithmetic coding".to_owned(),
            ));
        }
        let count = decompress.components().len();
        let mut coeff_bytes = 0_u64;
        let mut component_dims = Vec::with_capacity(count);
        for component in decompress.components() {
            let columns = (component.width_in_blocks as usize)
                .next_multiple_of(component.horizontal_sampling as usize);
            let rows = (component.height_in_blocks as usize)
                .next_multiple_of(component.vertical_sampling as usize);
            let blocks = columns.checked_mul(rows).ok_or_else(|| {
                PdfError::Undecidable(
                    Undecidable::Heap,
                    "JPEG coefficient buffer exceeds memory limit".to_owned(),
                )
            })?;
            let bytes = (blocks as u64)
                .checked_mul(std::mem::size_of::<[i16; 64]>() as u64)
                .ok_or_else(|| {
                    PdfError::Undecidable(
                        Undecidable::Heap,
                        "JPEG coefficient buffer exceeds memory limit".to_owned(),
                    )
                })?;
            coeff_bytes = coeff_bytes.checked_add(bytes).ok_or_else(|| {
                PdfError::Undecidable(
                    Undecidable::Heap,
                    "JPEG coefficient buffer exceeds memory limit".to_owned(),
                )
            })?;
            component_dims.push((columns, blocks));
        }
        let raster_bytes = u64::from(decompress.frame.width)
            .checked_mul(u64::from(decompress.frame.height))
            .and_then(|pixels| pixels.checked_mul(count.max(conversion.components()) as u64));
        let peak_bytes = raster_bytes.and_then(|raster| coeff_bytes.checked_add(raster));
        if peak_bytes.is_none_or(|peak| peak > MAXIMUM_DECODED as u64) {
            return Err(PdfError::Undecidable(
                Undecidable::Heap,
                "JPEG coefficient and raster peak exceeds memory limit".to_owned(),
            ));
        }
        if decompress.frame.progressive {
            decompress.input.coefficient_bits = Some(vec![[-1; 64]; count]);
        }
        let mut coefficients = Vec::with_capacity(count);
        let mut stride = Vec::with_capacity(count);
        for (columns, blocks) in component_dims {
            coefficients.push(vec![[0i16; 64]; blocks]);
            stride.push(columns);
        }
        let mut decoder = Self {
            coefficients,
            stride,
            entropy: None,
            row: 0,
            in_data: false,
        };
        decoder.start_input_pass(decompress)?;
        Ok((decoder, conversion, sampling))
    }

    /// `start_input_pass`: `per_scan_setup`, `latch_quant_tables`, the
    /// entropy decoder's pass and the coefficient controller's.
    fn start_input_pass(&mut self, decompress: &mut Decompress<'_>) -> PdfResult<()> {
        let membership = per_scan_setup(decompress)?;
        latch_quantization_tables(decompress)?;
        self.entropy = Some(Entropy::start_pass(decompress, membership)?);
        self.row = 0;
        self.in_data = true;
        Ok(())
    }

    /// `jpeg_consume_input` once the decompressor runs: one iMCU row of
    /// the current scan, or the markers up to the next scan or the end.
    fn consume(&mut self, decompress: &mut Decompress<'_>) -> PdfResult<Reached> {
        if self.in_data {
            self.consume_row(decompress);
            return Ok(Reached::StartOfScan);
        }
        let reached = decompress.consume_markers()?;
        if reached == Reached::StartOfScan {
            self.start_input_pass(decompress)?;
        }
        Ok(reached)
    }

    /// `consume_data`: one iMCU row of the current scan into the buffer.
    fn consume_row(&mut self, decompress: &mut Decompress<'_>) {
        let Some(mut entropy) = self.entropy.take() else {
            return;
        };
        if !entropy.is_exhausted(decompress) {
            let layout = McuLayout::of(decompress, self.row);
            let mut blocks = vec![[0i16; 64]; layout.blocks.len()];
            'rows: for vertical in 0..layout.rows {
                for column in 0..layout.columns {
                    if entropy.is_exhausted(decompress) {
                        break 'rows;
                    }
                    let places = layout.places(vertical, column);
                    for (block, &(component, index)) in blocks.iter_mut().zip(&places) {
                        *block = self.coefficients[component][index];
                    }
                    entropy.decode_mcu(decompress, &mut blocks);
                    for (block, &(component, index)) in blocks.iter().zip(&places) {
                        self.coefficients[component][index] = *block;
                    }
                }
            }
        }
        let exhausted = entropy.is_exhausted(decompress);
        self.entropy = Some(entropy);
        self.row += 1;
        if self.row >= decompress.input.total_rows
            || (exhausted && (decompress.input.scan_number > 1 || self.row > 1))
        {
            self.in_data = false;
        }
    }

    /// `input_iMCU_row` of the current scan.
    fn row(&self) -> u32 {
        self.row
    }
}

/// Which blocks each MCU of an iMCU row covers.
struct McuLayout {
    /// MCU rows in this iMCU row.
    rows: usize,
    /// MCUs per row.
    columns: usize,
    /// Each MCU block's scan component, row offset and column offset
    /// within the MCU, plus its MCU size in blocks.
    blocks: Vec<(usize, usize, usize)>,
    /// Each scan component's frame component, row stride, first block
    /// row, `MCU_width` and `MCU_height`.
    components: Vec<(usize, usize, usize, usize, usize)>,
}

impl McuLayout {
    /// The layout of iMCU row `row` of the current scan.
    fn of(decompress: &Decompress<'_>, row: u32) -> Self {
        let components = decompress.components();
        let scan = &decompress.scan.components;
        let row = row as usize;
        if scan.len() == 1 {
            let component = &components[scan[0]];
            let vertical = component.vertical_sampling as usize;
            let last = component.height_in_blocks as usize % vertical;
            let rows = if row + 1 < decompress.input.total_rows as usize || last == 0 {
                vertical
            } else {
                last
            };
            let stride = (component.width_in_blocks as usize)
                .next_multiple_of(component.horizontal_sampling as usize);
            return Self {
                rows,
                columns: component.width_in_blocks as usize,
                blocks: vec![(0, 0, 0)],
                components: vec![(scan[0], stride, row * vertical, 1, 1)],
            };
        }
        let width = decompress.frame.width as usize;
        let horizontal = decompress.input.maximum_horizontal as usize;
        let mut layout = Self {
            rows: 1,
            columns: width.div_ceil(horizontal * 8),
            blocks: Vec::new(),
            components: Vec::new(),
        };
        for (member, &index) in scan.iter().enumerate() {
            let component = &components[index];
            let (h, v) = (
                component.horizontal_sampling as usize,
                component.vertical_sampling as usize,
            );
            let stride = (component.width_in_blocks as usize).next_multiple_of(h);
            layout.components.push((index, stride, row * v, h, v));
            for y in 0..v {
                for x in 0..h {
                    layout.blocks.push((member, y, x));
                }
            }
        }
        layout
    }

    /// The (component, block index) of each block of the MCU at
    /// (`vertical`, `column`).
    fn places(&self, vertical: usize, column: usize) -> Vec<(usize, usize)> {
        self.blocks
            .iter()
            .map(|&(member, y, x)| {
                let (component, stride, top, width, _) = self.components[member];
                let block_row = top + vertical + y;
                (component, block_row * stride + column * width + x)
            })
            .collect()
    }
}

/// `per_scan_setup`: the MCU membership of the current scan, or
/// `JERR_BAD_MCU_SIZE`.
fn per_scan_setup(decompress: &Decompress<'_>) -> PdfResult<Vec<usize>> {
    let scan = &decompress.scan.components;
    if scan.len() == 1 {
        return Ok(vec![0]);
    }
    let components = decompress.components();
    let mut membership = Vec::new();
    for (member, &index) in scan.iter().enumerate() {
        let component = &components[index];
        let blocks = (component.horizontal_sampling * component.vertical_sampling) as usize;
        if membership.len() + blocks > MAXIMUM_BLOCKS_IN_MCU {
            return Err(library_error(
                "Sampling factors too large for interleaved scan".to_owned(),
            ));
        }
        membership.extend(std::iter::repeat_n(member, blocks));
    }
    Ok(membership)
}

/// `latch_quant_tables`.
fn latch_quantization_tables(decompress: &mut Decompress<'_>) -> PdfResult<()> {
    let scan = decompress.scan.components.clone();
    for index in scan {
        let number = {
            let component = &decompress.components()[index];
            if component.quantization.is_some() {
                continue;
            }
            component.quantization_table_number
        };
        let table = usize::try_from(number)
            .ok()
            .and_then(|slot| decompress.quantization_tables.get(slot).copied().flatten())
            .ok_or_else(|| {
                library_error(format!("Quantization table 0x{number:02x} was not defined"))
            })?;
        if let Some(components) = decompress.frame.components.as_mut() {
            components[index].quantization = Some(table);
        }
    }
    Ok(())
}

/// Decodes the image whose header `decompress` just read into `out`,
/// calling `first_row` when the JDK would see the first output row; its
/// error, like libjpeg's, abandons the image.
pub(super) fn decode<E: From<PdfError>>(
    decompress: &mut Decompress<'_>,
    out: ColorSpace,
    first_row: impl FnOnce() -> Result<(), E>,
) -> Result<Vec<u8>, E> {
    let (mut decoder, conversion, sampling) = ImageDecoder::start(decompress, out)?;
    let multiple = decompress.input.multiple_scans;
    let smoothing = multiple && smoothing_latch(decompress).is_some();
    // The first output row needs one iMCU row of the first scan, or two
    // when smoothing a DC scan; a later scan or the end also releases it.
    loop {
        let scan = decompress.input.scan_number;
        if scan > 1 || decompress.input.end_reached {
            break;
        }
        let delta = u32::from(smoothing && decompress.scan.spectral_start == 0);
        if decoder.in_data && decoder.row() > delta {
            break;
        }
        if !decoder.in_data && decoder.row() > delta {
            break;
        }
        decoder.consume(decompress)?;
    }
    first_row()?;
    while !decompress.input.end_reached {
        decoder.consume(decompress)?;
    }
    Ok(render(decompress, decoder, conversion, &sampling))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tika::pdf::filter::dct::native::Header;
    use crate::tika::pdf::filter::dct::stream::ImageStream;

    #[test]
    fn combined_coefficient_and_raster_peak_hits_heap_limit() {
        // 8000 x 8000 RGB SOF0 header: 192 MiB raster (< 256 MiB) + ~384 MiB coeffs (> 256 MiB).
        #[rustfmt::skip]
        let jpeg = [
            0xff, 0xd8,
            0xff, 0xc0, 0x00, 0x11, 0x08,
            0x1f, 0x40, // height = 8000
            0x1f, 0x40, // width = 8000
            0x03,       // 3 components
            0x01, 0x11, 0x00,
            0x02, 0x11, 0x00,
            0x03, 0x11, 0x00,
            0xff, 0xda, 0x00, 0x0c, 0x03, 0x01, 0x00, 0x02, 0x00, 0x03, 0x00, 0x00, 0x3f, 0x00,
            0xff, 0xd9,
        ];
        let mut decompress = Decompress::new(ImageStream::new(&jpeg));
        assert!(matches!(
            decompress.read_header(false),
            Ok(Header::Image(_))
        ));
        let err = decode::<PdfError>(&mut decompress, ColorSpace::Rgb, || Ok(())).unwrap_err();
        assert!(
            matches!(err, PdfError::Undecidable(Undecidable::Heap, _)),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn excessive_progressive_scans_fail_promptly() {
        let mut jpeg = vec![
            0xff, 0xd8, // SOI
            0xff, 0xdb, 0x00, 0x43, 0x00, // DQT table 0
        ];
        jpeg.extend_from_slice(&[1; 64]);
        // Minimal DC Huffman table 0 and AC Huffman table 0.
        jpeg.extend_from_slice(&[
            0xff, 0xc4, 0x00, 0x14, 0x00, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ]);
        jpeg.extend_from_slice(&[
            0xff, 0xc4, 0x00, 0x14, 0x10, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ]);
        // SOF2 progressive: 8x8 grayscale, 1 component.
        jpeg.extend_from_slice(&[
            0xff, 0xc2, 0x00, 0x0b, 0x08, 0x00, 0x08, 0x00, 0x08, 0x01, 0x01, 0x11, 0x00,
        ]);
        // First SOS: DC first (Ss=0, Se=0, Ah=0, Al=0).
        jpeg.extend_from_slice(&[
            0xff, 0xda, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00,
        ]);
        // 256 additional DC refine scans (total 257 > MAX_PROGRESSIVE_SCANS).
        for _ in 0..256 {
            jpeg.extend_from_slice(&[
                0xff, 0xda, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x00, 0x10, 0x00,
            ]);
        }
        jpeg.extend_from_slice(&[0xff, 0xd9]);

        let mut decompress = Decompress::new(ImageStream::new(&jpeg));
        assert!(matches!(
            decompress.read_header(false),
            Ok(Header::Image(_))
        ));
        let err =
            decode::<PdfError>(&mut decompress, ColorSpace::Grayscale, || Ok(())).unwrap_err();
        assert!(
            matches!(err, PdfError::Undecidable(Undecidable::Hang, _)),
            "unexpected error: {err:?}"
        );
    }
}
