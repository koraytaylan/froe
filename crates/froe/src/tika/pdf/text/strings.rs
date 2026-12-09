//! Java `String` behaviour on UTF-16 units: `COSString.getString`
//! (UTF-16 with a byte-order mark, else `PDFDocEncoding`), `trim`, and the
//! conversion to Rust text at the output boundary.

use crate::tika::pdf::cos::{PdfError, PdfResult};

/// The replacement Java's decoders substitute for malformed input.
const REPLACEMENT: u16 = 0xFFFD;

/// `PDFDocEncoding`'s code points for 0x18–0x1F.
const LOW_CODES: [u16; 8] = [
    0x02D8, 0x02C7, 0x02C6, 0x02D9, 0x02DD, 0x02DB, 0x02DA, 0x02DC,
];

/// `PDFDocEncoding`'s code points for 0x7F–0xA0.
const HIGH_CODES: [u16; 34] = [
    0xFFFD, 0x2022, 0x2020, 0x2021, 0x2026, 0x2014, 0x2013, 0x0192, 0x2044, 0x2039, 0x203A, 0x2212,
    0x2030, 0x201E, 0x201C, 0x201D, 0x2018, 0x2019, 0x201A, 0x2122, 0xFB01, 0xFB02, 0x0141, 0x0152,
    0x0160, 0x0178, 0x017D, 0x0131, 0x0142, 0x0153, 0x0161, 0x017E, 0xFFFD, 0x20AC,
];

/// `COSString.getString()`: UTF-16BE after `FE FF`, UTF-16LE after
/// `FF FE`, else `PDFDocEncoding.toString`.
pub(crate) fn cos_string_text(bytes: &[u8]) -> Vec<u16> {
    if bytes.len() >= 2 {
        if bytes[0] == 0xFE && bytes[1] == 0xFF {
            return decode_utf16(&bytes[2..], true);
        }
        if bytes[0] == 0xFF && bytes[1] == 0xFE {
            return decode_utf16(&bytes[2..], false);
        }
    }
    bytes.iter().map(|&byte| pdf_doc_code(byte)).collect()
}

/// One `PDFDocEncoding` code: unmapped 0xAD reads as U+0000.
fn pdf_doc_code(byte: u8) -> u16 {
    match byte {
        0x18..=0x1F => LOW_CODES[usize::from(byte - 0x18)],
        0x7F..=0xA0 => HIGH_CODES[usize::from(byte - 0x7F)],
        0xAD => 0,
        other => u16::from(other),
    }
}

/// `new String(bytes, UTF_16BE/UTF_16LE)` as the JDK's `UnicodeDecoder`
/// does it: U+FFFE, an unpaired low surrogate, a high surrogate not
/// followed by a low one (both units consumed), and a trailing odd byte or
/// lone high surrogate each become U+FFFD.
fn decode_utf16(bytes: &[u8], big_endian: bool) -> Vec<u16> {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| {
            if big_endian {
                u16::from_be_bytes([pair[0], pair[1]])
            } else {
                u16::from_le_bytes([pair[0], pair[1]])
            }
        })
        .collect();
    let mut result = Vec::with_capacity(units.len() + 1);
    let mut index = 0;
    let mut lone_high_at_end = false;
    while index < units.len() {
        let unit = units[index];
        index += 1;
        if unit == 0xFFFE || (0xDC00..=0xDFFF).contains(&unit) {
            result.push(REPLACEMENT);
        } else if (0xD800..=0xDBFF).contains(&unit) {
            match units.get(index) {
                Some(&low) if (0xDC00..=0xDFFF).contains(&low) => {
                    result.push(unit);
                    result.push(low);
                }
                Some(_) => result.push(REPLACEMENT),
                None => {
                    result.push(REPLACEMENT);
                    lone_high_at_end = true;
                }
            }
            index += 1;
        } else {
            result.push(unit);
        }
    }
    if bytes.len() % 2 == 1 && !lone_high_at_end {
        result.push(REPLACEMENT);
    }
    result
}

/// `String.trim()`: drops leading and trailing units at or below U+0020.
pub(crate) fn trim(text: &[u16]) -> &[u16] {
    let start = text
        .iter()
        .position(|&unit| unit > 0x20)
        .unwrap_or(text.len());
    let end = text
        .iter()
        .rposition(|&unit| unit > 0x20)
        .map_or(start, |end| end + 1);
    &text[start..end]
}

/// `StringBuilder.reverse()`: units reversed, surrogate pairs kept in
/// order.
pub(crate) fn reverse(text: &[u16]) -> Vec<u16> {
    let mut result: Vec<u16> = text.iter().rev().copied().collect();
    let mut index = 0;
    while index + 1 < result.len() {
        if (0xDC00..=0xDFFF).contains(&result[index])
            && (0xD800..=0xDBFF).contains(&result[index + 1])
        {
            result.swap(index, index + 1);
            index += 2;
        } else {
            index += 1;
        }
    }
    result
}

/// The units as Rust text for the output hooks; an unpaired surrogate (a
/// Java string Rust cannot hold) is refused.
pub(crate) fn to_text(units: &[u16]) -> PdfResult<String> {
    String::from_utf16(units)
        .map_err(|_| PdfError::Unsupported("PDF text with an unpaired surrogate".into()))
}
