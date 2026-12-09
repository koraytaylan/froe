//! The non-[MS-ONESTORE] branch of `OneNoteParser.parse`: a file whose
//! header names the alternative packaging format is handed to the
//! `fsshttpb` package's `AlternativePackaging` and `MSOneStoreParser`,
//! and when that throws an `Exception`, `OneNoteLegacyDumpStrings` scrapes
//! ASCII and UTF-16LE strings out of the file instead.
//!
//! In the image the `fsshttpb` package cannot get far: `ExGuid` throws
//! `org.apache.poi.openxml4j.exceptions.InvalidOperationException`, and
//! POI is not in the image, so linking `ExGuid` — which
//! `AlternativePackaging` does for the storage index's extended GUID, its
//! first field after the packaging start header — throws
//! `NoClassDefFoundError`. That is an `Error`, which the parser's
//! `catch (Exception e)` does not catch, so the parse fails. Only an
//! `Exception` thrown before that point (a packaging start header
//! `StreamObjectHeaderStart32bit` rejects) leads to the string dump. So the
//! port of the package is exactly the part that runs: the four GUIDs
//! (`UUID.nameUUIDFromBytes`, which never throws), the reserved field, and
//! the 32-bit stream object header with its optional compact length.

use super::store::{Fault, Outcome};
use super::walker::from_halt;
use crate::tika::Options;
use crate::tika::sink::Document;

/// Where `AlternativePackaging` reads its packaging start header.
const PACKAGING_START: usize = 68;
/// `StreamObjectHeaderStart.STREAM_OBJECT_HEADER_START_32_BIT`.
const HEADER_START_32_BIT: u32 = 0x2;
/// `StreamObjectTypeHeaderStart`'s values.
const STREAM_OBJECT_TYPES: &[u32] = &[
    0x01, 0x02, 0x04, 0x05, 0x06, 0x07, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F, 0x10, 0x11, 0x14, 0x15,
    0x16, 0x17, 0x18, 0x19, 0x1A, 0x1C, 0x1D, 0x1E, 0x1F, 0x20, 0x21, 0x22, 0x29, 0x2D, 0x2E, 0x2F,
    0x30, 0x40, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47, 0x49, 0x4B, 0x4D, 0x4E, 0x4F, 0x50, 0x51,
    0x52, 0x53, 0x54, 0x55, 0x57, 0x59, 0x5A, 0x5B, 0x5C, 0x5D, 0x5F, 0x60, 0x62, 0x65, 0x66, 0x68,
    0x6A, 0x6B, 0x6C, 0x78, 0x79, 0x7A, 0x80, 0x81, 0x83, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8A, 0x8C,
    0x8D, 0x8E,
];
/// `StreamObject`'s compound types, whose header must set the compound bit.
const COMPOUND_TYPES: &[u32] = &[
    0x01, 0x10, 0x14, 0x15, 0x1D, 0x1E, 0x29, 0x2D, 0x40, 0x41, 0x42, 0x43, 0x44, 0x46, 0x47, 0x4D,
    0x5D, 0x6B, 0x79, 0x1F, 0x20, 0x83,
];

/// Whether `AlternativePackaging.doDeserializeFromByteArray` gets as far as
/// the storage index's `ExGuid` — and so fails to link — on a file at least
/// as long as the header Tika read (296 bytes).
///
/// `StreamObjectHeaderStart32bit` reads, least significant bit first, a
/// 2-bit header type that must be 2, the compound bit, a 14-bit type that
/// must be defined (compound types need the compound bit), and a 15-bit
/// length; a length of 32767 is followed by a `Compact64bitInt`, which
/// cannot run out of bytes this early in the file.
pub(super) fn reaches_ex_guid(content: &[u8]) -> bool {
    let header = u32::from_le_bytes([
        content[PACKAGING_START],
        content[PACKAGING_START + 1],
        content[PACKAGING_START + 2],
        content[PACKAGING_START + 3],
    ]);
    let compound = (header >> 2) & 0x1;
    let object_type = (header >> 3) & 0x3fff;
    header & 0x3 == HEADER_START_32_BIT
        && STREAM_OBJECT_TYPES.contains(&object_type)
        && (compound == 1 || !COMPOUND_TYPES.contains(&object_type))
}

/// `OneNoteLegacyDumpStrings.BUFFER_SIZE`.
const BUFFER_SIZE: usize = 1_000_000;
/// `OneNoteLegacyDumpStrings.MIN_STRING_LENGTH`.
const MINIMUM_STRING_LENGTH: usize = 8;

/// `OneNoteLegacyDumpStrings.dump`: the ASCII strings, then the UTF-16LE
/// ones, each written with a newline when it looks like words.
///
/// Both scans read the file in buffers of a million bytes and never look
/// at a buffer's last byte; the string being collected is not reset
/// between buffers, so one that crosses a buffer boundary is written once
/// at the boundary and again, whole, where it ends.
pub(super) fn dump_strings(
    content: &[u8],
    document: &mut Document<'_>,
    options: Options<'_>,
) -> Outcome {
    let mut dumper = Dumper { document, options };
    dumper.scan(content, ascii_scan)?;
    dumper.scan(content, utf16_scan)
}

/// A scan over one buffer: appends to the run, and calls back with each
/// run that ends.
type Scan = fn(&[u8], &mut Vec<u8>, &mut dyn FnMut(&[u8]) -> Outcome) -> Outcome;

/// The dump's output side.
struct Dumper<'d, 'm, 'o> {
    document: &'d mut Document<'m>,
    options: Options<'o>,
}

impl Dumper<'_, '_, '_> {
    /// One scan over the file, buffer by buffer.
    fn scan(&mut self, content: &[u8], scan: Scan) -> Outcome {
        let mut run = Vec::new();
        for buffer in content.chunks(BUFFER_SIZE) {
            scan(buffer, &mut run, &mut |ended| self.write_if_useful(ended))?;
            if run.len() >= MINIMUM_STRING_LENGTH {
                self.write_if_useful(&run)?;
            }
        }
        Ok(())
    }

    /// `writeIfUseful`: a string of more than one word whose share of
    /// letters (and, by Tika's slip, of positions that are whitespace code
    /// points) is above 0.6.
    fn write_if_useful(&mut self, bytes: &[u8]) -> Outcome {
        let Some(text) = self.options.charsets.decode("ISO-8859-1", bytes) else {
            return Err(Fault::refused(
                "OneNoteParser: froe does not have the ISO-8859-1 decoder",
            ));
        };
        let has_second_word = text
            .iter()
            .position(|&unit| unit == u16::from(b' '))
            .is_some_and(|space| text[space..].iter().any(|&unit| unit != u16::from(b' ')));
        if !has_second_word {
            return Ok(());
        }
        let alphabetic = text
            .iter()
            .enumerate()
            .filter(|&(index, &unit)| is_alphabetic(unit) || is_whitespace_code_point(index))
            .count();
        if java_float(alphabetic) / java_float(text.len()) > 0.6_f32 {
            self.document.characters(&text).map_err(from_halt)?;
            self.document
                .characters(&[u16::from(b'\n')])
                .map_err(from_halt)?;
        }
        Ok(())
    }
}

/// Java's `(float)` of an `int`, rounding to nearest.
#[expect(
    clippy::cast_precision_loss,
    reason = "Java rounds the int to float the same way"
)]
fn java_float(value: usize) -> f32 {
    value as f32
}

/// `dumpAscii`'s loop over one buffer: printable ASCII bytes.
fn ascii_scan(
    buffer: &[u8],
    run: &mut Vec<u8>,
    ended: &mut dyn FnMut(&[u8]) -> Outcome,
) -> Outcome {
    for &byte in &buffer[..buffer.len().saturating_sub(1)] {
        if (0x20..0x7f).contains(&byte) {
            run.push(byte);
        } else {
            if run.len() >= MINIMUM_STRING_LENGTH {
                ended(run)?;
            }
            run.clear();
        }
    }
    Ok(())
}

/// `dumpUtf16LE`'s loop over one buffer: a byte of at least 0x20 followed
/// by a zero byte is one character; anything else ends the run and moves
/// on by one byte.
fn utf16_scan(
    buffer: &[u8],
    run: &mut Vec<u8>,
    ended: &mut dyn FnMut(&[u8]) -> Outcome,
) -> Outcome {
    let mut index = 0;
    while index + 1 < buffer.len() {
        let (low, high) = (buffer[index], buffer[index + 1]);
        if high == 0 && low >= 0x20 {
            index += 1;
            run.push(low);
        } else {
            if run.len() >= MINIMUM_STRING_LENGTH {
                ended(run)?;
            }
            run.clear();
        }
        index += 1;
    }
    Ok(())
}

/// `Character.isAlphabetic` on ISO-8859-1 characters.
fn is_alphabetic(unit: u16) -> bool {
    matches!(unit, 0x41..=0x5a | 0x61..=0x7a | 0xaa | 0xb5 | 0xba | 0xc0..=0xd6 | 0xd8..=0xf6 | 0xf8..=0xff)
}

/// `Character.isWhitespace(int)` — called on the index, not the character.
fn is_whitespace_code_point(index: usize) -> bool {
    matches!(
        index,
        0x09..=0x0d
            | 0x1c..=0x20
            | 0x1680
            | 0x2000..=0x2006
            | 0x2008..=0x200a
            | 0x2028
            | 0x2029
            | 0x205f
            | 0x3000
    )
}

#[cfg(test)]
mod tests {
    use super::{is_whitespace_code_point, reaches_ex_guid};

    fn packaging(header: u32) -> Vec<u8> {
        let mut content = vec![0; 296];
        content[68..72].copy_from_slice(&header.to_le_bytes());
        content
    }

    #[test]
    fn a_defined_header_reaches_the_storage_index() {
        // Type 0x7A, not compound.
        assert!(reaches_ex_guid(&packaging(0x2 | (0x7A << 3))));
        // Type 0x15 is compound and needs the compound bit.
        assert!(!reaches_ex_guid(&packaging(0x2 | (0x15 << 3))));
        assert!(reaches_ex_guid(&packaging(0x2 | (1 << 2) | (0x15 << 3))));
    }

    #[test]
    fn a_rejected_header_falls_back_to_the_dump() {
        assert!(!reaches_ex_guid(&packaging(0)));
        assert!(!reaches_ex_guid(&packaging(0x3 | (0x7A << 3))));
        assert!(!reaches_ex_guid(&packaging(0x2 | (0x03 << 3))));
    }

    #[test]
    fn whitespace_is_asked_of_the_index() {
        assert!(is_whitespace_code_point(0x20));
        assert!(!is_whitespace_code_point(0x21));
        assert!(!is_whitespace_code_point(0x2007));
        assert!(is_whitespace_code_point(0x3000));
    }
}
