//! `ASCIIHexFilter`, `ASCII85Filter` with `ASCII85InputStream`, and
//! `RunLengthDecodeFilter` (`PDFBox` 2.0.35).

use super::check_size;
use crate::tika::pdf::cos::{PdfError, PdfResult};

/// `REVERSE_HEX[c]`: the digit's value, -1 for anything else.
fn reverse_hex(byte: u8) -> i32 {
    match byte {
        b'0'..=b'9' => i32::from(byte - b'0'),
        b'A'..=b'F' => i32::from(byte - b'A') + 10,
        b'a'..=b'f' => i32::from(byte - b'a') + 10,
        _ => -1,
    }
}

/// `ASCIIHexFilter.isWhitespace`: NUL, HT, LF, FF, CR and space.
fn is_hex_whitespace(byte: u8) -> bool {
    matches!(byte, 0 | 9 | 10 | 12 | 13 | 32)
}

/// `ASCIIHexFilter.decode`: an invalid digit counts as -1 (only logged);
/// whitespace is skipped before a pair's first digit only; `>` or the end
/// after a first digit writes it with a zero second digit.
pub(super) fn ascii_hex(encoded: &[u8]) -> Vec<u8> {
    let mut decoded = Vec::with_capacity(encoded.len() / 2);
    let mut bytes = encoded.iter().copied();
    while let Some(mut first) = bytes.next() {
        while is_hex_whitespace(first) {
            match bytes.next() {
                Some(next) => first = next,
                None => return decoded,
            }
        }
        if first == b'>' {
            break;
        }
        let value = reverse_hex(first) * 16;
        match bytes.next() {
            None | Some(b'>') => {
                decoded.push(value.to_le_bytes()[0]);
                break;
            }
            Some(second) => decoded.push((value + reverse_hex(second)).to_le_bytes()[0]),
        }
    }
    decoded
}

/// `ASCII85InputStream`'s whitespace: LF, CR and space only.
fn is_85_whitespace(byte: u8) -> bool {
    matches!(byte, b'\n' | b'\r' | b' ')
}

/// The next byte that is not ASCII85 whitespace, `None` at the end.
/// `(byte) in.read()` makes a 0xFF byte read as the end, too.
fn next_significant(encoded: &[u8], position: &mut usize) -> Option<u8> {
    loop {
        let byte = *encoded.get(*position)?;
        *position += 1;
        if byte == 0xff {
            return None;
        }
        if !is_85_whitespace(byte) {
            return Some(byte);
        }
    }
}

/// What reading one group found.
enum Group {
    /// Decoded bytes; `true` when this was the last group (`~` inside it).
    Bytes([u8; 4], usize, bool),
    /// The end: `~` at the start or second position (nothing pending).
    Terminated,
    /// The input ended (or a 0xFF byte) inside or before a group: `eof`
    /// is set but `n` and `b` keep the previous group's values.
    Ended,
}

/// One `read()` refill of `ASCII85InputStream`.
fn read_group(encoded: &[u8], position: &mut usize) -> PdfResult<Group> {
    let Some(first) = next_significant(encoded, position) else {
        return Ok(Group::Ended);
    };
    if first == b'~' {
        return Ok(Group::Terminated);
    }
    if first == b'z' {
        return Ok(Group::Bytes([0; 4], 4, false));
    }
    let mut ascii = [b'u'; 5];
    ascii[0] = first;
    let mut k = 1;
    while k < 5 {
        let Some(byte) = next_significant(encoded, position) else {
            return Ok(Group::Ended);
        };
        if byte == b'~' {
            break;
        }
        ascii[k] = byte;
        k += 1;
    }
    let count = k - 1;
    if count == 0 {
        return Ok(Group::Terminated);
    }
    let mut value = 0_i64;
    for &byte in &ascii {
        // z = (byte) (ascii[k] - '!'), with ascii[k] a signed byte
        let digit = i32::from(byte.cast_signed()) - 33;
        let digit = i64::from(digit.to_le_bytes()[0].cast_signed());
        if !(0..=93).contains(&digit) {
            return Err(PdfError::Io("Invalid data in Ascii85 stream".to_owned()));
        }
        value = value * 85 + digit;
    }
    let bytes = (value & 0xffff_ffff).to_be_bytes();
    Ok(Group::Bytes(
        [bytes[4], bytes[5], bytes[6], bytes[7]],
        count,
        k < 5,
    ))
}

/// `ASCII85Filter.decode`: `IOUtils.copy` over an `ASCII85InputStream`.
///
/// When the input ends without `~`, `read()` returns -1 with the previous
/// group still in `b` and `n`, and the next `read(byte[])` hands those
/// bytes out again; the port repeats that.
pub(super) fn ascii_85(encoded: &[u8]) -> PdfResult<Vec<u8>> {
    let mut decoded = Vec::new();
    let mut position = 0;
    let mut pending: ([u8; 4], usize) = ([0; 4], 0);
    loop {
        match read_group(encoded, &mut position)? {
            Group::Bytes(bytes, count, last) => {
                decoded.extend_from_slice(&bytes[..count]);
                check_size(decoded.len())?;
                pending = (bytes, count);
                if last {
                    return Ok(decoded);
                }
            }
            Group::Terminated => return Ok(decoded),
            Group::Ended => {
                decoded.extend_from_slice(&pending.0[..pending.1]);
                return Ok(decoded);
            }
        }
    }
}

/// `RunLengthDecodeFilter.decode`.
pub(super) fn run_length(encoded: &[u8]) -> PdfResult<Vec<u8>> {
    let mut decoded = Vec::new();
    let mut position = 0;
    while let Some(&amount) = encoded.get(position) {
        position += 1;
        if amount == 128 {
            break;
        }
        if amount <= 127 {
            let end = (position + usize::from(amount) + 1).min(encoded.len());
            decoded.extend_from_slice(&encoded[position..end]);
            position = end;
        } else {
            let Some(&byte) = encoded.get(position) else {
                break;
            };
            position += 1;
            decoded.resize(decoded.len() + 257 - usize::from(amount), byte);
        }
        check_size(decoded.len())?;
    }
    Ok(decoded)
}
