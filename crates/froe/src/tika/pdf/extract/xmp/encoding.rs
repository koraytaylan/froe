//! The characters Xerces reads from a packet: `XMLEntityManager`'s
//! detection from the first bytes (a byte order mark, or `<?` in UTF-16),
//! then the XML declaration's `encoding` for a byte-based packet, decoded
//! with the end-of-line handling of XML 1.0.
//!
//! The packet has already parsed (through `tika/xml`), so the bytes are
//! well-formed in their encoding; [`super::dom`] checks the characters
//! against the parser's events, so a decoding the parser did not make
//! shows as a disagreement there, not as a wrong value.

use crate::tika::JavaCharsets;

/// The packet's characters as UTF-16 units, line ends normalized, or
/// `None` where the encoding is one the port does not decode.
pub(super) fn decode(bytes: &[u8], charsets: &dyn JavaCharsets) -> Option<Vec<u16>> {
    let units = if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        utf16(rest, true)?
    } else if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        utf16(rest, false)?
    } else if bytes.starts_with(&[0x00, 0x3C, 0x00, 0x3F]) {
        utf16(bytes, true)?
    } else if bytes.starts_with(&[0x3C, 0x00, 0x3F, 0x00]) {
        utf16(bytes, false)?
    } else if bytes.starts_with(&[0x00, 0x00]) || bytes.starts_with(&[0x4C, 0x6F, 0xA7, 0x94]) {
        // UCS-4 and EBCDIC.
        return None;
    } else {
        let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        byte_based(body, charsets)?
    };
    Some(normalize(&units))
}

/// UTF-16 units of `bytes` in one byte order.
fn utf16(bytes: &[u8], big_endian: bool) -> Option<Vec<u16>> {
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    Some(
        bytes
            .chunks_exact(2)
            .map(|pair| {
                if big_endian {
                    u16::from_be_bytes([pair[0], pair[1]])
                } else {
                    u16::from_le_bytes([pair[0], pair[1]])
                }
            })
            .collect(),
    )
}

/// The `encoding` of an XML declaration at the start of `bytes`; `None`
/// without one.
fn declared_encoding(bytes: &[u8]) -> Option<String> {
    if !bytes.starts_with(b"<?xml") || !bytes.get(5).is_some_and(u8::is_ascii_whitespace) {
        return None;
    }
    let end = bytes.windows(2).position(|window| window == b"?>")?;
    let declaration = std::str::from_utf8(&bytes[..end]).ok()?;
    let after = &declaration[declaration.find("encoding")? + "encoding".len()..];
    let after = after.trim_start().strip_prefix('=')?.trim_start();
    let quote = after.chars().next()?;
    let value = after[1..].split(quote).next()?;
    Some(value.to_owned())
}

/// A byte-based packet: UTF-8 unless the declaration names another
/// encoding.
fn byte_based(bytes: &[u8], charsets: &dyn JavaCharsets) -> Option<Vec<u16>> {
    let declared = declared_encoding(bytes);
    let upper = declared.as_deref().map(str::to_ascii_uppercase);
    match upper.as_deref() {
        None | Some("UTF-8" | "UTF8") => std::str::from_utf8(bytes)
            .ok()
            .map(|text| text.encode_utf16().collect()),
        Some("US-ASCII" | "ASCII") => bytes
            .iter()
            .map(|&byte| (byte < 0x80).then_some(u16::from(byte)))
            .collect(),
        Some("ISO-8859-1" | "ISO8859_1" | "ISO_8859-1" | "LATIN1" | "L1") => {
            Some(bytes.iter().map(|&byte| u16::from(byte)).collect())
        }
        Some(name) if name.starts_with("UTF-16") || name.starts_with("UTF-32") => None,
        Some(name) => declared
            .as_deref()
            .and_then(|original| charsets.decode(original, bytes))
            .or_else(|| charsets.decode(name, bytes)),
    }
}

/// XML 1.0 end-of-line handling: `\r\n` and a lone `\r` become `\n`.
fn normalize(units: &[u16]) -> Vec<u16> {
    let mut normalized = Vec::with_capacity(units.len());
    let mut index = 0;
    while index < units.len() {
        let unit = units[index];
        if unit == u16::from(b'\r') {
            normalized.push(u16::from(b'\n'));
            if units.get(index + 1) == Some(&u16::from(b'\n')) {
                index += 1;
            }
        } else {
            normalized.push(unit);
        }
        index += 1;
    }
    normalized
}
