//! Entry names: `ZipInputStream`'s strict UTF-8 decoding, and the offset
//! and length its `IllegalArgumentException` reports for a malformed name.
//!
//! The name decodes through the image's UTF-8 charset
//! ([`crate::java_charset`]). The exception's position is not a plain
//! decoder's: it was fitted to the `wp6-zip` `names` probe (every one- and
//! two-byte name, three- and four-byte names over representative bytes,
//! mixed prefixes and suffixes, and 20,000 seeded random names; the
//! general-purpose flag's UTF-8 bit makes no difference). With `i` the
//! index of the lead byte of the first sequence that does not decode and
//! `n` the bytes from it to the end of the name:
//!
//! * a byte that leads no sequence (`80`–`C1`, `F8`–`FF`): `off i, length 1`;
//! * a two-byte lead (`C2`–`DF`): `off i + 1, length 1`;
//! * a three-byte lead (`E0`–`EF`): with all three bytes there, `off i,
//!   length 3`; with two, `off i + 1, length 1` when the second byte is a
//!   continuation byte (and, after `E0`, at least `A0`), else `off i,
//!   length 2`; alone, `off i + 1, length 1`;
//! * a four-byte lead (`F0`–`F7`): `off i, length 4` with all four bytes
//!   there, else `off i, length 1`.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use super::{ILLEGAL_ARGUMENT, ZipError};
use crate::java_charset::Charset;

/// The name `bytes` spell, or the exception `getNextEntry` throws.
pub(super) fn decode(bytes: &[u8]) -> Result<String, ZipError> {
    let utf8 = Charset::for_name("UTF-8").expect("the image has UTF-8");
    if let Ok(units) = utf8.new_reporting_decoder().decode_all(bytes) {
        return Ok(String::from_utf16(&units).expect("strict UTF-8 decodes to valid UTF-16"));
    }
    let (offset, length) = malformed(bytes);
    Err(ZipError::new(
        ILLEGAL_ARGUMENT,
        format!("malformed input off : {offset}, length : {length}"),
    ))
}

const fn continues(byte: u8) -> bool {
    byte & 0xC0 == 0x80
}

/// Whether `second` may follow the lead `lead` in well-formed UTF-8.
fn second_fits(lead: u8, second: u8) -> bool {
    match lead {
        0xE0 => (0xA0..=0xBF).contains(&second),
        0xED => (0x80..=0x9F).contains(&second),
        0xF0 => (0x90..=0xBF).contains(&second),
        0xF4 => (0x80..=0x8F).contains(&second),
        _ => continues(second),
    }
}

/// The exception's `off` and `length` for a name that does not decode.
fn malformed(bytes: &[u8]) -> (usize, usize) {
    let mut index = 0;
    while index < bytes.len() {
        let lead = bytes[index];
        let left = bytes.len() - index;
        let at = |offset: usize| bytes[index + offset];
        match lead {
            0x00..=0x7F => index += 1,
            0xC2..=0xDF => {
                if left < 2 || !continues(at(1)) {
                    return (index + 1, 1);
                }
                index += 2;
            }
            0xE0..=0xEF => match left {
                1 => return (index + 1, 1),
                2 => {
                    let second = at(1);
                    let plausible = continues(second) && (lead != 0xE0 || second >= 0xA0);
                    return if plausible {
                        (index + 1, 1)
                    } else {
                        (index, 2)
                    };
                }
                _ => {
                    if !second_fits(lead, at(1)) || !continues(at(2)) {
                        return (index, 3);
                    }
                    index += 3;
                }
            },
            0xF0..=0xF7 => {
                if left < 4 {
                    return (index, 1);
                }
                if lead > 0xF4
                    || !second_fits(lead, at(1))
                    || !continues(at(2))
                    || !continues(at(3))
                {
                    return (index, 4);
                }
                index += 4;
            }
            _ => return (index, 1),
        }
    }
    // Unreachable for a name the decoder refused; report its end.
    (bytes.len(), 0)
}

#[cfg(test)]
mod tests {
    use super::decode;

    /// spec-java-zip §3.1 step 5: the probed table, flag bit 11 set or not.
    #[test]
    fn malformed_names_report_the_images_offsets() {
        let table: [(&[u8], usize, usize); 14] = [
            (&[0xFF, 0xFE], 0, 1),
            (&[0x41, 0xFF], 1, 1),
            (&[0x41, 0x42, 0x80], 2, 1),
            (&[0xC3], 1, 1),
            (&[0x41, 0xC3], 2, 1),
            (&[0xC3, 0x41], 1, 1),
            (&[0xE2, 0x82], 1, 1),
            (&[0xE2, 0x82, 0x41], 0, 3),
            (&[0xF0, 0x9F, 0x98], 0, 1),
            (&[0xC0, 0xAF], 0, 1),
            (&[0xED, 0xA0, 0x80], 0, 3),
            (&[0xF4, 0x90, 0x80, 0x80], 0, 4),
            (&[0xF8, 0x88, 0x80, 0x80, 0x80], 0, 1),
            (&[0xE0, 0x80, 0x80], 0, 3),
        ];
        for (bytes, offset, length) in table {
            let error = decode(bytes).unwrap_err();
            assert_eq!(error.class, "java.lang.IllegalArgumentException");
            assert_eq!(
                error.message.as_deref(),
                Some(format!("malformed input off : {offset}, length : {length}").as_str()),
                "{bytes:02x?}"
            );
        }
    }

    #[test]
    fn well_formed_names_decode() {
        assert_eq!(
            decode("Überprüfung/😀".as_bytes()).unwrap(),
            "Überprüfung/😀"
        );
        assert_eq!(decode(b"").unwrap(), "");
    }
}
