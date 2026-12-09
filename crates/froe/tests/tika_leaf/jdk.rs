//! The JDK 21 decoders the tests need beyond `charsets.txt`'s tables
//! (`sun.nio.cs` `UTF_8`, `UnicodeDecoder`), malformed input replaced as
//! `CodingErrorAction.REPLACE` replaces it.

/// U+FFFD, the JDK decoders' replacement.
pub(crate) const REPLACEMENT: u16 = 0xFFFD;

/// `UnicodeDecoder` for "UTF-16" (`order` `None`: byte order from a
/// leading mark, big endian without one), "UTF-16BE" (`Some(true)`) or
/// "UTF-16LE" (`Some(false)`): an unpaired low surrogate replaces
/// its two bytes, a high surrogate followed by no low one its four, and
/// whatever is left at the end (an odd byte, a lone high surrogate) one
/// replacement.
pub(crate) fn utf16(bytes: &[u8], order: Option<bool>) -> Vec<u16> {
    let mut order = order;
    let mut units = Vec::new();
    let mut position = 0;
    while bytes.len() - position > 1 {
        let (b1, b2) = (bytes[position], bytes[position + 1]);
        if order.is_none() {
            match u16::from_be_bytes([b1, b2]) {
                0xFEFF => {
                    order = Some(true);
                    position += 2;
                    continue;
                }
                0xFFFE => {
                    order = Some(false);
                    position += 2;
                    continue;
                }
                _ => order = Some(true),
            }
        }
        let unit = |at: usize| {
            if order == Some(true) {
                u16::from_be_bytes([bytes[at], bytes[at + 1]])
            } else {
                u16::from_le_bytes([bytes[at], bytes[at + 1]])
            }
        };
        let first = unit(position);
        if (0xD800..0xDC00).contains(&first) {
            if bytes.len() - position < 4 {
                break;
            }
            let second = unit(position + 2);
            if (0xDC00..0xE000).contains(&second) {
                units.extend([first, second]);
            } else {
                units.push(REPLACEMENT);
            }
            position += 4;
        } else if (0xDC00..0xE000).contains(&first) {
            units.push(REPLACEMENT);
            position += 2;
        } else {
            units.push(first);
            position += 2;
        }
    }
    if position < bytes.len() {
        units.push(REPLACEMENT);
    }
    units
}

/// `sun.nio.cs.UTF_8`'s decoder: each malformed sequence replaced by the
/// length `malformedN` gives, an incomplete one at the end by one
/// replacement.
pub(crate) fn utf8(bytes: &[u8]) -> Vec<u16> {
    let continuation = |byte: u8| byte & 0xC0 == 0x80;
    let mut units = Vec::new();
    let mut position = 0;
    while position < bytes.len() {
        let rest = &bytes[position..];
        let b1 = rest[0];
        let (consumed, decoded): (usize, Option<u32>) = match b1 {
            0x00..=0x7F => (1, Some(u32::from(b1))),
            0xC2..=0xDF => match rest.get(1) {
                None => (rest.len(), None),
                Some(&b2) if !continuation(b2) => (1, None),
                Some(&b2) => (2, Some((u32::from(b1 & 0x1F) << 6) | u32::from(b2 & 0x3F))),
            },
            0xE0..=0xEF => {
                let bad_second = |b2: u8| (b1 == 0xE0 && b2 & 0xE0 == 0x80) || !continuation(b2);
                if rest.len() < 3 {
                    if rest.len() > 1 && bad_second(rest[1]) {
                        (1, None)
                    } else {
                        (rest.len(), None)
                    }
                } else if bad_second(rest[1]) {
                    (1, None)
                } else if !continuation(rest[2]) {
                    (2, None)
                } else {
                    let code = (u32::from(b1 & 0x0F) << 12)
                        | (u32::from(rest[1] & 0x3F) << 6)
                        | u32::from(rest[2] & 0x3F);
                    if (0xD800..0xE000).contains(&code) {
                        (3, None)
                    } else {
                        (3, Some(code))
                    }
                }
            }
            0xF0..=0xF7 => {
                let bad_second = |b2: u8| {
                    b1 > 0xF4
                        || (b1 == 0xF0 && !(0x90..=0xBF).contains(&b2))
                        || (b1 == 0xF4 && b2 & 0xF0 != 0x80)
                        || !continuation(b2)
                };
                if rest.len() < 4 {
                    if b1 > 0xF4 || (rest.len() > 1 && bad_second(rest[1])) {
                        (1, None)
                    } else if rest.len() > 2 && !continuation(rest[2]) {
                        (2, None)
                    } else {
                        (rest.len(), None)
                    }
                } else if bad_second(rest[1]) {
                    (1, None)
                } else if !continuation(rest[2]) {
                    (2, None)
                } else if !continuation(rest[3]) {
                    (3, None)
                } else {
                    let code = (u32::from(b1 & 0x07) << 18)
                        | (u32::from(rest[1] & 0x3F) << 12)
                        | (u32::from(rest[2] & 0x3F) << 6)
                        | u32::from(rest[3] & 0x3F);
                    (4, Some(code))
                }
            }
            _ => (1, None),
        };
        match decoded.and_then(char::from_u32) {
            Some(character) => {
                let mut buffer = [0; 2];
                units.extend_from_slice(character.encode_utf16(&mut buffer));
            }
            None => units.push(REPLACEMENT),
        }
        position += consumed;
    }
    units
}
