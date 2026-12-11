//! The name lookups a pattern makes through `java.lang.Character`:
//! `UnicodeScript.forName`, `UnicodeBlock.forName` and
//! `Character.codePointOf`, plus the full `String` upper-casing they apply
//! to the name first (spec §7.2, §7.5).
//!
//! The key sets and the name table are black-box data from the pinned
//! image (`tests/fixtures/clean-room/wp7-regex/data.manifest`, built by
//! `make-regex-tables.py`): what each `forName` accepted over a candidate
//! sweep, and `Character.getName` for every code point.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::java::unicode::character;

const SCRIPTS: &str = include_str!("data/scripts.txt");
const BLOCKS: &str = include_str!("data/blocks.txt");
const NAMES: &str = include_str!("data/names.txt");
const NAME_RANGES: &str = include_str!("data/name-ranges.txt");
const CASING: &str = include_str!("data/casing.txt");

/// `String.toUpperCase(Locale.ENGLISH)` (the root locale answers the same):
/// the special full mappings, else `Character.toUpperCase(int)`.
pub(crate) fn to_upper_case_full(points: &[u32]) -> Vec<u32> {
    let special = special_upper();
    let mut upper = Vec::with_capacity(points.len());
    for &point in points {
        match special.get(&point) {
            Some(mapped) => upper.extend_from_slice(mapped),
            None => upper.push(character::to_upper_case(point)),
        }
    }
    upper
}

/// `String.toLowerCase(Locale.ENGLISH)` as far as a property key can
/// notice: U+0130 becomes `i` + U+0307, every other code point its
/// `Character.toLowerCase(int)`.
pub(super) fn to_lower_case_full(points: &[u32]) -> Vec<u32> {
    let mut lower = Vec::with_capacity(points.len());
    for &point in points {
        if point == 0x130 {
            lower.extend_from_slice(&[0x69, 0x307]);
        } else {
            lower.push(character::to_lower_case(point));
        }
    }
    lower
}

fn special_upper() -> &'static HashMap<u32, Vec<u32>> {
    static TABLE: OnceLock<HashMap<u32, Vec<u32>>> = OnceLock::new();
    TABLE.get_or_init(|| {
        CASING
            .lines()
            .map(|line| {
                let mut fields = line.split(' ').map(hex);
                let point = fields.next().unwrap_or(0);
                // The table holds UTF-16 units; every mapping is BMP.
                (point, fields.collect())
            })
            .collect()
    })
}

fn hex(text: &str) -> u32 {
    u32::from_str_radix(text, 16).unwrap_or(0)
}

/// The upper-cased name as text, when it can match a key at all (every
/// key is ASCII).
fn upper_key(name: &[u32]) -> Option<String> {
    to_upper_case_full(name)
        .into_iter()
        .map(|point| char::from_u32(point).filter(char::is_ascii))
        .collect()
}

fn key_table(text: &'static str, separator: char) -> HashMap<&'static str, &'static str> {
    text.lines()
        .filter_map(|line| line.split_once(separator))
        .collect()
}

/// `Character.UnicodeScript.forName(name).name()`.
pub(super) fn script_for_name(name: &[u32]) -> Option<&'static str> {
    static TABLE: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    let table = TABLE.get_or_init(|| key_table(SCRIPTS, ' '));
    table.get(upper_key(name)?.as_str()).copied()
}

/// `Character.UnicodeBlock.forName(name).toString()`.
pub(super) fn block_for_name(name: &[u32]) -> Option<&'static str> {
    static TABLE: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    let table = TABLE.get_or_init(|| key_table(BLOCKS, '\t'));
    table.get(upper_key(name)?.as_str()).copied()
}

/// The code points `Character.getName` gives a name of their own, by name.
fn own_names() -> &'static HashMap<String, u32> {
    static TABLE: OnceLock<HashMap<String, u32>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = HashMap::new();
        let mut previous_name = String::new();
        let mut previous_point: i64 = -1;
        for line in NAMES.lines() {
            let mut fields = line.splitn(3, ' ');
            let delta = fields.next().unwrap_or("");
            let shared = fields.next().unwrap_or("0");
            let suffix = fields.next().unwrap_or("");
            let point = previous_point
                + if delta.is_empty() {
                    1
                } else {
                    i64::from(hex(delta))
                };
            let shared = usize::from(shared.as_bytes()[0] - b'0');
            let name = format!("{}{suffix}", &previous_name[..shared]);
            table.insert(name.clone(), point as u32);
            previous_name = name;
            previous_point = point;
        }
        table
    })
}

/// Whether `Character.getName(point)` is the block-derived default
/// (`<BLOCK NAME WITH SPACES> <HEX>`).
fn has_default_name(point: u32) -> bool {
    NAME_RANGES.lines().any(|line| {
        let (start, end) = line.split_once(' ').unwrap_or(("0", "0"));
        (hex(start)..=hex(end)).contains(&point)
    })
}

/// `Character.codePointOf(name)`: the name trimmed and upper-cased, looked
/// up among the names of their own, else read as `<BLOCK> <HEX>` and
/// accepted only when that is exactly `getName` of the code point.
pub(super) fn code_point_of(name: &[u32]) -> Option<u32> {
    let start = name.iter().position(|&point| point > 0x20)?;
    let end = name.iter().rposition(|&point| point > 0x20)? + 1;
    let upper: String = to_upper_case_full(&name[start..end])
        .into_iter()
        .map(|point| char::from_u32(point).unwrap_or('\u{FFFD}'))
        .collect();
    if let Some(&point) = own_names().get(&upper) {
        return Some(point);
    }
    let (block, digits) = upper.rsplit_once(' ')?;
    let point = u32::from_str_radix(digits, 16).ok()?;
    let block_constant = character::block(point)?;
    let derived = format!("{} {point:X}", block_constant.replace('_', " "));
    (has_default_name(point) && derived == upper && !block.is_empty()).then_some(point)
}
