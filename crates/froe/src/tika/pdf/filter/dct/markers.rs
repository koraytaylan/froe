//! libjpeg 6b's marker reader (`jdmarker.c` of the Independent JPEG Group's
//! release 6b, `jpegsrc.v6b.tar.gz`; IJG licence, see `THIRD-PARTY.md`) as
//! the JDK configures it: `APP0` and `APP14` examined
//! (`get_interesting_appn`), `APP1` saved with no data (the JDK's `IS_EXIF`
//! test reads only its presence), `APP2` saved up to 65535 bytes
//! (`jpeg_save_markers` for ICC profiles), `COM`, `DAC` (arithmetic coding
//! is not compiled in) and `DNL` skipped.
//!
//! The JDK's copy of `jdmarker.c` carries only the IJG notice and differs
//! from release 6b in three observable ways, which this port reproduces: an
//! unknown marker is a warning, not an error; a scan naming the same
//! component twice is rejected (`JERR_BAD_COMPONENT_ID`); and the `APP0`
//! rule below.
//!
//! Every reader works on a local cursor and synchronises the source only
//! when it is done; an error leaves the source where the marker's
//! processing began, and `unread_marker` still names the marker. Fields
//! read straight into the frame (`image_width`, `num_components`, ...) keep
//! what they read even when the marker then fails.
//!
//! The JDK's `examine_app0` differs from libjpeg's: an `APP0` that is
//! neither JFIF nor JFXX also sets `saw_JFIF_marker`.

use super::native::{Component, Decompress, HuffmanTable, SavedMarker, library_error};
use crate::tika::Undecidable;
use crate::tika::pdf::cos::{PdfError, PdfResult};

/// Maximum number of progressive scans allowed in a single JPEG datastream.
const MAX_PROGRESSIVE_SCANS: u32 = 256;

/// `jpeg_natural_order`, with the 16 extra entries that absorb corrupt run
/// lengths.
pub(super) const NATURAL_ORDER: [usize; 80] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63, 63, 63, 63, 63, 63, 63, 63, 63, 63, 63,
    63, 63, 63, 63, 63, 63,
];

/// `read_markers`'s results (the source never suspends).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reached {
    /// `JPEG_REACHED_SOS`.
    StartOfScan,
    /// `JPEG_REACHED_EOI`.
    EndOfImage,
}

/// `JERR_BAD_LENGTH`.
fn bad_length() -> crate::tika::pdf::cos::PdfError {
    library_error("Bogus marker length".to_owned())
}

impl Decompress<'_> {
    /// `read_markers`: markers up to the next `SOS` or `EOI`.
    pub(super) fn read_markers(&mut self) -> PdfResult<Reached> {
        loop {
            if self.frame.unread_marker == 0 {
                if self.frame.saw_soi {
                    self.next_marker();
                } else {
                    self.first_marker()?;
                }
            }
            if let Some(reached) = self.process_marker(self.frame.unread_marker)? {
                self.frame.unread_marker = 0;
                return Ok(reached);
            }
            self.frame.unread_marker = 0;
        }
    }

    /// One marker's processing: `Some` for `SOS` and `EOI`.
    fn process_marker(&mut self, marker: i32) -> PdfResult<Option<Reached>> {
        match marker {
            0xd8 => self.get_soi()?,
            0xc0 | 0xc1 => self.get_sof(false, false)?,
            0xc2 => self.get_sof(true, false)?,
            0xc9 => self.get_sof(false, true)?,
            0xca => self.get_sof(true, true)?,
            0xc3 | 0xc5..=0xc8 | 0xcb | 0xcd..=0xcf => {
                return Err(library_error(format!(
                    "Unsupported JPEG process: SOF type 0x{marker:02x}"
                )));
            }
            0xda => {
                self.get_sos()?;
                return Ok(Some(Reached::StartOfScan));
            }
            0xd9 => return Ok(Some(Reached::EndOfImage)),
            0xc4 => self.get_dht()?,
            0xdb => self.get_dqt()?,
            0xdd => self.get_dri()?,
            0xe0 | 0xee => self.get_interesting_appn()?,
            0xe1 | 0xe2 => self.save_marker()?,
            0xcc | 0xdc | 0xe3..=0xed | 0xef | 0xfe => self.skip_variable()?,
            // RSTn and TEM: parameterless; anything else: a warning only.
            _ => {}
        }
        Ok(None)
    }

    /// `first_marker`: `FF D8` or `JERR_NO_SOI`.
    fn first_marker(&mut self) -> PdfResult<()> {
        let mut cursor = self.cursor();
        let first = self.input_byte(&mut cursor);
        let second = self.input_byte(&mut cursor);
        if first != 0xff || second != 0xd8 {
            return Err(library_error(format!(
                "Not a JPEG file: starts with 0x{first:02x} 0x{second:02x}"
            )));
        }
        self.frame.unread_marker = i32::from(second);
        self.sync(cursor);
        Ok(())
    }

    /// `next_marker`: skips to the next `FF xx` (`xx` not 0 or `FF`).
    pub(super) fn next_marker(&mut self) {
        let mut cursor = self.cursor();
        let code = loop {
            let mut byte = self.input_byte(&mut cursor);
            while byte != 0xff {
                self.sync(cursor);
                byte = self.input_byte(&mut cursor);
            }
            loop {
                byte = self.input_byte(&mut cursor);
                if byte != 0xff {
                    break;
                }
            }
            if byte != 0 {
                break byte;
            }
            self.sync(cursor);
        };
        self.frame.unread_marker = i32::from(code);
        self.sync(cursor);
    }

    /// `get_soi`.
    fn get_soi(&mut self) -> PdfResult<()> {
        if self.frame.saw_soi {
            return Err(library_error(
                "Invalid JPEG file structure: two SOI markers".to_owned(),
            ));
        }
        let frame = &mut self.frame;
        frame.restart_interval = 0;
        frame.color_space = super::native::COLOR_UNKNOWN;
        frame.saw_jfif = false;
        frame.saw_adobe = false;
        frame.adobe_transform = 0;
        frame.saw_soi = true;
        Ok(())
    }

    /// `get_sof`.
    fn get_sof(&mut self, progressive: bool, arithmetic: bool) -> PdfResult<()> {
        let mut cursor = self.cursor();
        self.frame.progressive = progressive;
        self.frame.arithmetic = arithmetic;
        let length = i64::from(self.input_two_bytes(&mut cursor));
        self.frame.precision = i32::from(self.input_byte(&mut cursor));
        self.frame.height = self.input_two_bytes(&mut cursor);
        self.frame.width = self.input_two_bytes(&mut cursor);
        self.frame.component_count = i32::from(self.input_byte(&mut cursor));
        if self.frame.saw_sof {
            return Err(library_error(
                "Invalid JPEG file structure: two SOF markers".to_owned(),
            ));
        }
        if self.frame.height == 0 || self.frame.width == 0 || self.frame.component_count <= 0 {
            return Err(library_error(
                "Empty JPEG image (DNL not supported)".to_owned(),
            ));
        }
        if length - 8 != i64::from(self.frame.component_count) * 3 {
            return Err(bad_length());
        }
        let count = self.frame.component_count as usize;
        let mut components = self
            .frame
            .components
            .take()
            .unwrap_or_else(|| vec![Component::default(); count]);
        for component in components.iter_mut().take(count) {
            component.identifier = i32::from(self.input_byte(&mut cursor));
            let sampling = self.input_byte(&mut cursor);
            component.horizontal_sampling = i32::from(sampling >> 4);
            component.vertical_sampling = i32::from(sampling & 15);
            component.quantization_table_number = i32::from(self.input_byte(&mut cursor));
        }
        self.frame.components = Some(components);
        self.frame.saw_sof = true;
        self.sync(cursor);
        Ok(())
    }

    /// `get_sos`.
    fn get_sos(&mut self) -> PdfResult<()> {
        if !self.frame.saw_sof {
            return Err(library_error(
                "Invalid JPEG file structure: SOS before SOF".to_owned(),
            ));
        }
        let mut cursor = self.cursor();
        let length = i64::from(self.input_two_bytes(&mut cursor));
        let count = i64::from(self.input_byte(&mut cursor));
        if length != count * 2 + 6 || !(1..=4).contains(&count) {
            return Err(bad_length());
        }
        let mut selected: Vec<usize> = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let identifier = i32::from(self.input_byte(&mut cursor));
            let tables = self.input_byte(&mut cursor);
            let component_count = self.frame.component_count.max(0) as usize;
            let components = self.frame.components.as_deref_mut().unwrap_or(&mut []);
            let found = components
                .iter()
                .take(component_count)
                .position(|component| component.identifier == identifier);
            let Some(index) = found else {
                return Err(bad_component(identifier));
            };
            components[index].dc_table_number = i32::from(tables >> 4);
            components[index].ac_table_number = i32::from(tables & 15);
            if selected.contains(&index) {
                return Err(bad_component(identifier));
            }
            selected.push(index);
        }
        let start = self.input_byte(&mut cursor);
        let end = self.input_byte(&mut cursor);
        let approximation = self.input_byte(&mut cursor);
        self.scan.components = selected;
        self.scan.spectral_start = i32::from(start);
        self.scan.spectral_end = i32::from(end);
        self.scan.approximation_high = i32::from(approximation >> 4);
        self.scan.approximation_low = i32::from(approximation & 15);
        self.frame.next_restart_number = 0;
        let next_scan = self.input.scan_number.saturating_add(1);
        if u32::try_from(next_scan).is_ok_and(|scan| scan > MAX_PROGRESSIVE_SCANS) {
            return Err(PdfError::Undecidable(
                Undecidable::Hang,
                format!("JPEG exceeded {MAX_PROGRESSIVE_SCANS} progressive scans"),
            ));
        }
        self.input.scan_number = next_scan;
        self.sync(cursor);
        Ok(())
    }

    /// `get_dht`: each table is installed as soon as it is read.
    fn get_dht(&mut self) -> PdfResult<()> {
        let mut cursor = self.cursor();
        let mut length = i64::from(self.input_two_bytes(&mut cursor)) - 2;
        while length > 16 {
            let mut index = i32::from(self.input_byte(&mut cursor));
            let mut table = HuffmanTable {
                bits: [0; 17],
                values: [0; 256],
            };
            let mut count = 0i64;
            for bit in table.bits.iter_mut().skip(1) {
                *bit = self.input_byte(&mut cursor);
                count += i64::from(*bit);
            }
            length -= 17;
            if count > 256 || count > length {
                return Err(library_error("Bogus Huffman table definition".to_owned()));
            }
            for value in table.values.iter_mut().take(count as usize) {
                *value = self.input_byte(&mut cursor);
            }
            length -= count;
            let ac = index & 0x10 != 0;
            if ac {
                index -= 0x10;
            }
            let Some(slot) = usize::try_from(index).ok().filter(|&slot| slot < 4) else {
                return Err(library_error(format!("Bogus DHT index {index}")));
            };
            if ac {
                self.ac_tables[slot] = Some(table);
            } else {
                self.dc_tables[slot] = Some(table);
            }
        }
        if length != 0 {
            return Err(bad_length());
        }
        self.sync(cursor);
        Ok(())
    }

    /// `get_dqt`: values land in the table as they are read.
    fn get_dqt(&mut self) -> PdfResult<()> {
        let mut cursor = self.cursor();
        let mut length = i64::from(self.input_two_bytes(&mut cursor)) - 2;
        while length > 0 {
            let byte = self.input_byte(&mut cursor);
            let precision = byte >> 4;
            let number = usize::from(byte & 0x0f);
            if number >= 4 {
                return Err(library_error(format!("Bogus DQT index {number}")));
            }
            let mut table = self.quantization_tables[number].unwrap_or([0; 64]);
            for &position in &NATURAL_ORDER[..64] {
                table[position] = if precision == 0 {
                    u16::from(self.input_byte(&mut cursor))
                } else {
                    self.input_two_bytes(&mut cursor) as u16
                };
            }
            self.quantization_tables[number] = Some(table);
            length -= if precision == 0 { 65 } else { 129 };
        }
        if length != 0 {
            return Err(bad_length());
        }
        self.sync(cursor);
        Ok(())
    }

    /// `get_dri`.
    fn get_dri(&mut self) -> PdfResult<()> {
        let mut cursor = self.cursor();
        if self.input_two_bytes(&mut cursor) != 4 {
            return Err(bad_length());
        }
        self.frame.restart_interval = self.input_two_bytes(&mut cursor);
        self.sync(cursor);
        Ok(())
    }

    /// `get_interesting_appn` (`APP0`, `APP14`): up to 14 bytes examined.
    fn get_interesting_appn(&mut self) -> PdfResult<()> {
        let mut cursor = self.cursor();
        let mut length = i64::from(self.input_two_bytes(&mut cursor)) - 2;
        let wanted = length.clamp(0, 14) as usize;
        let mut data = [0u8; 14];
        for byte in &mut data[..wanted] {
            *byte = self.input_byte(&mut cursor);
        }
        length -= wanted as i64;
        if self.frame.unread_marker == 0xe0 {
            self.examine_app0(&data[..wanted]);
        } else {
            self.examine_app14(&data[..wanted]);
        }
        self.sync(cursor);
        if length > 0 {
            self.skip_input_data(length)?;
        }
        Ok(())
    }

    /// `save_marker` (`APP1` with limit 0, `APP2` with limit 65535).
    fn save_marker(&mut self) -> PdfResult<()> {
        let mut cursor = self.cursor();
        let mut length = i64::from(self.input_two_bytes(&mut cursor)) - 2;
        if length >= 0 {
            let marker = self.frame.unread_marker as u8;
            let limit = if marker == 0xe2 { 0xffff } else { 0 };
            let kept = length.min(limit) as usize;
            let mut data = Vec::with_capacity(kept);
            for _ in 0..kept {
                data.push(self.input_byte(&mut cursor));
            }
            self.frame.saved_markers.push(SavedMarker { marker, data });
            length -= kept as i64;
        }
        self.sync(cursor);
        if length > 0 {
            self.skip_input_data(length)?;
        }
        Ok(())
    }

    /// `skip_variable`.
    fn skip_variable(&mut self) -> PdfResult<()> {
        let mut cursor = self.cursor();
        let length = i64::from(self.input_two_bytes(&mut cursor)) - 2;
        self.sync(cursor);
        if length > 0 {
            self.skip_input_data(length)?;
        }
        Ok(())
    }

    /// `examine_app0` as the JDK patched it: a JFIF header (14 bytes or
    /// more) and any APP0 that is not a JFXX extension (its `else` branch)
    /// both set `saw_JFIF_marker`.
    fn examine_app0(&mut self, data: &[u8]) {
        let is_jfxx = data.len() >= 6 && data.starts_with(b"JFXX\0");
        if !is_jfxx {
            self.frame.saw_jfif = true;
        }
    }

    /// `examine_app14`.
    fn examine_app14(&mut self, data: &[u8]) {
        if data.len() >= 12 && data.starts_with(b"Adobe") {
            self.frame.saw_adobe = true;
            self.frame.adobe_transform = data[11];
        }
    }

    /// `read_restart_marker` with `jpeg_resync_to_restart`.
    pub(super) fn read_restart_marker(&mut self) {
        if self.frame.unread_marker == 0 {
            self.next_marker();
        }
        let wanted = self.frame.next_restart_number;
        if self.frame.unread_marker == 0xd0 + wanted {
            self.frame.unread_marker = 0;
        } else {
            self.resync_to_restart(wanted);
        }
        self.frame.next_restart_number = (wanted + 1) & 7;
    }

    /// `jpeg_resync_to_restart`.
    fn resync_to_restart(&mut self, wanted: i32) {
        loop {
            let marker = self.frame.unread_marker;
            let action = if marker < 0xc0 {
                2
            } else if !(0xd0..=0xd7).contains(&marker)
                || marker == 0xd0 + ((wanted + 1) & 7)
                || marker == 0xd0 + ((wanted + 2) & 7)
            {
                3
            } else if marker == 0xd0 + ((wanted - 1) & 7) || marker == 0xd0 + ((wanted - 2) & 7) {
                2
            } else {
                1
            };
            match action {
                1 => {
                    self.frame.unread_marker = 0;
                    return;
                }
                2 => self.next_marker(),
                _ => return,
            }
        }
    }
}

/// `JERR_BAD_COMPONENT_ID`.
fn bad_component(identifier: i32) -> crate::tika::pdf::cos::PdfError {
    library_error(format!("Invalid component ID {identifier} in SOS"))
}
