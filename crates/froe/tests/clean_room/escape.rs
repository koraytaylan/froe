//! The field escaping the probes' `Vectors.escape` writes, and its inverse.
//!
//! A field is ASCII: printable ASCII other than `\` stands for itself;
//! `\\`, `\t`, `\n` and `\r` are the obvious escapes; every other UTF-16
//! code unit is `\uXXXX` (upper-case hex). Escaping works on UTF-16 units,
//! not code points, so lone surrogates survive. A field that is exactly
//! `\N` is Java `null`; no escaped string can produce it, because a real
//! backslash is always doubled.

use std::fmt::Write as _;

/// The field text standing for Java `null`.
pub const NULL_FIELD: &str = "\\N";

/// Escapes Rust text the way the probes escape the same Java string.
pub fn escape(text: &str) -> String {
    escape_utf16(&text.encode_utf16().collect::<Vec<_>>())
}

/// Escapes a UTF-16 sequence, which may hold lone surrogates.
pub fn escape_utf16(units: &[u16]) -> String {
    let mut escaped = String::with_capacity(units.len());
    for &unit in units {
        match unit {
            0x5C => escaped.push_str("\\\\"),
            0x09 => escaped.push_str("\\t"),
            0x0A => escaped.push_str("\\n"),
            0x0D => escaped.push_str("\\r"),
            0x20..=0x7E => escaped.push(char::from(unit as u8)),
            _ => {
                let _ = write!(escaped, "\\u{unit:04X}");
            }
        }
    }
    escaped
}

/// Why a field failed to unescape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldError {
    /// The field is `\N`, Java `null`, where text was asked for.
    Null,
    /// A byte outside printable ASCII, or a malformed escape, at this offset.
    Malformed(usize),
    /// The units are valid UTF-16 only as Java sees it: a lone surrogate.
    LoneSurrogate,
    /// A hex field with an odd length or a non-hex digit.
    BadHex,
}

/// Unescapes a field to the UTF-16 units of the Java string it stands for.
pub fn unescape_utf16(field: &str) -> Result<Vec<u16>, FieldError> {
    if field == NULL_FIELD {
        return Err(FieldError::Null);
    }
    let bytes = field.as_bytes();
    let mut units = Vec::with_capacity(bytes.len());
    let mut offset = 0;
    while offset < bytes.len() {
        let byte = bytes[offset];
        if byte != b'\\' {
            if !(0x20..=0x7E).contains(&byte) {
                return Err(FieldError::Malformed(offset));
            }
            units.push(u16::from(byte));
            offset += 1;
            continue;
        }
        let (unit, width) = escape_sequence(bytes, offset)?;
        units.push(unit);
        offset += width;
    }
    Ok(units)
}

/// The unit an escape starting at `offset` (on its `\`) stands for, and
/// the escape's width in bytes.
fn escape_sequence(bytes: &[u8], offset: usize) -> Result<(u16, usize), FieldError> {
    match bytes.get(offset + 1) {
        Some(b'\\') => Ok((0x5C, 2)),
        Some(b't') => Ok((0x09, 2)),
        Some(b'n') => Ok((0x0A, 2)),
        Some(b'r') => Ok((0x0D, 2)),
        Some(b'u') => {
            let digits = bytes
                .get(offset + 2..offset + 6)
                .ok_or(FieldError::Malformed(offset))?;
            let digits = std::str::from_utf8(digits).map_err(|_| FieldError::Malformed(offset))?;
            if !digits.bytes().all(|digit| digit.is_ascii_hexdigit()) {
                return Err(FieldError::Malformed(offset));
            }
            let unit =
                u16::from_str_radix(digits, 16).map_err(|_| FieldError::Malformed(offset))?;
            Ok((unit, 6))
        }
        _ => Err(FieldError::Malformed(offset)),
    }
}

/// Unescapes a field to Rust text; a lone surrogate is an error, since
/// `String` cannot hold one (use [`unescape_utf16`] for such inputs).
pub fn unescape(field: &str) -> Result<String, FieldError> {
    String::from_utf16(&unescape_utf16(field)?).map_err(|_| FieldError::LoneSurrogate)
}

/// Decodes a lower- or upper-case hex field to bytes.
pub fn decode_hex(field: &str) -> Result<Vec<u8>, FieldError> {
    if !field.len().is_multiple_of(2) || !field.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        return Err(FieldError::BadHex);
    }
    field
        .as_bytes()
        .chunks(2)
        .map(|pair| {
            let digits = std::str::from_utf8(pair).map_err(|_| FieldError::BadHex)?;
            u8::from_str_radix(digits, 16).map_err(|_| FieldError::BadHex)
        })
        .collect()
}

/// Encodes bytes as lower-case hex, as the probes' `Vectors.hex` does.
pub fn encode_hex(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}
