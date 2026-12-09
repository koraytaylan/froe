//! `Character.codePointOf` and `Character.getName`, for `\N{…}` —
//! `docs/analysis/java-regex.md` §7.4.
//!
//! `names.bin` holds every code point whose `getName` is a name of its
//! own (the JDK's `uniName.dat`), ascending and front-coded: a record is a
//! byte `shared` (bit 7 set: a three-byte big-endian code point follows;
//! clear: the code point is the previous one plus one), a byte holding the
//! suffix length, and the suffix. The name is the previous record's first
//! `shared & 0x7F` bytes followed by the suffix. Every other assigned code
//! point is named after its block (`CJK UNIFIED IDEOGRAPHS 4E00`).

use super::{StringCase, block, block_name, category, general_category, to_ascii_case};

/// The front-coded name table, generated with the other tables.
const NAMES: &[u8] = include_bytes!("names.bin");

/// Calls `visit` with each named code point and its name, in ascending
/// order, until `visit` returns `false`.
fn for_each_name(mut visit: impl FnMut(u32, &[u8]) -> bool) {
    let mut position = 0;
    let mut point = u32::MAX;
    let mut name = Vec::new();
    while let Some(&header) = NAMES.get(position) {
        position += 1;
        if header & 0x80 == 0 {
            point = point.wrapping_add(1);
        } else {
            let bytes = &NAMES[position..position + 3];
            point = u32::from(bytes[0]) << 16 | u32::from(bytes[1]) << 8 | u32::from(bytes[2]);
            position += 3;
        }
        let suffix_length = usize::from(NAMES[position]);
        position += 1;
        name.truncate(usize::from(header & 0x7F));
        name.extend_from_slice(&NAMES[position..position + suffix_length]);
        position += suffix_length;
        if !visit(point, &name) {
            return;
        }
    }
}

/// `Character.getName(point)`: the table's name, else the block-derived
/// one for an assigned code point, else `None`.
fn name_of(point: u32) -> Option<String> {
    let mut found = None;
    for_each_name(|named, name| {
        if named == point {
            found = Some(String::from_utf8_lossy(name).into_owned());
        }
        named < point
    });
    if found.is_some() {
        return found;
    }
    if general_category(point) == category::UNASSIGNED {
        return None;
    }
    let hex = format!("{point:X}");
    Some(match block(point) {
        Some(block) => format!("{} {hex}", block_name(block).replace('_', " ")),
        None => hex,
    })
}

/// `Character.codePointOf(name)`: the code point the name denotes, or
/// `None` where Java throws `IllegalArgumentException`.
///
/// Java trims the name (every code point up to U+0020 at either end),
/// upper-cases it with the root locale, looks it up in the name table,
/// and otherwise reads the hexadecimal digits after the last space,
/// accepting them only if `getName` of that code point is the whole
/// upper-cased name.
pub(in crate::regex) fn code_point_of(raw: &[u32]) -> Option<u32> {
    let start = raw
        .iter()
        .position(|&point| point > 0x20)
        .unwrap_or(raw.len());
    let end = raw
        .iter()
        .rposition(|&point| point > 0x20)
        .map_or(start, |last| last + 1);
    let name = to_ascii_case(&raw[start..end], StringCase::Upper)?;
    let mut found = None;
    for_each_name(|point, candidate| {
        if candidate == name.as_bytes() {
            found = Some(point);
        }
        found.is_none()
    });
    if found.is_some() {
        return found;
    }
    let digits = &name[name.rfind(' ')? + 1..];
    if digits.is_empty() || digits.len() > 8 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return None;
    }
    let point = u32::from_str_radix(digits, 16).ok()?;
    (point <= 0x10_FFFF && name_of(point).as_deref() == Some(name.as_str())).then_some(point)
}
