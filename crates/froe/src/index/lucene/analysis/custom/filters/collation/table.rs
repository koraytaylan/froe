//! The collation table a rule list builds, and the collation elements
//! `CollationElementIterator` reads from a text with it.
//!
//! Spec: `docs/clean-room/spec-java-collator.md` §6.1 and
//! `docs/clean-room/questions/wp9.md`. Fitted black-box to the probes in
//! `tests/fixtures/clean-room/wp9-collator/`; written clean-room, no JDK or
//! prior-port source consulted.
//!
//! An element is `primary << 16 | secondary << 8 | tertiary`, counted along
//! the merged list (a field that passes 255 carries into the next). What a
//! text maps to, per code point:
//!
//! * a character that starts a contraction: the longest contraction that
//!   matches (after one starting with a supplementary character, the code
//!   point that follows is skipped), else its own entry, else its composed
//!   value, else the end marker -1. The last character of a contraction
//!   behaves the same;
//! * a character with an entry: its order, then its extension;
//! * a canonically composed character (U+11938 excepted) without an entry:
//!   the entry of its decomposition (shared, expansion number included),
//!   or the raw table values of its decomposition's units when each has
//!   an entry;
//! * anything else: `0x7fff0000`, then each non-zero unit shifted up.
//!
//! An extension's characters give their raw table values: an order, an
//! expansion's index `0x7e000000 | n`, or the unit itself; a character
//! that already has an entry when the extension's entry is built keeps
//! the value it had then. Supplementary
//! code points share table slots modulo `0x40000`.
//!
//! Unpaired surrogates in the rules: a high surrogate in an entry of two or
//! more units is read with the unit after it (so an entry can read as one
//! code point, and one at the end fails with
//! `StringIndexOutOfBoundsException`), and an extension ends at one.

use std::collections::{HashMap, HashSet};

use super::super::super::error::JavaException;
use super::decomposition::{Decomposition, composed_characters, normalize};
use super::prenormalize::code_point_at;
use super::rules::{Entry, Relation, Rules};

/// The end marker, `CollationElementIterator.NULLORDER`.
pub(super) const NULL_ORDER: u32 = 0xffff_ffff;
/// The first element of an unmapped character.
const UNMAPPED: u32 = 0x7fff_0000;
/// An expansion's raw table value.
const EXPANSION: u32 = 0x7e00_0000;
/// The composed character the pinned JDK leaves out.
const NOT_COMPOSED: u32 = 0x11938;

/// One code point of an extension: the value it had when its entry was
/// built, or, when it had none then, the code point to look up at use.
#[derive(Clone, Copy, Debug)]
enum Value {
    Fixed(u32),
    Later(u32),
}

/// One character's entry.
#[derive(Debug)]
struct Mapping {
    order: u32,
    extension: Vec<Value>,
    expansion: Option<u32>,
}

/// A contraction's entry.
#[derive(Debug)]
struct Contraction {
    chars: Vec<u16>,
    order: u32,
    extension: Vec<Value>,
}

/// A composed character's value: its decomposition's entry, or the
/// values of its units.
#[derive(Debug)]
struct Composed {
    order: u32,
    extension: Vec<Value>,
    expansion: Option<u32>,
}

/// Every entry by its characters: its order, extension and expansion.
type ByChars = HashMap<Vec<u16>, (u32, Vec<Value>, Option<u32>)>;

/// A built `RuleBasedCollator` table.
#[derive(Debug)]
pub(crate) struct Table {
    single: HashMap<u32, Mapping>,
    contractions: HashMap<u32, Vec<Contraction>>,
    contracting: HashSet<u32>,
    composed: HashMap<u32, Composed>,
    /// Secondary differences compare backwards (`@`).
    pub(super) french: bool,
    /// Thai and Lao prevowels swap with the consonant after them (`!`).
    thai: bool,
    /// The secondary entries before the first primary one.
    pub(super) max_secondary: i32,
    /// The tertiary entries before the first primary one.
    pub(super) max_tertiary: i32,
}

/// A code point's table slot.
const fn slot(point: u32) -> u32 {
    if point > 0xffff {
        point & 0x3ffff
    } else {
        point
    }
}

/// The code point that ends `units` (not empty).
fn last_code_point(units: &[u16]) -> u32 {
    let end = units.len();
    let low = units[end - 1];
    if end >= 2 && (0xdc00..0xe000).contains(&low) && (0xd800..0xdc00).contains(&units[end - 2]) {
        return code_point_at(units, end - 2).0;
    }
    u32::from(low)
}

/// The code points the builder reads from a rule entry's characters: a
/// high surrogate takes the next unit whatever it is (`toCodePoint`
/// arithmetic), so a trailing one fails as the pinned JDK does. A single
/// unit is its own value.
fn entry_code_points(chars: &[u16]) -> Result<Vec<u32>, JavaException> {
    if chars.len() < 2 {
        return Ok(chars.iter().map(|&unit| u32::from(unit)).collect());
    }
    let mut out = Vec::with_capacity(chars.len());
    let mut at = 0;
    while at < chars.len() {
        let unit = chars[at];
        if (0xd800..0xdc00).contains(&unit) {
            let Some(&next) = chars.get(at + 1) else {
                let length = chars.len();
                return Err(JavaException::string_index_out_of_bounds(format!(
                    "Index {length} out of bounds for length {length}"
                )));
            };
            out.push(((u32::from(unit) - 0xd800) << 10) + u32::from(next) + 0x10000 - 0xdc00);
            at += 2;
        } else {
            out.push(u32::from(unit));
            at += 1;
        }
    }
    Ok(out)
}

impl Table {
    /// Builds the table of merged `rules`.
    pub(super) fn build(rules: Rules) -> Result<Self, JavaException> {
        let mut table = Self {
            single: HashMap::new(),
            contractions: HashMap::new(),
            contracting: HashSet::new(),
            composed: HashMap::new(),
            french: rules.french,
            thai: rules.thai,
            max_secondary: 0,
            max_tertiary: 0,
        };
        let (mut primary, mut secondary, mut tertiary) = (0u32, 0u32, 0u32);
        let mut expansions = 0u32;
        // Every entry by its characters, for composed characters.
        let mut by_chars: ByChars = HashMap::new();
        for Entry {
            relation,
            chars,
            extension,
            ..
        } in rules.entries
        {
            match relation {
                Relation::Primary => {
                    primary += 1;
                    secondary = 0;
                    tertiary = 0;
                }
                Relation::Secondary => {
                    secondary += 1;
                    tertiary = 0;
                    if primary == 0 {
                        table.max_secondary += 1;
                    }
                }
                Relation::Tertiary => {
                    tertiary += 1;
                    if primary == 0 {
                        table.max_tertiary += 1;
                    }
                }
                Relation::Identical | Relation::Reset => {}
            }
            let order = (primary << 16)
                .wrapping_add(secondary << 8)
                .wrapping_add(tertiary);
            let expansion = (!extension.is_empty()).then(|| {
                expansions += 1;
                expansions - 1
            });
            // An extension sees the table as it stands before its entry.
            let extension = table.snapshot(&extension);
            by_chars.insert(chars.clone(), (order, extension.clone(), expansion));
            let points = entry_code_points(&chars)?;
            match points.as_slice() {
                [] => {}
                [point] => {
                    table.single.insert(
                        slot(*point),
                        Mapping {
                            order,
                            extension,
                            expansion,
                        },
                    );
                }
                [_, _, ..] => {
                    // Lookups read the text's own code points: the first
                    // and the last of the characters, surrogates paired
                    // only when they pair.
                    let first = slot(code_point_at(&chars, 0).0);
                    let last = slot(last_code_point(&chars));
                    table.contracting.insert(first);
                    table.contracting.insert(last);
                    let known_list = table.contractions.entry(first).or_default();
                    match known_list.iter_mut().find(|known| known.chars == chars) {
                        Some(known) => {
                            known.order = order;
                            known.extension = extension;
                        }
                        None => known_list.push(Contraction {
                            chars,
                            order,
                            extension,
                        }),
                    }
                }
            }
        }
        table.add_composed(&by_chars, expansions);
        Ok(table)
    }

    /// Adds the canonically composed characters without an entry of their
    /// own; their expansions are numbered after the rules' `expansions`.
    fn add_composed(&mut self, by_chars: &ByChars, mut expansions: u32) {
        for (point, decomposition) in composed_characters() {
            let point = *point;
            if point == NOT_COMPOSED || self.single.contains_key(&slot(point)) {
                continue;
            }
            let composed = if let Some((order, extension, expansion)) = by_chars.get(decomposition)
            {
                Composed {
                    order: *order,
                    extension: extension.clone(),
                    expansion: *expansion,
                }
            } else if let [first, rest @ ..] = decomposition.as_slice()
                && decomposition
                    .iter()
                    .all(|&unit| self.single.contains_key(&u32::from(unit)))
            {
                Composed {
                    order: self.value(u32::from(*first)),
                    extension: rest
                        .iter()
                        .map(|&unit| Value::Fixed(self.value(u32::from(unit))))
                        .collect(),
                    expansion: (!rest.is_empty()).then(|| {
                        expansions += 1;
                        expansions - 1
                    }),
                }
            } else {
                continue;
            };
            self.composed.insert(slot(point), composed);
        }
    }

    /// The raw table value an extension shows for `point`.
    fn value(&self, point: u32) -> u32 {
        let key = slot(point);
        if let Some(mapping) = self.single.get(&key) {
            return match mapping.expansion {
                Some(index) => EXPANSION | index,
                None => mapping.order,
            };
        }
        if let Some(composed) = self.composed.get(&key) {
            return match composed.expansion {
                Some(index) => EXPANSION | index,
                None => composed.order,
            };
        }
        point & 0xffff
    }

    /// An extension's code points, up to a high surrogate that does not
    /// pair (the pinned JDK drops it and the rest), each with the value it
    /// has now if its character already has an entry.
    fn snapshot(&self, extension: &[u16]) -> Vec<Value> {
        let mut out = Vec::with_capacity(extension.len());
        let mut at = 0;
        while at < extension.len() {
            let (point, width) = code_point_at(extension, at);
            if width == 1 && (0xd800..0xdc00).contains(&point) {
                break;
            }
            out.push(if self.single.contains_key(&slot(point)) {
                Value::Fixed(self.value(point))
            } else {
                Value::Later(point)
            });
            at += width;
        }
        out
    }

    /// The values of an extension.
    fn extension_values<'a>(&'a self, extension: &'a [Value]) -> impl Iterator<Item = u32> + 'a {
        extension.iter().map(|value| match *value {
            Value::Fixed(value) => value,
            Value::Later(point) => self.value(point),
        })
    }

    /// An entry's elements: its order, then its extension's values.
    fn push_entry(&self, out: &mut Vec<u32>, order: u32, extension: &[Value]) {
        out.push(order);
        out.extend(self.extension_values(extension));
    }

    /// Appends the elements of the collation unit at `at`; returns the
    /// index after it, and whether it came from the unmapped path.
    fn lookup(&self, units: &[u16], at: usize, out: &mut Vec<u32>) -> (usize, bool) {
        let (point, width) = code_point_at(units, at);
        let key = slot(point);
        if self.contracting.contains(&key) {
            let matched = self.contractions.get(&key).and_then(|list| {
                list.iter()
                    .filter(|contraction| units[at..].starts_with(&contraction.chars))
                    .max_by_key(|contraction| contraction.chars.len())
            });
            if let Some(contraction) = matched {
                self.push_entry(out, contraction.order, &contraction.extension);
                let mut next = at + contraction.chars.len();
                if point > 0xffff && next < units.len() {
                    next += code_point_at(units, next).1;
                }
                return (next, false);
            }
            if let Some(mapping) = self.single.get(&key) {
                self.push_entry(out, mapping.order, &mapping.extension);
            } else if let Some(composed) = self.composed.get(&key) {
                self.push_entry(out, composed.order, &composed.extension);
            } else {
                out.push(NULL_ORDER);
            }
            return (at + width, false);
        }
        if let Some(mapping) = self.single.get(&key) {
            self.push_entry(out, mapping.order, &mapping.extension);
        } else if let Some(composed) = self.composed.get(&key) {
            self.push_entry(out, composed.order, &composed.extension);
        } else {
            out.push(UNMAPPED);
            out.extend(
                units[at..at + width]
                    .iter()
                    .filter(|&&unit| unit != 0)
                    .map(|&unit| u32::from(unit) << 16),
            );
            return (at + width, true);
        }
        (at + width, false)
    }

    /// Every element of `source` under `decomposition`, -1 included.
    pub(super) fn elements(&self, source: &[u16], decomposition: Decomposition) -> Vec<u32> {
        let units = normalize(source, decomposition);
        let mut out = Vec::with_capacity(units.len() + 4);
        let mut at = 0;
        let mut own = Vec::new();
        while at < units.len() {
            own.clear();
            let (mut next, unmapped) = self.lookup(&units, at, &mut own);
            if self.thai && !unmapped && next < units.len() && swaps(units[at], units[next]) {
                let start = out.len();
                let (after, consonant_unmapped) = self.lookup(&units, next, &mut out);
                if consonant_unmapped {
                    out.truncate(start);
                    out.push(NULL_ORDER);
                }
                next = after;
            }
            out.extend_from_slice(&own);
            at = next;
        }
        out
    }
}

/// A Thai or Lao prevowel followed by a consonant of its own script.
const fn swaps(vowel: u16, consonant: u16) -> bool {
    match vowel {
        0x0e40..=0x0e44 => matches!(consonant, 0x0e01..=0x0e2e),
        0x0ec0..=0x0ec4 => matches!(consonant, 0x0e81..=0x0eae),
        _ => false,
    }
}
