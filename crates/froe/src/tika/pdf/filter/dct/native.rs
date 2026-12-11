//! The decompressor the JPEG reader keeps for its whole life: libjpeg 6b's
//! decompression object and its header-side API (`jpeg_read_header`,
//! `jpeg_consume_input`, the input controller of `jdinput.c`,
//! `default_decompress_parms`, `jpeg_abort`) over the reader's data source,
//! plus what the JDK's native glue does around a header: the colour-space
//! adjustments and the ICC profile assembled from `APP2` markers.
//!
//! The libjpeg parts are ports of the Independent JPEG Group's release 6b
//! (`jdapimin.c`, `jdinput.c`, `jcomapi.c`; IJG licence, see
//! `THIRD-PARTY.md`). The data source, the glue and the state the reader
//! keeps between attempts were written clean-room from
//! `docs/clean-room/spec-java-imageio-jpeg.md` §2.3–§2.5 and black-box
//! probes (`tests/fixtures/clean-room/wp15-imageio-jpeg/`); no JDK or
//! prior-port source consulted.
//!
//! - **Source.** Fills of up to 4096 bytes from the stream; at the end of
//!   the data a fill supplies `FF D9` (libjpeg only warns). A skip beyond
//!   the buffer skips the rest in the stream. When a call completes
//!   normally the bytes libjpeg did not consume are given back (the stream
//!   is repositioned after the last consumed byte).
//! - **State.** A failed header leaves the object mid-header: the next
//!   header call resumes where the marker reader last synchronised. The
//!   tables defined so far live as long as the object.

use super::markers::Reached;
use super::stream::ImageStream;
use crate::tika::pdf::cos::{PdfError, PdfResult};

/// The data source's buffer size.
const BUFFER_SIZE: usize = 4096;
/// `JPEG_MAX_DIMENSION`.
const MAXIMUM_DIMENSION: u32 = 65500;
/// `MAX_COMPONENTS`.
const MAXIMUM_COMPONENTS: i32 = 10;
/// `MAX_SAMP_FACTOR`.
const MAXIMUM_SAMPLING: i32 = 4;
/// The `ICC_PROFILE\0` tag that opens an ICC chunk.
const ICC_TAG: &[u8; 12] = b"ICC_PROFILE\0";
/// An ICC chunk's header: the tag, its sequence number and count.
const ICC_HEADER: usize = 14;

/// A libjpeg error (`ERREXIT`): the reader throws it as an `IIOException`
/// with libjpeg's formatted message.
pub(super) fn library_error(message: String) -> PdfError {
    PdfError::Io(message)
}

/// `J_COLOR_SPACE`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ColorSpace {
    /// `JCS_UNKNOWN`.
    #[default]
    Unknown,
    /// `JCS_GRAYSCALE`.
    Grayscale,
    /// `JCS_RGB`.
    Rgb,
    /// `JCS_YCbCr`.
    YCbCr,
    /// `JCS_CMYK`.
    Cmyk,
    /// `JCS_YCCK`.
    Ycck,
}

/// `JCS_UNKNOWN`, as `get_soi` resets the colour space to it.
pub(super) const COLOR_UNKNOWN: ColorSpace = ColorSpace::Unknown;

/// `jpeg_component_info`.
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
    /// `quant_table`: the table latched at the component's first scan.
    pub(super) quantization: Option<[u16; 64]>,
}

/// `JHUFF_TBL`.
#[derive(Clone, Debug)]
pub(super) struct HuffmanTable {
    /// `bits[1..=16]`: the count of codes of each length.
    pub(super) bits: [u8; 17],
    /// `huffval`.
    pub(super) values: [u8; 256],
}

/// A marker kept by `jpeg_save_markers` (`APP1` with no data, `APP2`).
#[derive(Clone, Debug)]
pub(super) struct SavedMarker {
    /// The marker code.
    pub(super) marker: u8,
    /// The data kept.
    pub(super) data: Vec<u8>,
}

/// The frame-level fields of the decompression object and its marker
/// reader.
#[derive(Debug, Default)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "libjpeg's flags, as it keeps them"
)]
pub(super) struct Frame {
    /// `unread_marker`.
    pub(super) unread_marker: i32,
    /// `saw_SOI`.
    pub(super) saw_soi: bool,
    /// `saw_SOF`.
    pub(super) saw_sof: bool,
    /// `restart_interval`.
    pub(super) restart_interval: u32,
    /// `jpeg_color_space`.
    pub(super) color_space: ColorSpace,
    /// `out_color_space`.
    pub(super) out_color_space: ColorSpace,
    /// `saw_JFIF_marker`.
    pub(super) saw_jfif: bool,
    /// `saw_Adobe_marker`.
    pub(super) saw_adobe: bool,
    /// `Adobe_transform`.
    pub(super) adobe_transform: u8,
    /// `progressive_mode`.
    pub(super) progressive: bool,
    /// `arith_code`.
    pub(super) arithmetic: bool,
    /// `data_precision`.
    pub(super) precision: i32,
    /// `image_height`.
    pub(super) height: u32,
    /// `image_width`.
    pub(super) width: u32,
    /// `num_components`.
    pub(super) component_count: i32,
    /// `comp_info`, `None` until `get_sof` allocates it.
    pub(super) components: Option<Vec<Component>>,
    /// The marker reader's `next_restart_num`.
    pub(super) next_restart_number: i32,
    /// `marker_list`.
    pub(super) saved_markers: Vec<SavedMarker>,
}

/// The current scan (`comps_in_scan`, `cur_comp_info`, `Ss`, `Se`, `Ah`,
/// `Al`).
#[derive(Debug, Default)]
pub(super) struct Scan {
    /// The frame component of each scan component.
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

/// The input controller and what `initial_setup` computes.
#[derive(Debug, Default)]
pub(super) struct Input {
    /// `input_scan_number`.
    pub(super) scan_number: i32,
    /// `coef_bits` of a progressive image, once decoding starts.
    pub(super) coefficient_bits: Option<Vec<[i32; 64]>>,
    /// `max_h_samp_factor`.
    pub(super) maximum_horizontal: i32,
    /// `max_v_samp_factor`.
    pub(super) maximum_vertical: i32,
    /// `total_iMCU_rows`.
    pub(super) total_rows: u32,
    /// `has_multiple_scans`.
    pub(super) multiple_scans: bool,
    /// `eoi_reached`.
    pub(super) end_reached: bool,
    /// `inheaders`.
    pub(super) in_headers: bool,
}

/// `global_state`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum State {
    /// `DSTATE_START`.
    Start = 200,
    /// `DSTATE_INHEADER`.
    InHeader = 201,
    /// `DSTATE_READY`.
    Ready = 202,
}

/// The data source: the buffer of the last fill and the next byte in it.
#[derive(Debug)]
struct Source {
    /// The bytes of the last fill.
    buffer: Vec<u8>,
    /// `next_input_byte`, as an index into `buffer`.
    next: usize,
    /// The stream position right after the last fill, or `None` when the
    /// buffer holds nothing to give back.
    filled_to: Option<u64>,
    /// Whether the buffer holds the fake `EOI` of an exhausted stream.
    fake: bool,
}

/// A local copy of the source's position, as libjpeg's marker reader keeps
/// one (`INPUT_VARS`) and stores back with `INPUT_SYNC`.
#[derive(Clone, Copy, Debug)]
pub(super) struct Cursor {
    /// The index into the source's buffer.
    next: usize,
}

/// What a header read found.
#[derive(Debug)]
pub(super) enum Header {
    /// An `EOI` before any image: a tables-only datastream.
    TablesOnly,
    /// An image: its `SOS` was reached.
    Image(ImageHeader),
}

/// What the glue hands the reader about an image once its header is read.
#[derive(Clone, Debug, Default)]
pub(super) struct ImageHeader {
    /// `image_width`.
    pub(super) width: u32,
    /// `image_height`.
    pub(super) height: u32,
    /// `num_components`.
    pub(super) components: i32,
    /// `jpeg_color_space` after the glue's adjustments.
    pub(super) color_space: ColorSpace,
    /// The ICC profile assembled from the `APP2` chunks.
    pub(super) profile: Option<Vec<u8>>,
}

/// The decompression object over the reader's stream.
#[derive(Debug)]
pub(super) struct Decompress<'a> {
    /// The reader's stream (the Java side moves it too).
    pub(super) stream: ImageStream<'a>,
    /// The data source.
    source: Source,
    /// Frame and marker-reader state.
    pub(super) frame: Frame,
    /// The current scan.
    pub(super) scan: Scan,
    /// The input controller.
    pub(super) input: Input,
    /// `dc_huff_tbl_ptrs`.
    pub(super) dc_tables: [Option<HuffmanTable>; 4],
    /// `ac_huff_tbl_ptrs`.
    pub(super) ac_tables: [Option<HuffmanTable>; 4],
    /// `quant_tbl_ptrs`.
    pub(super) quantization_tables: [Option<[u16; 64]>; 4],
    /// `global_state`.
    pub(super) state: State,
}

impl<'a> Decompress<'a> {
    /// `jpeg_create_decompress` over the reader's stream.
    pub(super) fn new(stream: ImageStream<'a>) -> Self {
        Self {
            stream,
            source: Source {
                buffer: Vec::new(),
                next: 0,
                filled_to: None,
                fake: false,
            },
            frame: Frame::default(),
            scan: Scan::default(),
            input: Input {
                in_headers: true,
                ..Input::default()
            },
            dc_tables: Default::default(),
            ac_tables: Default::default(),
            quantization_tables: [None; 4],
            state: State::Start,
        }
    }

    // ---- The data source -------------------------------------------------

    /// `fill_input_buffer`: up to 4096 bytes, or a fake `EOI`.
    fn fill(&mut self) {
        let mut buffer = vec![0u8; BUFFER_SIZE];
        let count = self.stream.read_into(&mut buffer);
        self.source.fake = count <= 0;
        if self.source.fake {
            buffer = vec![0xff, 0xd9];
        } else {
            buffer.truncate(count as usize);
        }
        self.source.buffer = buffer;
        self.source.next = 0;
        self.source.filled_to = Some(self.stream.position());
    }

    /// `INPUT_VARS`.
    pub(super) fn cursor(&self) -> Cursor {
        Cursor {
            next: self.source.next,
        }
    }

    /// `INPUT_BYTE` through a cursor: a fill moves the source to the new
    /// buffer's start, as libjpeg's `MAKE_BYTE_AVAIL` does.
    pub(super) fn input_byte(&mut self, cursor: &mut Cursor) -> u8 {
        if cursor.next >= self.source.buffer.len() {
            self.fill();
            cursor.next = 0;
        }
        let byte = self.source.buffer[cursor.next];
        cursor.next += 1;
        byte
    }

    /// `INPUT_2BYTES`.
    pub(super) fn input_two_bytes(&mut self, cursor: &mut Cursor) -> u32 {
        let high = u32::from(self.input_byte(cursor));
        (high << 8) + u32::from(self.input_byte(cursor))
    }

    /// `INPUT_SYNC`.
    pub(super) fn sync(&mut self, cursor: Cursor) {
        self.source.next = cursor.next;
    }

    /// One byte straight from the source (the entropy decoder's reads).
    pub(super) fn source_byte(&mut self) -> u8 {
        let mut cursor = self.cursor();
        let byte = self.input_byte(&mut cursor);
        self.sync(cursor);
        byte
    }

    /// `skip_input_data`: within the buffer, or the rest through the
    /// stream (which never reports a short skip).
    #[allow(
        clippy::unnecessary_wraps,
        reason = "the marker reader's source manager call can fail in general"
    )]
    pub(super) fn skip_input_data(&mut self, count: i64) -> PdfResult<()> {
        let left = (self.source.buffer.len() - self.source.next) as i64;
        if count <= left {
            self.source.next += count as usize;
        } else {
            let _ = self.stream.skip_bytes(count - left);
            self.source.next = self.source.buffer.len();
            self.source.filled_to = Some(self.stream.position());
        }
        Ok(())
    }

    /// Gives the unconsumed bytes back: the stream moves to just after the
    /// last byte libjpeg consumed, and the buffer is emptied. A fake `EOI`
    /// gives nothing back.
    pub(super) fn push_back(&mut self) {
        if let Some(filled_to) = self.source.filled_to.take()
            && !self.source.fake
        {
            let left = (self.source.buffer.len() - self.source.next) as u64;
            self.stream.set_position(filled_to - left);
        }
        self.source.buffer.clear();
        self.source.next = 0;
        self.source.fake = false;
    }

    /// Discards the buffer if the Java side moved the stream since the
    /// last fill (the bytes in it no longer follow the stream's position).
    fn follow_stream(&mut self) {
        if self.source.filled_to != Some(self.stream.position()) {
            self.source.buffer.clear();
            self.source.next = 0;
            self.source.filled_to = None;
        }
    }

    // ---- Header reading --------------------------------------------------

    /// `jpeg_abort`: back to the start state; the tables stay.
    pub(super) fn abort(&mut self) {
        self.state = State::Start;
        self.frame.saved_markers.clear();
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

    /// The glue's header read: `jpeg_read_header(cinfo, FALSE)` from where
    /// the object stands, then the colour-space adjustments and the ICC
    /// profile; with `reset`, the object goes back to the start state
    /// afterwards. A failure leaves the object where libjpeg stopped.
    pub(super) fn read_header(&mut self, reset: bool) -> PdfResult<Header> {
        self.follow_stream();
        match self.state {
            State::Start => {
                self.reset_input_controller();
                self.source.buffer.clear();
                self.source.next = 0;
                self.source.filled_to = None;
                self.state = State::InHeader;
            }
            State::InHeader => {}
            State::Ready => {
                return Err(library_error(format!(
                    "Improper call to JPEG library in state {}",
                    self.state as i32
                )));
            }
        }
        match self.consume_markers()? {
            Reached::EndOfImage => {
                self.abort();
                self.push_back();
                Ok(Header::TablesOnly)
            }
            Reached::StartOfScan => {
                self.default_parameters();
                self.state = State::Ready;
                self.adjust_color_spaces();
                let profile = self.assemble_profile()?;
                let header = ImageHeader {
                    width: self.frame.width,
                    height: self.frame.height,
                    components: self.frame.component_count,
                    color_space: self.frame.color_space,
                    profile,
                };
                // Only a reset header gives its buffer back; otherwise
                // decoding goes on from it (a fake EOI's rest included).
                if reset {
                    self.abort();
                    self.push_back();
                }
                Ok(Header::Image(header))
            }
        }
    }

    /// `consume_markers`; a later scan's `start_input_pass` is the
    /// caller's (it needs the coefficient controller).
    pub(super) fn consume_markers(&mut self) -> PdfResult<Reached> {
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

    /// The frame's components.
    pub(super) fn components(&self) -> &[Component] {
        let count = self.frame.component_count.max(0) as usize;
        let components = self.frame.components.as_deref().unwrap_or(&[]);
        &components[..count.min(components.len())]
    }

    /// `initial_setup`.
    fn initial_setup(&mut self) -> PdfResult<()> {
        let frame = &self.frame;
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
        let (mut horizontal, mut vertical) = (1, 1);
        for component in self.components() {
            let (h, v) = (component.horizontal_sampling, component.vertical_sampling);
            if !(1..=MAXIMUM_SAMPLING).contains(&h) || !(1..=MAXIMUM_SAMPLING).contains(&v) {
                return Err(library_error("Bogus sampling factors".to_owned()));
            }
            horizontal = horizontal.max(h);
            vertical = vertical.max(v);
        }
        self.input.maximum_horizontal = horizontal;
        self.input.maximum_vertical = vertical;
        let (width, height) = (u64::from(self.frame.width), u64::from(self.frame.height));
        let count = self.components().len();
        if let Some(components) = self.frame.components.as_mut() {
            for component in components.iter_mut().take(count) {
                let h = component.horizontal_sampling as u64;
                let v = component.vertical_sampling as u64;
                component.width_in_blocks = (width * h).div_ceil(horizontal as u64 * 8) as u32;
                component.height_in_blocks = (height * v).div_ceil(vertical as u64 * 8) as u32;
                component.downsampled_width = (width * h).div_ceil(horizontal as u64) as u32;
                component.downsampled_height = (height * v).div_ceil(vertical as u64) as u32;
                component.quantization = None;
            }
        }
        self.input.total_rows = height.div_ceil(vertical as u64 * 8) as u32;
        self.input.multiple_scans = self.scan.components.len() < count || self.frame.progressive;
        Ok(())
    }

    /// `default_decompress_parms`' colour spaces.
    fn default_parameters(&mut self) {
        let frame = &mut self.frame;
        let (jpeg, out) = match frame.component_count {
            1 => (ColorSpace::Grayscale, ColorSpace::Grayscale),
            3 => {
                let identifiers: Vec<i32> = frame
                    .components
                    .as_deref()
                    .unwrap_or(&[])
                    .iter()
                    .take(3)
                    .map(|component| component.identifier)
                    .collect();
                let jpeg = if frame.saw_jfif {
                    ColorSpace::YCbCr
                } else if frame.saw_adobe {
                    if frame.adobe_transform == 0 {
                        ColorSpace::Rgb
                    } else {
                        ColorSpace::YCbCr
                    }
                } else if identifiers == [82, 71, 66] {
                    ColorSpace::Rgb
                } else {
                    ColorSpace::YCbCr
                };
                (jpeg, ColorSpace::Rgb)
            }
            4 => {
                let jpeg = if frame.saw_adobe && frame.adobe_transform == 0 {
                    ColorSpace::Cmyk
                } else if frame.saw_adobe {
                    ColorSpace::Ycck
                } else {
                    ColorSpace::Cmyk
                };
                (jpeg, ColorSpace::Cmyk)
            }
            _ => (ColorSpace::Unknown, ColorSpace::Unknown),
        };
        frame.color_space = jpeg;
        frame.out_color_space = out;
    }

    /// The JDK glue's corrections to libjpeg's guess.
    fn adjust_color_spaces(&mut self) {
        let components = self.components().to_vec();
        let frame = &mut self.frame;
        let sampling = |index: usize| {
            components
                .get(index)
                .map(|component| (component.horizontal_sampling, component.vertical_sampling))
        };
        match frame.color_space {
            ColorSpace::YCbCr => {
                let exif = frame
                    .saved_markers
                    .first()
                    .is_some_and(|marker| marker.marker == 0xe1);
                if frame.saw_adobe && frame.adobe_transform != 1 {
                    frame.color_space = ColorSpace::Unknown;
                    frame.out_color_space = ColorSpace::Unknown;
                } else if !frame.saw_jfif && !exif {
                    let identifiers: Vec<i32> = components
                        .iter()
                        .take(3)
                        .map(|component| component.identifier)
                        .collect();
                    if identifiers != [1, 2, 3]
                        && sampling(1) == sampling(0)
                        && sampling(2) == sampling(0)
                    {
                        frame.color_space = ColorSpace::Rgb;
                    }
                }
            }
            ColorSpace::Ycck => {
                if frame.saw_adobe && frame.adobe_transform != 2 {
                    frame.color_space = ColorSpace::Unknown;
                    frame.out_color_space = ColorSpace::Unknown;
                }
            }
            ColorSpace::Cmyk => {
                if let (Some(first), Some(second), Some(third)) =
                    (sampling(0), sampling(1), sampling(2))
                    && ((second.0 > first.0 && third.0 > first.0)
                        || (second.1 > first.1 && third.1 > first.1))
                {
                    frame.color_space = ColorSpace::Ycck;
                }
            }
            _ => {}
        }
    }

    /// The ICC profile of the saved `APP2` chunks (ICC.1 Annex B.4), or
    /// `IIOException("Invalid icc profile: ...")`.
    fn assemble_profile(&self) -> PdfResult<Option<Vec<u8>>> {
        let invalid = |reason: &str| Err(library_error(format!("Invalid icc profile: {reason}")));
        let chunks: Vec<&[u8]> = self
            .frame
            .saved_markers
            .iter()
            .filter(|marker| {
                marker.marker == 0xe2
                    && marker.data.len() >= ICC_HEADER
                    && marker.data.starts_with(ICC_TAG)
            })
            .map(|marker| marker.data.as_slice())
            .collect();
        let mut count: Option<u8> = None;
        let mut by_number: [Option<&[u8]>; 256] = [None; 256];
        for chunk in &chunks {
            let (number, total) = (chunk[12], chunk[13]);
            match count {
                Some(expected) if expected != total => {
                    return invalid("inconsistent num_markers fields");
                }
                _ => count = Some(total),
            }
            if number > total {
                return invalid("bad sequence number");
            }
            if by_number[usize::from(number)].is_some() {
                return invalid("duplicate sequence numbers");
            }
            by_number[usize::from(number)] = Some(chunk);
        }
        let Some(total) = count.filter(|&total| total > 0) else {
            return Ok(None);
        };
        if chunks.len() != usize::from(total) {
            return invalid("invalid number of icc markers");
        }
        let first = usize::from(by_number[0].is_none());
        let mut profile = Vec::new();
        for slot in by_number.iter().skip(first).take(usize::from(total)) {
            let Some(chunk) = *slot else {
                return invalid("missing sequence number");
            };
            if !(ICC_HEADER..=65533).contains(&chunk.len()) {
                return invalid("invalid data length");
            }
            profile.extend_from_slice(&chunk[ICC_HEADER..]);
        }
        if profile.is_empty() {
            return invalid("found only empty markers");
        }
        Ok(Some(profile))
    }
}
