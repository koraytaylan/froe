//! Java `String` behaviour on UTF-16 units: `COSString.getString`
//! (UTF-16 with a byte-order mark, else `PDFDocEncoding`), `trim`, and the
//! conversion to Rust text at the output boundary.

use crate::java_charset::Charset;
use crate::tika::pdf::cos::{PdfError, PdfResult};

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

/// `new String(bytes, UTF_16BE/UTF_16LE)`: the JDK's `UnicodeDecoder`
/// over the whole array with `REPLACE` (`crate::java_charset`).
fn decode_utf16(bytes: &[u8], big_endian: bool) -> Vec<u16> {
    let name = if big_endian { "UTF-16BE" } else { "UTF-16LE" };
    Charset::for_name(name)
        .expect("the image's JDK has UTF-16BE and UTF-16LE")
        .decode_complete(bytes)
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
