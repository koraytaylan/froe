//! `new String(bytes, StandardCharsets.UTF_8)` as JDK 21 decodes it: one
//! U+FFFD per malformed unit as `sun.nio.cs.UTF_8` measures it, which
//! differs from Unicode's maximal subparts for encoded surrogates and
//! truncated sequences at the end.

/// The replacement character.
const REPLACEMENT: char = '\u{FFFD}';

/// Whether `byte` is not a continuation byte.
const fn not_continuation(byte: u8) -> bool {
    byte & 0xC0 != 0x80
}

/// `isMalformed3_2`: the first two bytes of a three-byte sequence cannot
/// start one.
const fn malformed_three_two(first: u8, second: u8) -> bool {
    (first == 0xE0 && second & 0xE0 == 0x80) || not_continuation(second)
}

/// `isMalformed4_2`: the first two bytes of a four-byte sequence cannot
/// start one.
const fn malformed_four_two(first: u8, second: u8) -> bool {
    (first == 0xF0 && (second < 0x90 || second > 0xBF))
        || (first == 0xF4 && second & 0xF0 != 0x80)
        || not_continuation(second)
}

/// What one step of the decoder makes of the bytes at its position.
enum Step {
    /// A character and the bytes it used.
    Character(char, usize),
    /// A replacement for this many bytes.
    Malformed(usize),
    /// An incomplete sequence at the end: one replacement for the rest.
    Truncated,
}

/// `new String(bytes, UTF_8)`.
pub(super) fn java_utf8(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len());
    let mut position = 0;
    while position < bytes.len() {
        match step(&bytes[position..]) {
            Step::Character(character, used) => {
                text.push(character);
                position += used;
            }
            Step::Malformed(used) => {
                text.push(REPLACEMENT);
                position += used;
            }
            Step::Truncated => {
                text.push(REPLACEMENT);
                break;
            }
        }
    }
    text
}

/// One decoding step over the remaining bytes (at least one).
fn step(rest: &[u8]) -> Step {
    let first = rest[0];
    match first {
        0x00..=0x7F => Step::Character(char::from(first), 1),
        0xC2..=0xDF => match rest.get(1) {
            None => Step::Truncated,
            Some(&second) if not_continuation(second) => Step::Malformed(1),
            Some(&second) => {
                let value = (u32::from(first & 0x1F) << 6) | u32::from(second & 0x3F);
                Step::Character(char::from_u32(value).unwrap_or(REPLACEMENT), 2)
            }
        },
        0xE0..=0xEF => three(rest),
        0xF0..=0xF7 => four(rest),
        _ => Step::Malformed(1),
    }
}

/// A sequence led by `E0`–`EF`.
fn three(rest: &[u8]) -> Step {
    let first = rest[0];
    if rest.len() < 3 {
        return if rest.len() > 1 && malformed_three_two(first, rest[1]) {
            Step::Malformed(1)
        } else {
            Step::Truncated
        };
    }
    let (second, third) = (rest[1], rest[2]);
    if malformed_three_two(first, second) {
        return Step::Malformed(1);
    }
    if not_continuation(third) {
        return Step::Malformed(2);
    }
    let value =
        (u32::from(first & 0x0F) << 12) | (u32::from(second & 0x3F) << 6) | u32::from(third & 0x3F);
    match char::from_u32(value) {
        Some(character) => Step::Character(character, 3),
        None => Step::Malformed(3),
    }
}

/// A sequence led by `F0`–`F7`.
fn four(rest: &[u8]) -> Step {
    let first = rest[0];
    if rest.len() < 4 {
        if first > 0xF4 || (rest.len() > 1 && malformed_four_two(first, rest[1])) {
            return Step::Malformed(1);
        }
        if rest.len() > 2 && not_continuation(rest[2]) {
            return Step::Malformed(2);
        }
        return Step::Truncated;
    }
    let (second, third, fourth) = (rest[1], rest[2], rest[3]);
    let value = (u32::from(first & 0x07) << 18)
        | (u32::from(second & 0x3F) << 12)
        | (u32::from(third & 0x3F) << 6)
        | u32::from(fourth & 0x3F);
    let malformed = not_continuation(second)
        || not_continuation(third)
        || not_continuation(fourth)
        || !(0x1_0000..=0x10_FFFF).contains(&value);
    if !malformed {
        return char::from_u32(value).map_or(Step::Malformed(4), |character| {
            Step::Character(character, 4)
        });
    }
    if first > 0xF4 || malformed_four_two(first, second) {
        Step::Malformed(1)
    } else if not_continuation(third) {
        Step::Malformed(2)
    } else {
        Step::Malformed(3)
    }
}

#[cfg(test)]
mod tests {
    use super::java_utf8;

    #[test]
    fn malformed_units_follow_the_jdk() {
        assert_eq!(java_utf8(b"\xED\xA0\x80A"), "\u{FFFD}A");
        assert_eq!(java_utf8(b"\xED\xA0A"), "\u{FFFD}A");
        assert_eq!(java_utf8(b"A\xE1\x80"), "A\u{FFFD}");
        assert_eq!(java_utf8(b"\xF0\x80A"), "\u{FFFD}\u{FFFD}A");
        assert_eq!(java_utf8("é€😀".as_bytes()), "é€😀");
    }
}
