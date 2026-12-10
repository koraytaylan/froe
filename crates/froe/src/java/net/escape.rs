//! Escaped octets: the decoding `java.net.URI`'s decoded getters apply,
//! the encoding of `toASCIIString`, and the strict decoding of a URL path
//! that opening a `file:`, `jar:` or `jrt:` URL applies.
//!
//! Spec: `docs/clean-room/spec-java-net-uri-url.md` §2.5 and §5;
//! references: the `java.net.URI` Javadoc ("Escaped octets, quotation,
//! encoding, and decoding"), RFC 3629. Probe corpus:
//! `tests/fixtures/clean-room/wp12-java-net/` (`uri*`, `open*`). Written
//! clean-room; no JDK or prior-port source consulted. UTF-8 comes from the
//! clean `crate::java_charset` (`WP4a`).

use super::chars::is_hex;
#[cfg(test)]
use crate::java::unicode::normalizer::{Form, normalize_utf16};
use crate::java_charset::Charset;

const PERCENT: u16 = b'%' as u16;
const OPEN: u16 = b'[' as u16;
const CLOSE: u16 = b']' as u16;

/// The value of one hex digit unit.
fn hex_value(unit: u16) -> u8 {
    let digit = char::from_u32(u32::from(unit))
        .and_then(|character| character.to_digit(16))
        .unwrap_or(0);
    u8::try_from(digit).unwrap_or(0)
}

/// The URI decoding of a raw component: every maximal run of escapes
/// becomes its bytes decoded as UTF-8, each malformed sequence replaced by
/// U+FFFD; everything else is kept. With `brackets`, a `%` after a `[`
/// and up to the next `]` is not an escape (the authority and the
/// scheme-specific part keep an IPv6 scope as written).
pub(crate) fn decode(raw: &[u16], brackets: bool) -> Vec<u16> {
    if !raw.contains(&PERCENT) {
        return raw.to_vec();
    }
    let utf8 = Charset::fixed("UTF-8");
    let mut out = Vec::with_capacity(raw.len());
    let mut inside = false;
    let mut index = 0;
    while index < raw.len() {
        let unit = raw[index];
        if brackets {
            if unit == OPEN {
                inside = true;
            } else if unit == CLOSE {
                inside = false;
            }
        }
        let escape = |at: usize| {
            raw.get(at) == Some(&PERCENT)
                && raw.get(at + 1).copied().is_some_and(is_hex)
                && raw.get(at + 2).copied().is_some_and(is_hex)
        };
        if inside || !escape(index) {
            out.push(unit);
            index += 1;
            continue;
        }
        let mut bytes = Vec::new();
        while escape(index) {
            bytes.push(hex_value(raw[index + 1]) << 4 | hex_value(raw[index + 2]));
            index += 3;
        }
        out.extend(utf8.decode_complete(&bytes));
    }
    out
}

#[cfg(test)]
/// Why `toASCIIString` failed: an unpaired surrogate, which the JDK's
/// encoder meets as a `NullPointerException`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct UnpairedSurrogate;

#[cfg(test)]
/// The message of the `NullPointerException` an unpaired surrogate throws.
pub(crate) const UNPAIRED_SURROGATE_MESSAGE: &str =
    "Cannot invoke \"java.nio.ByteBuffer.hasRemaining()\" because \"bb\" is null";

#[cfg(test)]
/// `toASCIIString()` of a URI's text: NFC, then every non-ASCII
/// character as the escapes of its UTF-8 bytes, upper-case hex.
pub(crate) fn to_ascii(text: &[u16]) -> Result<Vec<u16>, UnpairedSurrogate> {
    if text.iter().all(|&unit| unit < 0x80) {
        return Ok(text.to_vec());
    }
    let normalized = normalize_utf16(text, Form::Nfc);
    let mut out = Vec::with_capacity(normalized.len() * 3);
    for decoded in char::decode_utf16(normalized.iter().copied()) {
        let character = decoded.map_err(|_| UnpairedSurrogate)?;
        if character.is_ascii() {
            out.push(u16::from(u8::try_from(character).unwrap_or(b'?')));
            continue;
        }
        let mut buffer = [0; 4];
        for byte in character.encode_utf8(&mut buffer).bytes() {
            out.extend(format!("%{byte:02X}").encode_utf16());
        }
    }
    Ok(out)
}

/// Why the strict URL-path decoding failed, as its
/// `IllegalArgumentException` message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PathDecodeError {
    /// `Malformed escape pair: <the whole input>`.
    MalformedEscape(Vec<u16>),
    /// `Error decoding percent encoded characters`.
    Undecodable,
}

impl PathDecodeError {
    /// The exception message.
    pub(crate) fn message(&self) -> Vec<u16> {
        match self {
            Self::MalformedEscape(input) => {
                let mut out: Vec<u16> = "Malformed escape pair: ".encode_utf16().collect();
                out.extend_from_slice(input);
                out
            }
            Self::Undecodable => "Error decoding percent encoded characters"
                .encode_utf16()
                .collect(),
        }
    }
}

/// The byte of one escape's two units, read as `Integer.parseInt(pair,
/// 16)` reads them (a sign and any Unicode hex digit accepted), or `None`.
fn escape_byte(pair: &[u16]) -> Option<u8> {
    let value = crate::java_number::parse_int(pair, 16).ok()?;
    Some(value.to_le_bytes()[0])
}

/// The strict decoding of a URL path: each run of `%XX` escapes as
/// strict UTF-8, left to right; the first bad escape or undecodable run
/// fails.
pub(crate) fn decode_url_path(text: &[u16]) -> Result<Vec<u16>, PathDecodeError> {
    if !text.contains(&PERCENT) {
        return Ok(text.to_vec());
    }
    let utf8 = Charset::fixed("UTF-8");
    let mut out = Vec::with_capacity(text.len());
    let mut index = 0;
    while index < text.len() {
        if text[index] != PERCENT {
            out.push(text[index]);
            index += 1;
            continue;
        }
        let mut bytes = Vec::new();
        while index < text.len() && text[index] == PERCENT {
            let byte = text
                .get(index + 1..index + 3)
                .and_then(escape_byte)
                .ok_or_else(|| PathDecodeError::MalformedEscape(text.to_vec()))?;
            bytes.push(byte);
            index += 3;
        }
        let decoded = utf8
            .new_reporting_decoder()
            .decode_all(&bytes)
            .map_err(|_| PathDecodeError::Undecodable)?;
        out.extend(decoded);
    }
    Ok(out)
}
