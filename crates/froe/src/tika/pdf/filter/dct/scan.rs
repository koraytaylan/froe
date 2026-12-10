//! The JDK's `readImage` over libjpeg's decompression: `jpeg_start_decompress`
//! (`master_selection`'s checks in libjpeg's order), the input passes that
//! read every scan into the coefficient buffers (`jdinput.c`,
//! `jdcoefct.c`'s `consume_data`), and `jpeg_finish_decompress`.
//!
//! The JDK reads a multi-scan image in buffered-image mode, one output pass
//! per scan, and every pass rewrites the whole raster; a single-scan image
//! is decoded MCU row by MCU row. Either way the raster Java keeps is the
//! last pass's, and that pass sees what the port computes once at the end:
//! - every scan before the last complete, and the last one complete for each
//!   row the pass emits (a row is emitted only once the last scan has passed
//!   it; smoothing reads the next block row's DC values, which only a DC
//!   scan changes, and a DC scan is waited for one row further);
//! - `coef_bits` as the last scan's `start_pass` left them (the last pass's
//!   `smoothing_ok` runs after that scan's header);
//! - each component's quantisation table as latched at its first scan.
//!
//! An error anywhere — a later scan's header, a marker after the data, a
//! second scan in a single-scan image — throws, and the raster is lost, so
//! the port reads all input before computing any output.

use super::entropy::Entropy;
use super::markers::Reached;
use super::native::{
    COLOR_CMYK, COLOR_GRAYSCALE, COLOR_RGB, COLOR_YCBCR, COLOR_YCCK, Decompress, STATE_READY,
    bad_state, library_error,
};
use super::output::{Conversion, Sampling};
use crate::tika::pdf::cos::PdfResult;

/// `D_MAX_BLOCKS_IN_MCU`.
const MAXIMUM_BLOCKS_IN_MCU: usize = 10;

/// The coefficient buffers (`whole_image`) and the input pass state.
#[derive(Debug)]
pub(super) struct ImageDecoder {
    /// Each component's blocks, row by row.
    pub(super) coefficients: Vec<Vec<[i16; 64]>>,
    /// Each component's blocks per row in [`Self::coefficients`]
    /// (`width_in_blocks` rounded up to the sampling factor).
    pub(super) stride: Vec<usize>,
    /// The current scan's entropy decoder.
    entropy: Option<Entropy>,
    /// `MCUs_per_row`.
    mcus_per_row: u32,
    /// `input_iMCU_row`.
    input_imcu_row: u32,
}

/// `jpeg_start_decompress` with the JDK's `readImage` checks, then every
/// scan to the end of the image; the samples `jpeg_read_scanlines` would
/// produce, `output_components` per pixel.
///
/// `first_line` runs where Java's first `acceptPixels` would: once the
/// first output pass has consumed the input its first row needs. That is
/// the first iMCU row of the first scan, or two with block smoothing over
/// a DC scan; a first scan of one iMCU row then makes the input controller
/// read on to the next scan's header (or the end of the image) first.
pub(super) fn read_image(
    decompress: &mut Decompress<'_>,
    band_count: usize,
    first_line: &mut dyn FnMut() -> PdfResult<()>,
) -> PdfResult<Vec<u8>> {
    // `jpeg_has_multiple_scans`, then `jpeg_start_decompress`: only a
    // finished header gets here.
    if decompress.state != STATE_READY {
        return Err(bad_state(decompress.state));
    }
    let conversion = color_deconverter(decompress)?;
    let sampling = Sampling::select(decompress)?;
    if decompress.frame.arithmetic {
        return Err(library_error(
            "Sorry, there are legal restrictions on arithmetic coding".to_owned(),
        ));
    }
    let count = decompress.frame.component_count as usize;
    if decompress.frame.progressive {
        decompress.input.coefficient_bits = Some(vec![[-1; 64]; count]);
    }
    let mut image = ImageDecoder::allocate(decompress);
    image.start_input_pass(decompress)?;
    decompress.state = STATE_READY + 1;
    if band_count != conversion.components() {
        return Err(library_error(
            "Invalid argument to native readImage".to_owned(),
        ));
    }
    let late = decompress.scan.spectral_start == 0
        && decompress.input.total_imcu_rows == 1
        && super::output::smoothing_latch(decompress).is_some();
    if late {
        image.consume_to_end(decompress, Some(first_line))?;
    } else {
        first_line()?;
        image.consume_to_end(decompress, None)?;
    }
    decompress.term_source()?;
    decompress.abort();
    Ok(super::output::render(
        decompress, &image, conversion, &sampling,
    ))
}

/// `jinit_color_deconverter`: the conversion from the JPEG colour space to
/// the output one, or libjpeg's refusal.
fn color_deconverter(decompress: &Decompress<'_>) -> PdfResult<Conversion> {
    let frame = &decompress.frame;
    let count = frame.component_count;
    let bad_space = match frame.color_space {
        COLOR_GRAYSCALE => count != 1,
        COLOR_RGB | COLOR_YCBCR => count != 3,
        COLOR_CMYK | COLOR_YCCK => count != 4,
        _ => count < 1,
    };
    if bad_space {
        return Err(library_error("Bogus JPEG colorspace".to_owned()));
    }
    let conversion = match (frame.out_color_space, frame.color_space) {
        (COLOR_GRAYSCALE, COLOR_GRAYSCALE | COLOR_YCBCR) => Some(Conversion::Grayscale),
        (COLOR_RGB, COLOR_YCBCR) => Some(Conversion::YccToRgb),
        (COLOR_RGB, COLOR_GRAYSCALE) => Some(Conversion::GrayToRgb),
        (COLOR_RGB, COLOR_RGB) | (COLOR_CMYK, COLOR_CMYK) => Some(Conversion::Copy(count as usize)),
        (COLOR_CMYK, COLOR_YCCK) => Some(Conversion::YcckToCmyk),
        (COLOR_GRAYSCALE | COLOR_RGB | COLOR_CMYK, _) => None,
        (out, space) if out == space => Some(Conversion::Copy(count as usize)),
        _ => None,
    };
    conversion.ok_or_else(|| library_error("Unsupported color conversion request".to_owned()))
}

impl ImageDecoder {
    /// `jinit_d_coef_controller` with a full buffer: zeroed blocks,
    /// `jround_up(width_in_blocks, h) × jround_up(height_in_blocks, v)`.
    fn allocate(decompress: &Decompress<'_>) -> Self {
        let count = decompress.frame.component_count as usize;
        let components = decompress.frame.components.as_deref().unwrap_or(&[]);
        let mut coefficients = Vec::with_capacity(count);
        let mut stride = Vec::with_capacity(count);
        for component in &components[..count] {
            let width = round_up(component.width_in_blocks, component.horizontal_sampling);
            let height = round_up(component.height_in_blocks, component.vertical_sampling);
            coefficients.push(vec![[0i16; 64]; width * height]);
            stride.push(width);
        }
        Self {
            coefficients,
            stride,
            entropy: None,
            mcus_per_row: 0,
            input_imcu_row: 0,
        }
    }

    /// `start_input_pass`: `per_scan_setup`, `latch_quant_tables`, the
    /// entropy decoder's `start_pass`.
    fn start_input_pass(&mut self, decompress: &mut Decompress<'_>) -> PdfResult<()> {
        let membership = per_scan_setup(decompress)?;
        latch_quant_tables(decompress)?;
        self.mcus_per_row = decompress.scan_mcus_per_row();
        self.entropy = Some(Entropy::start_pass(decompress, membership)?);
        self.input_imcu_row = 0;
        Ok(())
    }

    /// The input controller until `EOI`: each scan's MCU rows, then the
    /// markers up to the next scan. `first_line` runs once, after the
    /// markers that follow the first scan.
    fn consume_to_end(
        &mut self,
        decompress: &mut Decompress<'_>,
        mut first_line: Option<&mut dyn FnMut() -> PdfResult<()>>,
    ) -> PdfResult<()> {
        loop {
            while self.input_imcu_row < decompress.input.total_imcu_rows {
                self.consume_imcu_row(decompress);
                self.input_imcu_row += 1;
            }
            let reached = decompress.consume_markers()?;
            if reached == Reached::StartOfScan {
                self.start_input_pass(decompress)?;
            }
            if let Some(first_line) = first_line.take() {
                first_line()?;
            }
            if reached == Reached::EndOfImage {
                return Ok(());
            }
        }
    }

    /// `consume_data` for one iMCU row.
    fn consume_imcu_row(&mut self, decompress: &mut Decompress<'_>) {
        let Some(mut entropy) = self.entropy.take() else {
            return;
        };
        let scan_components = decompress.scan.components.clone();
        let components = decompress.frame.components.clone().unwrap_or_default();
        let single = scan_components.len() == 1;
        let rows = if !single {
            1
        } else if self.input_imcu_row + 1 < decompress.input.total_imcu_rows {
            components[scan_components[0]].vertical_sampling as u32
        } else {
            components[scan_components[0]].last_row_height
        };
        let mut blocks = [[0i16; 64]; MAXIMUM_BLOCKS_IN_MCU];
        let mut positions = [(0usize, 0usize); MAXIMUM_BLOCKS_IN_MCU];
        for vertical_offset in 0..rows {
            for column in 0..self.mcus_per_row {
                let mut count = 0;
                for &index in &scan_components {
                    let component = &components[index];
                    let first_row =
                        self.input_imcu_row * component.vertical_sampling as u32 + vertical_offset;
                    for row in first_row..first_row + component.mcu_height {
                        let first_column = column * component.mcu_width;
                        for block_column in first_column..first_column + component.mcu_width {
                            let at = row as usize * self.stride[index] + block_column as usize;
                            positions[count] = (index, at);
                            blocks[count] = self.coefficients[index][at];
                            count += 1;
                        }
                    }
                }
                entropy.decode_mcu(decompress, &mut blocks[..count]);
                for (block, &(index, at)) in blocks[..count].iter().zip(&positions[..count]) {
                    self.coefficients[index][at] = *block;
                }
            }
        }
        self.entropy = Some(entropy);
    }
}

/// `per_scan_setup`: the MCU geometry of the scan's components and the
/// scan component of each MCU block.
fn per_scan_setup(decompress: &mut Decompress<'_>) -> PdfResult<Vec<usize>> {
    let scan_components = decompress.scan.components.clone();
    let components = decompress
        .frame
        .components
        .as_deref_mut()
        .unwrap_or(&mut []);
    if let [only] = scan_components[..] {
        let component = &mut components[only];
        component.mcu_width = 1;
        component.mcu_height = 1;
        component.mcu_blocks = 1;
        component.last_column_width = 1;
        let vertical = component.vertical_sampling as u32;
        let remainder = component.height_in_blocks % vertical;
        component.last_row_height = if remainder == 0 { vertical } else { remainder };
        return Ok(vec![0]);
    }
    let mut membership = Vec::with_capacity(MAXIMUM_BLOCKS_IN_MCU);
    for (member, &index) in scan_components.iter().enumerate() {
        let component = &mut components[index];
        component.mcu_width = component.horizontal_sampling as u32;
        component.mcu_height = component.vertical_sampling as u32;
        component.mcu_blocks = component.mcu_width * component.mcu_height;
        let remainder = component.width_in_blocks % component.mcu_width;
        component.last_column_width = if remainder == 0 {
            component.mcu_width
        } else {
            remainder
        };
        let remainder = component.height_in_blocks % component.mcu_height;
        component.last_row_height = if remainder == 0 {
            component.mcu_height
        } else {
            remainder
        };
        let blocks = component.mcu_blocks as usize;
        if membership.len() + blocks > MAXIMUM_BLOCKS_IN_MCU {
            return Err(library_error(
                "Sampling factors too large for interleaved scan".to_owned(),
            ));
        }
        membership.extend(std::iter::repeat_n(member, blocks));
    }
    Ok(membership)
}

/// `latch_quant_tables`: each scan component's table, copied at its first
/// scan.
fn latch_quant_tables(decompress: &mut Decompress<'_>) -> PdfResult<()> {
    let scan_components = decompress.scan.components.clone();
    for index in scan_components {
        let tables = decompress.quantization_tables;
        let components = decompress
            .frame
            .components
            .as_deref_mut()
            .unwrap_or(&mut []);
        let component = &mut components[index];
        if component.quantization.is_some() {
            continue;
        }
        let number = component.quantization_table_number;
        let table = usize::try_from(number)
            .ok()
            .and_then(|slot| tables.get(slot).copied().flatten())
            .ok_or_else(|| {
                library_error(format!("Quantization table 0x{number:02x} was not defined"))
            })?;
        component.quantization = Some(table);
    }
    Ok(())
}

impl Decompress<'_> {
    /// `MCUs_per_row` of the current scan.
    fn scan_mcus_per_row(&self) -> u32 {
        let components = self.frame.components.as_deref().unwrap_or(&[]);
        if let [only] = self.scan.components[..] {
            return components[only].width_in_blocks;
        }
        super::native::divide_up(
            u64::from(self.frame.width),
            self.input.maximum_horizontal as u64 * 8,
        )
    }
}

/// `jround_up(blocks, factor)` as a count.
fn round_up(blocks: u32, factor: i32) -> usize {
    let factor = factor.max(1) as usize;
    (blocks as usize).div_ceil(factor) * factor
}
