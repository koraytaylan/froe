//! The JDK's native JPEG reader state (`imageioJPEG.c` over the bundled
//! libjpeg 6b): the source manager, `jpeg_read_header` with the JDK's
//! colour-space adjustments and `read_icc_profile`, and the decompressor
//! state that outlives one reading attempt.
//!
//! What persists across `DCTFilter`'s attempts on one reader:
//! - the quantisation and Huffman tables (`JPOOL_PERMANENT`): a later
//!   attempt reuses tables an earlier one defined;
//! - after a failed header read, everything: the state stays
//!   `DSTATE_INHEADER` (or `DSTATE_READY`), and the next `jpeg_read_header`
//!   continues where the error left off, from the source manager's last
//!   synchronisation point (`INPUT_SYNC`) — the error itself never
//!   synchronises, so a marker that failed is read again from its start;
//! - after `jpeg_abort` (`resetLibraryState`, a finished header with
//!   `reset`), only the tables: `init_source` drops the buffer and the next
//!   fill reads from wherever Java's stream stands.
//!
//! The source manager (`imageio_fill_input_buffer`) reads up to 4096 bytes
//! per fill and inserts `FF D9` (a warning only) at the end of the data;
//! `imageio_skip_input_data` skips through Java's `skipBytes`, which always
//! succeeds; `imageio_term_source` pushes back what is left in the buffer.

use super::stream::Stream;
use crate::tika::pdf::cos::{PdfError, PdfResult};

/// `DSTATE_START`.
pub(super) const STATE_START: i32 = 200;
/// `DSTATE_INHEADER`.
pub(super) const STATE_IN_HEADER: i32 = 201;
/// `DSTATE_READY`.
pub(super) const STATE_READY: i32 = 202;

/// `JCS_UNKNOWN`.
pub(super) const COLOR_UNKNOWN: i32 = 0;
/// `JCS_GRAYSCALE`.
pub(super) const COLOR_GRAYSCALE: i32 = 1;
/// `JCS_RGB`.
pub(super) const COLOR_RGB: i32 = 2;
/// `JCS_YCbCr`.
pub(super) const COLOR_YCBCR: i32 = 3;
/// `JCS_CMYK`.
pub(super) const COLOR_CMYK: i32 = 4;
/// `JCS_YCCK`.
pub(super) const COLOR_YCCK: i32 = 5;

/// The stream buffer's size (`INPUT_BUF_SIZE` in `imageioJPEG.c`).
const STREAM_BUFFER: usize = 4096;

/// `JPEG_MAX_DIMENSION`.
const MAXIMUM_DIMENSION: u32 = 65500;
/// `MAX_COMPONENTS`.
const MAXIMUM_COMPONENTS: i32 = 10;
/// `MAX_SAMP_FACTOR`.
const MAXIMUM_SAMPLING: i32 = 4;

/// A libjpeg error (`ERREXIT`): the formatted message, which the JDK
/// throws as an `IIOException`.
pub(super) fn library_error(message: String) -> PdfError {
    PdfError::Io(message)
}

/// One `jpeg_component_info`.
#[derive(Clone, Debug, Default)]
pub(super) struct Component {
    /// `component_id`.
    pub(super) identifier: i32,
    /// `h_samp_factor`.
    pub(super) horizontal_sampling: i32,
    /// `v_samp_factor`.
    pub(super) vertical_sampling: i32,
    /// `quant_tbl_no`.
    pub(super) quantization_table_number: i32,
    /// `dc_tbl_no`.
    pub(super) dc_table_number: i32,
    /// `ac_tbl_no`.
    pub(super) ac_table_number: i32,
    /// `width_in_blocks`.
    pub(super) width_in_blocks: u32,
    /// `height_in_blocks`.
    pub(super) height_in_blocks: u32,
    /// `downsampled_width`.
    pub(super) downsampled_width: u32,
    /// `downsampled_height`.
    pub(super) downsampled_height: u32,
    /// `component_needed`.
    pub(super) needed: bool,
    /// `quant_table`: the table latched at the component's first scan.
    pub(super) quantization: Option<[u16; 64]>,
    /// `MCU_width`.
    pub(super) mcu_width: u32,
    /// `MCU_height`.
    pub(super) mcu_height: u32,
    /// `MCU_blocks`.
    pub(super) mcu_blocks: u32,
    /// `last_col_width`.
    pub(super) last_column_width: u32,
    /// `last_row_height`.
    pub(super) last_row_height: u32,
}

/// One `JHUFF_TBL`: the counts and the symbols (the 256 symbol slots
/// copied whole by `get_dht`; the decoder only reads defined ones).
#[derive(Clone, Debug)]
pub(super) struct HuffmanTable {
    /// `bits[1..=16]` (`bits[0]` unused).
    pub(super) bits: [u8; 17],
    /// `huffval`.
    pub(super) values: [u8; 256],
}

/// A marker `jpeg_save_markers` kept (`APP1` with no data, `APP2` up to
/// 65535 bytes).
#[derive(Clone, Debug)]
pub(super) struct SavedMarker {
    /// The marker code.
    pub(super) marker: u8,
    /// The saved bytes.
    pub(super) data: Vec<u8>,
}

/// The source manager's view of the stream buffer.
#[derive(Debug)]
pub(super) struct Source {
    /// The stream buffer.
    buffer: Vec<u8>,
    /// `next_input_byte`, as an offset into the buffer.
    next: usize,
    /// `bytes_in_buffer`.
    available: usize,
}

/// The local copy of the source position a reader advances and
/// synchronises (`INPUT_VARS` / `INPUT_SYNC`).
#[derive(Clone, Copy, Debug)]
pub(super) struct Cursor {
    /// `next_input_byte`.
    next: usize,
    /// `bytes_in_buffer`.
    available: usize,
}

/// The frame and marker-reader fields `jdmarker.c` sets.
#[derive(Debug, Default)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "libjpeg's independent boolean fields, one for one"
)]
pub(super) struct Frame {
    /// `image_width`.
    pub(super) width: u32,
    /// `image_height`.
    pub(super) height: u32,
    /// `data_precision`.
    pub(super) precision: i32,
    /// `num_components`.
    pub(super) component_count: i32,
    /// `progressive_mode`.
    pub(super) progressive: bool,
    /// `arith_code`.
    pub(super) arithmetic: bool,
    /// `comp_info` (`None` until `get_sof` allocates it).
    pub(super) components: Option<Vec<Component>>,
    /// `restart_interval`.
    pub(super) restart_interval: u32,
    /// `saw_JFIF_marker`.
    pub(super) saw_jfif: bool,
    /// `saw_Adobe_marker`.
    pub(super) saw_adobe: bool,
    /// `Adobe_transform`.
    pub(super) adobe_transform: u8,
    /// `jpeg_color_space`.
    pub(super) color_space: i32,
    /// `out_color_space`.
    pub(super) out_color_space: i32,
    /// `marker->saw_SOI`.
    pub(super) saw_soi: bool,
    /// `marker->saw_SOF`.
    pub(super) saw_sof: bool,
    /// `unread_marker`.
    pub(super) unread_marker: i32,
    /// `marker->next_restart_num`.
    pub(super) next_restart_number: i32,
    /// `marker_list`.
    pub(super) saved_markers: Vec<SavedMarker>,
}

/// The current scan's parameters (`get_sos`).
#[derive(Debug, Default)]
pub(super) struct ScanHeader {
    /// `cur_comp_info`, as indices into the components.
    pub(super) components: Vec<usize>,
    /// `Ss`.
    pub(super) spectral_start: i32,
    /// `Se`.
    pub(super) spectral_end: i32,
    /// `Ah`.
    pub(super) approximation_high: i32,
    /// `Al`.
    pub(super) approximation_low: i32,
}

/// The input controller (`jdinput.c`) and the frame geometry
/// `initial_setup` derives.
#[derive(Debug, Default)]
pub(super) struct Input {
    /// `inheaders`.
    pub(super) in_headers: bool,
    /// `has_multiple_scans`.
    pub(super) multiple_scans: bool,
    /// `eoi_reached`.
    pub(super) end_reached: bool,
    /// `input_scan_number`.
    pub(super) scan_number: i32,
    /// `max_h_samp_factor`.
    pub(super) maximum_horizontal: i32,
    /// `max_v_samp_factor`.
    pub(super) maximum_vertical: i32,
    /// `total_iMCU_rows`.
    pub(super) total_imcu_rows: u32,
    /// `coef_bits` (progressive only).
    pub(super) coefficient_bits: Option<Vec<[i32; 64]>>,
}

/// What `setImageData` receives from a finished header.
#[derive(Clone, Debug)]
pub(super) struct ImageData {
    /// `image_width`.
    pub(super) width: u32,
    /// `image_height`.
    pub(super) height: u32,
    /// `jpeg_color_space` after the JDK's adjustments.
    pub(super) color_space: i32,
    /// `out_color_space`.
    pub(super) out_color_space: i32,
    /// `num_components`.
    pub(super) component_count: i32,
    /// The ICC profile `read_icc_profile` assembled.
    pub(super) icc_profile: Option<Vec<u8>>,
}

/// `readImageHeader`'s outcome.
#[derive(Debug)]
pub(super) enum Header {
    /// `JPEG_HEADER_TABLES_ONLY`: tables and an `EOI`, no image.
    TablesOnly,
    /// A frame and its first scan header.
    Image(ImageData),
}

/// `jpeg_decompress_struct` with the JDK's source manager.
#[derive(Debug)]
pub(super) struct Decompress<'a> {
    /// Java's stream (`readInputData`, `skipInputBytes`, `pushBack`).
    pub(super) stream: Stream<'a>,
    /// The source manager.
    pub(super) source: Source,
    /// `global_state`.
    pub(super) state: i32,
    /// `quant_tbl_ptrs`.
    pub(super) quantization_tables: [Option<[u16; 64]>; 4],
    /// `dc_huff_tbl_ptrs`.
    pub(super) dc_tables: [Option<HuffmanTable>; 4],
    /// `ac_huff_tbl_ptrs`.
    pub(super) ac_tables: [Option<HuffmanTable>; 4],
    /// The frame and marker-reader state.
    pub(super) frame: Frame,
    /// The current scan header.
    pub(super) scan: ScanHeader,
    /// The input controller.
    pub(super) input: Input,
}

impl<'a> Decompress<'a> {
    /// A fresh decompressor (`jpeg_create_decompress`, `setSource`).
    pub(super) fn new(stream: Stream<'a>) -> Self {
        Self {
            stream,
            source: Source {
                buffer: vec![0; STREAM_BUFFER],
                next: 0,
                available: 0,
            },
            state: STATE_START,
            quantization_tables: [None; 4],
            dc_tables: [None, None, None, None],
            ac_tables: [None, None, None, None],
            frame: Frame::default(),
            scan: ScanHeader::default(),
            input: Input {
                in_headers: true,
                ..Input::default()
            },
        }
    }

    /// The source position as a local cursor (`INPUT_VARS`).
    pub(super) fn cursor(&self) -> Cursor {
        Cursor {
            next: self.source.next,
            available: self.source.available,
        }
    }

    /// `INPUT_SYNC`.
    pub(super) fn sync(&mut self, cursor: Cursor) {
        self.source.next = cursor.next;
        self.source.available = cursor.available;
    }

    /// `INPUT_BYTE`: refills (moving the source to the new buffer) when the
    /// cursor ran dry.
    pub(super) fn input_byte(&mut self, cursor: &mut Cursor) -> u8 {
        if cursor.available == 0 {
            self.fill_input_buffer();
            *cursor = self.cursor();
        }
        cursor.available -= 1;
        let byte = self.source.buffer[cursor.next];
        cursor.next += 1;
        byte
    }

    /// `INPUT_2BYTES`.
    pub(super) fn input_two_bytes(&mut self, cursor: &mut Cursor) -> u32 {
        let high = u32::from(self.input_byte(cursor));
        (high << 8) + u32::from(self.input_byte(cursor))
    }

    /// The next byte straight from the source (the entropy decoder's bit
    /// reader keeps no local copy that could diverge: it never fails).
    pub(super) fn source_byte(&mut self) -> u8 {
        let mut cursor = self.cursor();
        let byte = self.input_byte(&mut cursor);
        self.sync(cursor);
        byte
    }

    /// `imageio_fill_input_buffer`: up to 4096 bytes, or `FF D9` at the end.
    pub(super) fn fill_input_buffer(&mut self) {
        let mut count = self.stream.fill(&mut self.source.buffer);
        if count == 0 {
            self.source.buffer[0] = 0xff;
            self.source.buffer[1] = 0xd9;
            count = 2;
        }
        self.source.next = 0;
        self.source.available = count;
    }

    /// `imageio_skip_input_data`.
    pub(super) fn skip_input_data(&mut self, count: i64) -> PdfResult<()> {
        let Ok(wanted) = usize::try_from(count) else {
            return Ok(());
        };
        if self.source.available >= wanted {
            self.source.next += wanted;
            self.source.available -= wanted;
            return Ok(());
        }
        let rest = count - self.source.available as i64;
        self.source.next = 0;
        self.source.available = 0;
        // `skipBytes` always reports the whole count: no `FF D9` here.
        self.stream.skip(rest)?;
        Ok(())
    }

    /// `imageio_term_source`: push back the unread buffer.
    pub(super) fn term_source(&mut self) -> PdfResult<()> {
        if self.source.available > 0 {
            let position = self.stream.position() - self.source.available as i64;
            self.stream.seek(position)?;
            self.source.available = 0;
        }
        Ok(())
    }

    /// `init_source`.
    fn init_source(&mut self) {
        self.source.next = 0;
        self.source.available = 0;
    }

    /// `jpeg_abort`: the image pool and the saved markers go, the tables
    /// stay.
    pub(super) fn abort(&mut self) {
        self.state = STATE_START;
        self.frame.saved_markers.clear();
    }

    /// `readImageHeader(clearFirst, reset)`.
    pub(super) fn read_image_header(
        &mut self,
        clear_first: bool,
        reset: bool,
    ) -> PdfResult<Header> {
        if clear_first {
            self.init_source();
        }
        if self.state != STATE_START && self.state != STATE_IN_HEADER {
            return Err(bad_state(self.state));
        }
        if self.state == STATE_START {
            self.reset_input_controller();
            self.init_source();
            self.state = STATE_IN_HEADER;
        }
        match self.consume_markers()? {
            super::markers::Reached::EndOfImage => {
                self.abort();
                self.term_source()?;
                Ok(Header::TablesOnly)
            }
            super::markers::Reached::StartOfScan => {
                self.default_decompress_parms();
                self.state = STATE_READY;
                self.adjust_color_space();
                let icc_profile = read_icc_profile(&self.frame.saved_markers)?;
                let data = ImageData {
                    width: self.frame.width,
                    height: self.frame.height,
                    color_space: self.frame.color_space,
                    out_color_space: self.frame.out_color_space,
                    component_count: self.frame.component_count,
                    icc_profile,
                };
                if reset {
                    self.abort();
                }
                Ok(Header::Image(data))
            }
        }
    }

    /// `reset_input_controller` with `reset_marker_reader`.
    fn reset_input_controller(&mut self) {
        self.input.multiple_scans = false;
        self.input.end_reached = false;
        self.input.in_headers = true;
        self.input.coefficient_bits = None;
        self.input.scan_number = 0;
        self.frame.components = None;
        self.frame.unread_marker = 0;
        self.frame.saw_soi = false;
        self.frame.saw_sof = false;
    }

    /// `consume_markers`; past the headers, a scan's `start_input_pass` is
    /// the caller's (it owns the coefficient buffers).
    pub(super) fn consume_markers(&mut self) -> PdfResult<super::markers::Reached> {
        use super::markers::Reached;
        if self.input.end_reached {
            return Ok(Reached::EndOfImage);
        }
        let reached = self.read_markers()?;
        match reached {
            Reached::StartOfScan => {
                if self.input.in_headers {
                    self.initial_setup()?;
                    self.input.in_headers = false;
                } else if !self.input.multiple_scans {
                    return Err(library_error("Didn't expect more than one scan".to_owned()));
                }
            }
            Reached::EndOfImage => {
                self.input.end_reached = true;
                if self.input.in_headers && self.frame.saw_sof {
                    return Err(library_error(
                        "Invalid JPEG file structure: missing SOS marker".to_owned(),
                    ));
                }
            }
        }
        Ok(reached)
    }

    /// `initial_setup`: the frame checks and geometry, at the first `SOS`.
    fn initial_setup(&mut self) -> PdfResult<()> {
        let frame = &mut self.frame;
        if frame.height > MAXIMUM_DIMENSION || frame.width > MAXIMUM_DIMENSION {
            return Err(library_error(format!(
                "Maximum supported image dimension is {MAXIMUM_DIMENSION} pixels"
            )));
        }
        if frame.precision != 8 {
            return Err(library_error(format!(
                "Unsupported JPEG data precision {}",
                frame.precision
            )));
        }
        if frame.component_count > MAXIMUM_COMPONENTS {
            return Err(library_error(format!(
                "Too many color components: {}, max {MAXIMUM_COMPONENTS}",
                frame.component_count
            )));
        }
        let count = frame.component_count.max(0) as usize;
        let components = frame.components.get_or_insert_with(Vec::new);
        if components.len() < count {
            components.resize(count, Component::default());
        }
        let (mut maximum_horizontal, mut maximum_vertical) = (1, 1);
        for component in &components[..count] {
            let bad = |factor: i32| factor <= 0 || factor > MAXIMUM_SAMPLING;
            if bad(component.horizontal_sampling) || bad(component.vertical_sampling) {
                return Err(library_error("Bogus sampling factors".to_owned()));
            }
            maximum_horizontal = maximum_horizontal.max(component.horizontal_sampling);
            maximum_vertical = maximum_vertical.max(component.vertical_sampling);
        }
        let (width, height) = (u64::from(frame.width), u64::from(frame.height));
        for component in &mut components[..count] {
            let horizontal = component.horizontal_sampling as u64;
            let vertical = component.vertical_sampling as u64;
            component.width_in_blocks =
                divide_up(width * horizontal, maximum_horizontal as u64 * 8);
            component.height_in_blocks = divide_up(height * vertical, maximum_vertical as u64 * 8);
            component.downsampled_width = divide_up(width * horizontal, maximum_horizontal as u64);
            component.downsampled_height = divide_up(height * vertical, maximum_vertical as u64);
            component.needed = true;
            component.quantization = None;
        }
        self.input.maximum_horizontal = maximum_horizontal;
        self.input.maximum_vertical = maximum_vertical;
        self.input.total_imcu_rows = divide_up(height, maximum_vertical as u64 * 8);
        self.input.multiple_scans =
            (self.scan.components.len() as i32) < frame.component_count || frame.progressive;
        Ok(())
    }

    /// `default_decompress_parms`: the colour spaces from the component
    /// count and the markers.
    fn default_decompress_parms(&mut self) {
        let frame = &mut self.frame;
        let identifiers: Vec<i32> = frame
            .components
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .map(|component| component.identifier)
            .collect();
        let (color_space, out_color_space) = match frame.component_count {
            1 => (COLOR_GRAYSCALE, COLOR_GRAYSCALE),
            3 => {
                let color_space = if frame.saw_jfif {
                    COLOR_YCBCR
                } else if frame.saw_adobe {
                    if frame.adobe_transform == 0 {
                        COLOR_RGB
                    } else {
                        COLOR_YCBCR
                    }
                } else if identifiers.get(..3) == Some(&[82, 71, 66][..]) {
                    COLOR_RGB
                } else {
                    COLOR_YCBCR
                };
                (color_space, COLOR_RGB)
            }
            4 => {
                let color_space = if !frame.saw_adobe || frame.adobe_transform == 0 {
                    COLOR_CMYK
                } else {
                    COLOR_YCCK
                };
                (color_space, COLOR_CMYK)
            }
            _ => (COLOR_UNKNOWN, COLOR_UNKNOWN),
        };
        frame.color_space = color_space;
        frame.out_color_space = out_color_space;
    }

    /// The JDK's adjustments in `readImageHeader`: Adobe transforms that
    /// contradict the colour space, and component identifiers and sampling
    /// that imply another.
    fn adjust_color_space(&mut self) {
        let frame = &mut self.frame;
        let components = frame.components.as_deref().unwrap_or(&[]);
        let sampling = |index: usize| {
            components.get(index).map_or((0, 0), |component| {
                (component.horizontal_sampling, component.vertical_sampling)
            })
        };
        let exif = frame
            .saved_markers
            .first()
            .is_some_and(|marker| marker.marker == 0xe1);
        match frame.color_space {
            COLOR_YCBCR if frame.saw_adobe => {
                if frame.adobe_transform != 1 {
                    frame.color_space = COLOR_UNKNOWN;
                    frame.out_color_space = COLOR_UNKNOWN;
                }
            }
            COLOR_YCBCR if !frame.saw_jfif && !exif => {
                let identifiers: Vec<i32> = components
                    .iter()
                    .take(3)
                    .map(|component| component.identifier)
                    .collect();
                let same = sampling(1) == sampling(0) && sampling(2) == sampling(0);
                if identifiers != [1, 2, 3] && same {
                    frame.color_space = COLOR_RGB;
                }
            }
            COLOR_YCCK if frame.saw_adobe && frame.adobe_transform != 2 => {
                frame.color_space = COLOR_UNKNOWN;
                frame.out_color_space = COLOR_UNKNOWN;
            }
            COLOR_CMYK => {
                let ((h0, v0), (h1, v1), (h2, v2)) = (sampling(0), sampling(1), sampling(2));
                if (h1 > h0 && h2 > h0) || (v1 > v0 && v2 > v0) {
                    frame.color_space = COLOR_YCCK;
                }
            }
            _ => {}
        }
    }
}

/// `JERR_BAD_STATE`.
pub(super) fn bad_state(state: i32) -> PdfError {
    library_error(format!("Improper call to JPEG library in state {state}"))
}

/// `jdiv_round_up` (the results fit: dimensions are at most 65535).
pub(super) fn divide_up(dividend: u64, divisor: u64) -> u32 {
    dividend.div_ceil(divisor.max(1)) as u32
}

/// The `ICC_PROFILE\0` signature of an `APP2` profile chunk.
const ICC_SIGNATURE: &[u8; 12] = b"ICC_PROFILE\0";
/// `ICC_OVERHEAD_LEN`.
const ICC_OVERHEAD: usize = 14;
/// `MAX_BYTES_IN_MARKER`.
const MAXIMUM_MARKER_BYTES: usize = 65533;

/// `read_icc_profile`: the profile the saved `APP2` chunks assemble, or the
/// JDK's `IIOException` for inconsistent chunks.
fn read_icc_profile(markers: &[SavedMarker]) -> PdfResult<Option<Vec<u8>>> {
    let invalid = |what: &str| PdfError::Io(format!("Invalid icc profile: {what}"));
    let mut chunks: Vec<Option<&SavedMarker>> = vec![None; 256];
    let (mut chunk_count, mut found) = (0usize, 0usize);
    for marker in markers.iter().filter(|marker| is_icc(marker)) {
        let count = usize::from(marker.data[13]);
        if chunk_count == 0 {
            chunk_count = count;
        } else if chunk_count != count {
            return Err(invalid("inconsistent num_markers fields"));
        }
        let sequence = usize::from(marker.data[12]);
        if sequence > chunk_count {
            return Err(invalid("bad sequence number"));
        }
        if chunks[sequence].is_some() {
            return Err(invalid("duplicate sequence numbers"));
        }
        chunks[sequence] = Some(marker);
        found += 1;
    }
    if chunk_count == 0 {
        return Ok(None);
    }
    if chunk_count != found {
        return Err(invalid("invalid number of icc markers"));
    }
    let first = usize::from(chunks[0].is_none());
    let mut total = 0usize;
    for chunk in &chunks[first..found + first] {
        let Some(chunk) = chunk else {
            return Err(invalid("missing sequence number"));
        };
        let length = chunk.data.len();
        if !(ICC_OVERHEAD..=MAXIMUM_MARKER_BYTES).contains(&length) {
            return Err(invalid("invalid data length"));
        }
        total += length - ICC_OVERHEAD;
    }
    if total == 0 {
        return Err(invalid("found only empty markers"));
    }
    let mut profile = Vec::with_capacity(total);
    for chunk in chunks[first..found + first].iter().flatten() {
        profile.extend_from_slice(&chunk.data[ICC_OVERHEAD..]);
    }
    Ok(Some(profile))
}

/// `marker_is_icc`.
fn is_icc(marker: &SavedMarker) -> bool {
    marker.marker == 0xe2
        && marker.data.len() >= ICC_OVERHEAD
        && marker.data.starts_with(ICC_SIGNATURE)
}
