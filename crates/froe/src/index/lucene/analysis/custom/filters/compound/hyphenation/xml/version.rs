//! `XMLVersionDetector.determineDocVersion`: the XML 1.0 entity scanner
//! reads `<?xml version="x.y"` ahead of the document scanner, which then
//! picks the 1.0 or 1.1 scanner, and `fixupCurrentEntity` writes back what
//! it read as `<?xml version="x.y"` padded with spaces — the line ends it
//! consumed gone, line and column starting over.

use super::input::Scanner;
use super::{Fatal, XmlError};

/// What the detector writes back, `fExpectedVersionString`'s start.
const EXPECTED: &str = "<?xml version=";

/// How a detection step ends.
enum Stop {
    /// The text is not a declaration's start: rewrite this much.
    Rewrite(usize),
    /// The units ran out at a malformed byte sequence: the document
    /// scanner meets it at the same place.
    Undecodable,
    /// The end of the document: `PrematureEOF`, with no location.
    End,
}

/// The detector's cursor over the document's units.
struct Cursor<'units> {
    units: &'units [u16],
    at: usize,
    undecodable: bool,
}

impl Cursor<'_> {
    /// The end of the units: the reader's error or the document's end.
    fn end(&self) -> Stop {
        if self.undecodable {
            Stop::Undecodable
        } else {
            Stop::End
        }
    }

    /// `skipDeclSpaces`, the end an error.
    fn skip_spaces(&mut self) -> Result<bool, Stop> {
        let start = self.at;
        loop {
            match self.units.get(self.at) {
                None => return Err(self.end()),
                Some(0x20 | 0x09 | 0x0A | 0x0D) => self.at += 1,
                Some(_) => return Ok(self.at > start),
            }
        }
    }

    /// `skipString`, false when too few units remain.
    fn skip_string(&mut self, text: &str) -> Result<bool, Stop> {
        let expected: Vec<u16> = text.encode_utf16().collect();
        let Some(window) = self.units.get(self.at..self.at + expected.len()) else {
            return if self.undecodable {
                Err(Stop::Undecodable)
            } else {
                Ok(false)
            };
        };
        if window != expected.as_slice() {
            return Ok(false);
        }
        self.at += expected.len();
        Ok(true)
    }

    /// `scanChar`: a `\r\n` read as one `\n`.
    fn scan_char(&mut self) -> Result<u16, Stop> {
        let Some(&unit) = self.units.get(self.at) else {
            return Err(self.end());
        };
        self.at += 1;
        if unit == 0x0D {
            if self.units.get(self.at) == Some(&0x0A) {
                self.at += 1;
            }
            return Ok(0x0A);
        }
        Ok(unit)
    }
}

/// The steps up to the version's value: the rewrite length and the
/// characters read for the value.
fn read_declaration(cursor: &mut Cursor<'_>) -> Result<[u16; 5], Stop> {
    if !cursor.skip_string("<?xml")? {
        return Err(Stop::Rewrite(0));
    }
    if !cursor.skip_spaces()? {
        return Err(Stop::Rewrite(5));
    }
    if !cursor.skip_string("version")? {
        return Err(Stop::Rewrite(6));
    }
    cursor.skip_spaces()?;
    match cursor.units.get(cursor.at) {
        None => return Err(cursor.end()),
        Some(0x3D) => {}
        Some(_) => return Err(Stop::Rewrite(13)),
    }
    cursor.scan_char()?;
    cursor.skip_spaces()?;
    let mut value = [0_u16; 5];
    for slot in &mut value {
        *slot = cursor.scan_char()?;
    }
    Ok(value)
}

/// Runs the detector over the document: whether it is XML 1.1, after the
/// rewrite.
pub(super) fn detect(scanner: &mut Scanner<'_>) -> Result<bool, XmlError> {
    let units = scanner.document_units();
    let mut cursor = Cursor {
        units: &units[..scanner.source.view.min(units.len())],
        at: 0,
        undecodable: scanner.source.undecodable,
    };
    let read = read_declaration(&mut cursor);
    scanner.detector_reads(cursor.at)?;
    let (length, value) = match read {
        Ok(value) => (19, value),
        Err(Stop::Rewrite(length)) => (length, [0x20; 5]),
        Err(Stop::Undecodable) => return Ok(false),
        Err(Stop::End) => {
            return Err(XmlError::Fatal(Fatal {
                system_id: None,
                line: -1,
                column: -1,
                message: "Premature end of file.".to_owned(),
                cause: None,
            }));
        }
    };
    if length == 0 {
        return Ok(false);
    }
    let mut replacement: Vec<u16> = EXPECTED.encode_utf16().chain(value).take(length).collect();
    replacement.resize(cursor.at.max(length), 0x20);
    scanner.rewrite_document_start(&replacement);
    Ok(length == 19 && value[1..4] == [0x31, 0x2E, 0x31])
}
