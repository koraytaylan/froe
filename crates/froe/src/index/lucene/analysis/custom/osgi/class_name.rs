//! What `Class.forName(name, initialize, loader)` does with a name before
//! any class loader is asked: the checks that reject it with
//! `ClassNotFoundException`, and how an array name splits into its element.
//!
//! Spec: `docs/clean-room/spec-jdk-classloading.md` §2.1. Public
//! references: JVMS (Java SE 21) §4.2.1 (binary names), §4.3.2 (field
//! descriptors), §4.4.1 (255 dimensions), §4.4.7 (modified UTF-8); the
//! `Class.forName` Javadoc. Probe corpus:
//! `crates/froe/tests/fixtures/clean-room/wp14-jdk-classloading/`. Written
//! clean-room; no JDK (`HotSpot` included) or prior-port source consulted.

/// What a name given to `Class.forName` comes to before any loader is
/// asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Checked {
    /// `ClassNotFoundException` with this message.
    Rejected(Vec<u16>),
    /// A class or interface name, handed to the loader as given.
    Instance,
    /// An array: its dimensions and element.
    Array(usize, Element),
}

/// An array's element type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Element {
    /// A primitive type: the array loads with no loader.
    Primitive,
    /// A class or interface, by its name as given (dots kept), which the
    /// loader loads without initialisation.
    Class(Vec<u16>),
}

/// The shape of a valid slashed name.
enum Shape {
    Instance,
    PrimitiveArray(usize),
    /// The dimensions and the element's length.
    ObjectArray(usize, usize),
}

const SLASH: u16 = b'/' as u16;
const DOT: u16 = b'.' as u16;
const SEMICOLON: u16 = b';' as u16;
const BRACKET: u16 = b'[' as u16;
const OBJECT: u16 = b'L' as u16;
/// The primitive descriptor letters (`V` is no array element).
const PRIMITIVES: &[u8] = b"ZBCSIFJD";
const MAX_DIMENSIONS: usize = 255;
/// A name's limit in modified UTF-8 bytes: a constant-pool `u2` length.
const MAX_BYTES: usize = 65_535;
/// The bytes of the too-long message that survive.
const MESSAGE_BYTES: usize = 1_023;
const TOO_LONG: &str = "Class name exceeds maximum length of 65535: ";

/// Checks `name` as `Class.forName` does before asking a loader.
pub(crate) fn check(name: &[u16]) -> Checked {
    if name.contains(&SLASH) {
        return Checked::Rejected(name.to_vec());
    }
    let slashed: Vec<u16> = name
        .iter()
        .map(|&unit| if unit == DOT { SLASH } else { unit })
        .collect();
    let shape = if slashed.first() == Some(&BRACKET) {
        array_shape(&slashed)
    } else {
        binary_name(&slashed).then_some(Shape::Instance)
    };
    let Some(shape) = shape else {
        return Checked::Rejected(slashed);
    };
    if modified_utf8_length(&slashed) > MAX_BYTES {
        return Checked::Rejected(too_long_message(&slashed));
    }
    match shape {
        Shape::Instance => Checked::Instance,
        Shape::PrimitiveArray(dimensions) => Checked::Array(dimensions, Element::Primitive),
        Shape::ObjectArray(dimensions, length) => {
            // The brackets and `L`, then the element as given.
            let start = dimensions + 1;
            Checked::Array(
                dimensions,
                Element::Class(name[start..start + length].to_vec()),
            )
        }
    }
}

/// Whether `units` is identifiers separated by single `/`, a trailing `/`
/// allowed. A NUL counts as a start again: a `/` may not follow it, and
/// the name may not end at it (probe `names`, `nul/*`).
fn binary_name(units: &[u16]) -> bool {
    // No identifier unit yet since the start, the last `/` or a NUL.
    let mut at_start = true;
    for &unit in units {
        match unit {
            SLASH if at_start => return false,
            SLASH | 0 => at_start = true,
            DOT | SEMICOLON | BRACKET => return false,
            _ => at_start = false,
        }
    }
    !at_start || units.last() == Some(&SLASH)
}

/// A field descriptor spanning the whole of `slashed`.
fn array_shape(slashed: &[u16]) -> Option<Shape> {
    let dimensions = slashed.iter().take_while(|&&unit| unit == BRACKET).count();
    if dimensions > MAX_DIMENSIONS {
        return None;
    }
    match &slashed[dimensions..] {
        [unit] if PRIMITIVES.iter().any(|&letter| u16::from(letter) == *unit) => {
            Some(Shape::PrimitiveArray(dimensions))
        }
        [OBJECT, element @ .., SEMICOLON] => {
            binary_name(element).then_some(Shape::ObjectArray(dimensions, element.len()))
        }
        _ => None,
    }
}

/// How many bytes `unit` takes in modified UTF-8 (JVMS §4.4.7): NUL takes
/// two, a surrogate three on its own.
const fn unit_bytes(unit: u16) -> usize {
    match unit {
        0x0001..=0x007F => 1,
        0x0000 | 0x0080..=0x07FF => 2,
        _ => 3,
    }
}

fn modified_utf8_length(units: &[u16]) -> usize {
    units.iter().map(|&unit| unit_bytes(unit)).sum()
}

#[allow(clippy::cast_possible_truncation)]
fn push_modified_utf8(out: &mut Vec<u8>, unit: u16) {
    match unit_bytes(unit) {
        1 => out.push(unit as u8),
        2 => out.extend([0xC0 | (unit >> 6) as u8, 0x80 | (unit & 0x3F) as u8]),
        _ => out.extend([
            0xE0 | (unit >> 12) as u8,
            0x80 | ((unit >> 6) & 0x3F) as u8,
            0x80 | (unit & 0x3F) as u8,
        ]),
    }
}

/// The message for a name too long: the prefix and the name in modified
/// UTF-8, cut to 1,023 bytes, decoded leniently.
fn too_long_message(slashed: &[u16]) -> Vec<u16> {
    let mut bytes: Vec<u8> = TOO_LONG.bytes().collect();
    for &unit in slashed {
        if bytes.len() >= MESSAGE_BYTES {
            break;
        }
        push_modified_utf8(&mut bytes, unit);
    }
    bytes.truncate(MESSAGE_BYTES);
    lenient_decode(&bytes)
}

/// A well-formed one-, two- or three-byte sequence becomes its unit; any
/// other byte the unit of its own value, decoding going on at the next. A
/// sequence the cut left short becomes its lead byte alone: the bytes of it
/// that remain are dropped (probe `names`, `length/3*/pad-2/*`).
fn lenient_decode(bytes: &[u8]) -> Vec<u16> {
    let continuation = |at: usize| {
        bytes
            .get(at)
            .filter(|&&byte| byte & 0xC0 == 0x80)
            .map(|&byte| u16::from(byte & 0x3F))
    };
    let mut units = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let lead = bytes[at];
        if lead & 0xE0 == 0xC0 {
            if let Some(low) = continuation(at + 1) {
                units.push((u16::from(lead & 0x1F) << 6) | low);
                at += 2;
                continue;
            }
        } else if lead & 0xF0 == 0xE0 {
            if let (Some(middle), Some(low)) = (continuation(at + 1), continuation(at + 2)) {
                units.push((u16::from(lead & 0x0F) << 12) | (middle << 6) | low);
                at += 3;
                continue;
            }
            if at + 3 > bytes.len() {
                units.push(u16::from(lead));
                break;
            }
        }
        units.push(u16::from(lead));
        at += 1;
    }
    units
}

#[cfg(test)]
mod tests;
