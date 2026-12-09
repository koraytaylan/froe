//! What JDK 21 makes of a class name before any class loader sees it:
//! `Class.forName0` (`Class.c`, with `check_classname.c`'s
//! `verifyFixClassname` and `verifyClassname`) and `HotSpot`'s
//! `SystemDictionary::class_name_symbol`.
//!
//! The C code walks the name's modified UTF-8, decoding each sequence to
//! one UTF-16 unit, so walking the UTF-16 units is the same walk — with
//! one C quirk kept: `last_ch == 0` means "at the first character", so a
//! U+0000 looks like the start again.

/// `Symbol::max_length()`.
const MAX_LENGTH: usize = 65_535;
/// `Exceptions::fthrow`'s message buffer, less its terminator.
const MESSAGE_BYTES: usize = 1023;

/// The verdict on a name.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Checked {
    /// An instance class name, for the loader.
    Instance,
    /// An array class: its dimensions and its element.
    Array(usize, Element),
    /// A `ClassNotFoundException` with this message, before any loader.
    Rejected(Vec<u16>),
}

/// An array's element type.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Element {
    /// A primitive, by its descriptor character.
    Primitive,
    /// A class, by its binary name (UTF-16).
    Class(Vec<u16>),
}

/// `isJvmIdentifier`: everything but `.`, `/`, `;` and `[`.
const fn is_jvm_identifier(unit: u16) -> bool {
    !matches!(unit, 0x2e | 0x2f | 0x3b | 0x5b)
}

/// `skip_over_fieldname`: where the field name starting the slice ends, or
/// `None` when it is not one.
fn skip_over_field_name(units: &[u16], slash_okay: bool) -> Option<usize> {
    let mut last = 0u16;
    for (at, &unit) in units.iter().enumerate() {
        if !is_jvm_identifier(unit) {
            if slash_okay && unit == u16::from(b'/') && last != 0 {
                if last == u16::from(b'/') {
                    return None;
                }
            } else {
                return if last == 0 { None } else { Some(at) };
            }
        }
        last = unit;
    }
    if last == 0 { None } else { Some(units.len()) }
}

/// `skip_over_field_signature` with `void_okay` false: the end of the
/// signature and its array dimensions.
fn skip_over_field_signature(units: &[u16]) -> Option<(usize, usize)> {
    let mut dimensions = 0;
    let mut at = 0;
    while at < units.len() {
        match units[at] {
            0x5a | 0x42 | 0x43 | 0x53 | 0x49 | 0x46 | 0x4a | 0x44 => {
                return Some((at + 1, dimensions));
            }
            0x4c => {
                let end = at + 1 + skip_over_field_name(&units[at + 1..], true)?;
                if end > at + 1 && units.get(end) == Some(&u16::from(b';')) {
                    return Some((end + 1, dimensions));
                }
                return None;
            }
            0x5b => {
                dimensions += 1;
                if dimensions > 255 {
                    return None;
                }
                at += 1;
            }
            _ => return None,
        }
    }
    None
}

/// The length of the units in modified UTF-8.
fn modified_utf8_length(units: &[u16]) -> usize {
    units
        .iter()
        .map(|&unit| match unit {
            0x01..=0x7f => 1,
            0x00 | 0x80..=0x7ff => 2,
            _ => 3,
        })
        .sum()
}

/// The units in modified UTF-8.
fn modified_utf8(units: &[u16]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(units.len());
    for &unit in units {
        match unit {
            0x01..=0x7f => bytes.push(unit as u8),
            0x00 | 0x80..=0x7ff => {
                bytes.push(0xc0 | (unit >> 6) as u8);
                bytes.push(0x80 | (unit & 0x3f) as u8);
            }
            _ => {
                bytes.push(0xe0 | (unit >> 12) as u8);
                bytes.push(0x80 | ((unit >> 6) & 0x3f) as u8);
                bytes.push(0x80 | (unit & 0x3f) as u8);
            }
        }
    }
    bytes
}

/// `java_lang_String::create_from_str` over a C string: `HotSpot`'s
/// `UTF8::next`, which turns a byte that starts no well-formed sequence
/// into the character of that byte.
fn hotspot_string(bytes: &[u8]) -> Vec<u16> {
    let mut units = Vec::with_capacity(bytes.len());
    let mut at = 0;
    let continues = |index: usize| bytes.get(index).is_some_and(|byte| byte & 0xc0 == 0x80);
    while at < bytes.len() {
        let lead = bytes[at];
        match lead >> 4 {
            0xc | 0xd if continues(at + 1) => {
                units.push((u16::from(lead & 0x1f) << 6) | u16::from(bytes[at + 1] & 0x3f));
                at += 2;
            }
            0xe if continues(at + 1) && continues(at + 2) => {
                units.push(
                    (u16::from(lead & 0x0f) << 12)
                        | (u16::from(bytes[at + 1] & 0x3f) << 6)
                        | u16::from(bytes[at + 2] & 0x3f),
                );
                at += 3;
            }
            _ => {
                units.push(u16::from(lead));
                at += 1;
            }
        }
    }
    units
}

/// The checks `Class.forName` runs, in order: a name holding `/` is
/// rejected as given; otherwise its dots become slashes and
/// `verifyClassname` must accept it (rejected as slashed); then a name too
/// long for a symbol is rejected with `HotSpot`'s message, cut to its buffer.
pub(crate) fn check(name: &[u16]) -> Checked {
    if name.contains(&u16::from(b'/')) {
        return Checked::Rejected(name.to_vec());
    }
    let slashed: Vec<u16> = name
        .iter()
        .map(|&unit| {
            if unit == u16::from(b'.') {
                u16::from(b'/')
            } else {
                unit
            }
        })
        .collect();
    let array = if slashed.first() == Some(&u16::from(b'[')) {
        match skip_over_field_signature(&slashed) {
            Some((end, dimensions)) if end == slashed.len() => Some(dimensions),
            _ => return Checked::Rejected(slashed),
        }
    } else {
        if skip_over_field_name(&slashed, true) != Some(slashed.len()) {
            return Checked::Rejected(slashed);
        }
        None
    };
    if modified_utf8_length(&slashed) > MAX_LENGTH {
        let mut bytes = format!("Class name exceeds maximum length of {MAX_LENGTH}: ").into_bytes();
        bytes.extend(modified_utf8(&slashed));
        bytes.truncate(MESSAGE_BYTES);
        return Checked::Rejected(hotspot_string(&bytes));
    }
    match array {
        None => Checked::Instance,
        Some(dimensions) => {
            let element = &name[dimensions..];
            if element.first() == Some(&u16::from(b'L')) {
                Checked::Array(
                    dimensions,
                    Element::Class(element[1..element.len() - 1].to_vec()),
                )
            } else {
                Checked::Array(dimensions, Element::Primitive)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn rejected(text: &str) -> String {
        match check(&units(text)) {
            Checked::Rejected(message) => String::from_utf16_lossy(&message),
            other => panic!("{text:?} was not rejected: {other:?}"),
        }
    }

    #[test]
    fn names_the_image_rejected_before_its_loader() {
        assert_eq!(rejected("java.lang.Integer[]"), "java/lang/Integer[]");
        assert_eq!(rejected("."), "/");
        assert_eq!(rejected(""), "");
        assert_eq!(rejected("a..b"), "a//b");
        assert_eq!(rejected("[Ljava.lang.String"), "[Ljava/lang/String");
        assert_eq!(rejected("[Lorg/apache/X;"), "[Lorg/apache/X;");
        assert_eq!(rejected("[V"), "[V");
        assert_eq!(rejected("x\u{0}"), "x\u{0}");
        assert_eq!(rejected(&"[".repeat(256)), "[".repeat(256));
        assert_eq!(check(&units("a.")), Checked::Instance);
        assert_eq!(check(&units("a\u{0}b")), Checked::Instance);
        assert_eq!(
            check(&units(&format!("{}I", "[".repeat(255)))),
            Checked::Array(255, Element::Primitive)
        );
    }

    #[test]
    fn a_name_too_long_for_a_symbol_has_hotspots_cut_message() {
        let message = rejected(&"\u{4e2d}".repeat(21_846));
        let prefix = "Class name exceeds maximum length of 65535: ";
        assert!(message.starts_with(prefix));
        assert!(message.ends_with("\u{4e2d}\u{e4}"));
        assert_eq!(message.chars().count(), prefix.len() + 326 + 1);
        assert_eq!(check(&units(&"a".repeat(65_535))), Checked::Instance);
    }
}
