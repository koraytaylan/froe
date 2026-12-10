//! `java.text.RBTableBuilder` and the `RBCollationTables` it fills: the
//! character-to-order mapping, the contraction and expansion tables, and the
//! French-secondary and Thai/Lao-reordering flags.
//!
//! Orders are Java `int`s and the arithmetic wraps as Java's does.
//! `UCompactIntArray` indexes a code point by `index & 0x30000` (four planes)
//! and `index & 0xffff`, so planes 4 to 16 alias planes 0 to 3; the mapping
//! keeps that key.

use std::collections::HashMap;

use super::super::super::error::JavaException;
use super::super::super::jdk_character::{is_high_surrogate, is_low_surrogate, push_code_point};
use super::decomposition::composed_characters;
use super::pattern::{MergeCollation, PRIMARY, SECONDARY, TERTIARY, parse_exception};
use super::quotation::canonical_decompose_with_single_quotation;

/// `RBCollationTables.UNMAPPED`.
pub(crate) const UNMAPPED: i32 = -1;
/// `RBCollationTables.EXPANDCHARINDEX`.
pub(crate) const EXPAND_CHAR_INDEX: i32 = 0x7e00_0000;
/// `RBCollationTables.CONTRACTCHARINDEX`.
pub(crate) const CONTRACT_CHAR_INDEX: i32 = 0x7f00_0000;
/// `RBTableBuilder.CHARINDEX`.
const CHAR_INDEX: i32 = 0x7000_0000;
/// `RBTableBuilder.IGNORABLEMASK`.
const IGNORABLE_MASK: i32 = 0xffff;

/// `EntryPair`: one contraction (or its reverse, `forward == false`).
#[derive(Clone, Debug)]
pub(crate) struct EntryPair {
    /// `entryName`.
    pub(crate) name: Vec<u16>,
    /// The order, or an expansion index.
    pub(crate) value: i32,
    /// `fwd`.
    pub(crate) forward: bool,
}

/// `RBCollationTables` once built.
#[derive(Debug, Default)]
pub(crate) struct Tables {
    /// `frenchSec`: secondary differences compare backwards.
    pub(crate) french_secondary: bool,
    /// `seAsianSwapping`: Thai and Lao pre-vowels swap.
    pub(crate) south_east_asian_swapping: bool,
    /// `mapping`, keyed by `point & 0x3ffff`.
    mapping: HashMap<u32, i32>,
    /// `contractTable`.
    contractions: Vec<Vec<EntryPair>>,
    /// `expandTable`.
    expansions: Vec<Vec<i32>>,
    /// `maxSecOrder`: secondaries before the first primary.
    pub(crate) max_secondary_order: i16,
    /// `maxTerOrder`: tertiaries before the first primary.
    pub(crate) max_tertiary_order: i16,
}

/// `Vector.elementAt(index)`'s exception.
fn vector_index(index: i32, count: usize) -> JavaException {
    JavaException::array_index_out_of_bounds(format!("{index} >= {count}"))
}

/// `Vector.elementAt(index)` for a non-negative `index`.
fn element_at<T>(vector: &[T], index: i32) -> Result<&T, JavaException> {
    usize::try_from(index)
        .ok()
        .and_then(|at| vector.get(at))
        .ok_or_else(|| vector_index(index, vector.len()))
}

/// `Character.toCodePoint(high, low)`, without validation.
fn to_code_point(high: u16, low: u16) -> u32 {
    ((u32::from(high) << 10).wrapping_add(u32::from(low)))
        .wrapping_add(0x1_0000u32.wrapping_sub(0xd800 << 10).wrapping_sub(0xdc00))
}

/// `Character.isSupplementaryCodePoint`.
fn is_supplementary(point: u32) -> bool {
    (0x1_0000..0x11_0000).contains(&point)
}

/// `String.codePointAt(0)`.
fn first_code_point(units: &[u16]) -> u32 {
    super::super::super::jdk_character::code_point_at(units, 0, units.len())
}

/// `new StringBuilder(text).reverse()`: units reversed, valid surrogate pairs
/// kept in order.
fn reverse(text: &[u16]) -> Vec<u16> {
    let mut reversed: Vec<u16> = text.iter().rev().copied().collect();
    let mut index = 0;
    while index + 1 < reversed.len() {
        if is_low_surrogate(reversed[index]) && is_high_surrogate(reversed[index + 1]) {
            reversed.swap(index, index + 1);
            index += 2;
        } else {
            index += 1;
        }
    }
    reversed
}

/// `RBCollationTables.getEntry(list, name, fwd)`.
fn find_entry(list: &[EntryPair], name: &[u16], forward: bool) -> Option<usize> {
    list.iter()
        .position(|pair| pair.forward == forward && pair.name == name)
}

impl Tables {
    /// `UCompactIntArray.elementAt(point)`.
    pub(crate) fn unicode_order(&self, point: u32) -> i32 {
        self.mapping
            .get(&(point & 0x3_ffff))
            .copied()
            .unwrap_or(UNMAPPED)
    }

    /// `UCompactIntArray.setElementAt(point, order)`.
    fn set_order(&mut self, point: u32, order: i32) {
        self.mapping.insert(point & 0x3_ffff, order);
    }

    /// `getContractValuesImpl(index)`: `None` for a negative index.
    fn contract_values_at(&self, index: i32) -> Result<Option<usize>, JavaException> {
        if index < 0 {
            return Ok(None);
        }
        element_at(&self.contractions, index)?;
        Ok(Some(index as usize))
    }

    /// `getContractValues(ch)`.
    pub(crate) fn contract_values(
        &self,
        point: u32,
    ) -> Result<Option<&[EntryPair]>, JavaException> {
        let index = self.unicode_order(point).wrapping_sub(CONTRACT_CHAR_INDEX);
        Ok(self
            .contract_values_at(index)?
            .map(|at| self.contractions[at].as_slice()))
    }

    /// `getExpandValueList(order)`.
    pub(crate) fn expand_value_list(&self, order: i32) -> Result<&[i32], JavaException> {
        element_at(&self.expansions, order.wrapping_sub(EXPAND_CHAR_INDEX)).map(Vec::as_slice)
    }

    /// `getCharOrder(ch)`.
    fn char_order(&self, point: u32) -> Result<i32, JavaException> {
        let order = self.unicode_order(point);
        if order >= CONTRACT_CHAR_INDEX {
            let list = element_at(&self.contractions, order.wrapping_sub(CONTRACT_CHAR_INDEX))?;
            return Ok(list[0].value);
        }
        Ok(order)
    }
}

/// `RBTableBuilder` while it builds.
struct Builder {
    /// The tables being filled.
    tables: Tables,
    /// `isOverIgnore`: a primary has been seen.
    is_over_ignore: bool,
}

/// `new RBCollationTables(rules, decmp)`.
pub(crate) fn build(rules: &[u16]) -> Result<Tables, JavaException> {
    if rules.is_empty() {
        return Err(parse_exception("Build rules empty."));
    }
    let mut builder = Builder {
        tables: Tables::default(),
        is_over_ignore: false,
    };
    let pattern = canonical_decompose_with_single_quotation(rules)?;
    let merged = MergeCollation::new(&pattern)?;
    let mut order = 0;
    for entry in &merged.patterns {
        let mut group = entry.chars.as_slice();
        if group.len() > 1 {
            match group[group.len() - 1] {
                0x40 => {
                    builder.tables.french_secondary = true;
                    group = &group[..group.len() - 1];
                }
                0x21 => {
                    builder.tables.south_east_asian_swapping = true;
                    group = &group[..group.len() - 1];
                }
                _ => {}
            }
        }
        order = builder.increment(entry.strength, order);
        if !entry.extension.is_empty() {
            builder.add_expand_order(group, &entry.extension, order)?;
        } else if group.len() > 1 {
            if is_high_surrogate(group[0]) && group.len() == 2 {
                builder.add_order(to_code_point(group[0], group[1]), order)?;
            } else {
                builder.add_contract_order(group, order, true)?;
            }
        } else {
            builder.add_order(u32::from(group[0]), order)?;
        }
    }
    builder.add_composed_characters()?;
    builder.commit()?;
    Ok(builder.tables)
}

impl Builder {
    /// `increment(aStrength, lastValue)`.
    fn increment(&mut self, strength: i32, last: i32) -> i32 {
        match strength {
            PRIMARY => {
                self.is_over_ignore = true;
                last.wrapping_add(0x1_0000) & (0xffff_0000_u32 as i32)
            }
            SECONDARY => {
                if !self.is_over_ignore {
                    self.tables.max_secondary_order =
                        self.tables.max_secondary_order.wrapping_add(1);
                }
                last.wrapping_add(0x100) & (0xffff_ff00_u32 as i32)
            }
            TERTIARY => {
                if !self.is_over_ignore {
                    self.tables.max_tertiary_order = self.tables.max_tertiary_order.wrapping_add(1);
                }
                last.wrapping_add(1)
            }
            _ => last,
        }
    }

    /// `addOrder(ch, anOrder)`.
    fn add_order(&mut self, point: u32, order: i32) -> Result<(), JavaException> {
        if self.tables.unicode_order(point) >= CONTRACT_CHAR_INDEX {
            let mut key = Vec::with_capacity(2);
            if is_supplementary(point) {
                push_code_point(&mut key, point);
            } else {
                key.push(point as u16);
            }
            return self.add_contract_order(&key, order, true);
        }
        self.tables.set_order(point, order);
        Ok(())
    }

    /// `addContractOrder(groupChars, anOrder, fwd)`.
    fn add_contract_order(
        &mut self,
        group: &[u16],
        order: i32,
        forward: bool,
    ) -> Result<(), JavaException> {
        let point = first_code_point(group);
        let entry = self.tables.unicode_order(point);
        let table = if let Some(table) = self
            .tables
            .contract_values_at(entry.wrapping_sub(CONTRACT_CHAR_INDEX))?
        {
            table
        } else {
            let table = self.tables.contractions.len();
            let first = if point >= 0x1_0000 { 2 } else { 1 };
            self.tables.contractions.push(vec![EntryPair {
                name: group[..first.min(group.len())].to_vec(),
                value: entry,
                forward: true,
            }]);
            self.tables
                .set_order(point, CONTRACT_CHAR_INDEX.wrapping_add(table as i32));
            table
        };
        let list = &mut self.tables.contractions[table];
        if let Some(index) = find_entry(list, group, forward) {
            list[index].value = order;
        } else {
            let pair = EntryPair {
                name: group.to_vec(),
                value: order,
                forward,
            };
            if group.len() > list[list.len() - 1].name.len() {
                list.push(pair);
            } else {
                list.insert(list.len() - 1, pair);
            }
        }
        if forward && group.len() > 1 {
            check_contract_flags(group)?;
            self.add_contract_order(&reverse(group), order, false)?;
        }
        Ok(())
    }

    /// `getContractOrder(groupChars)`.
    fn contract_order(&self, group: &[u16]) -> Result<i32, JavaException> {
        let Some(list) = self.tables.contract_values(first_code_point(group))? else {
            return Ok(UNMAPPED);
        };
        Ok(find_entry(list, group, true).map_or(UNMAPPED, |index| list[index].value))
    }

    /// `addExpandOrder(String contractChars, expandChars, anOrder)`.
    fn add_expand_order(
        &mut self,
        group: &[u16],
        expansion: &[u16],
        order: i32,
    ) -> Result<(), JavaException> {
        let index = self.add_expansion(order, expansion)?;
        if group.len() > 1 {
            if is_high_surrogate(group[0]) && group.len() == 2 {
                if is_low_surrogate(group[1]) {
                    self.add_order(to_code_point(group[0], group[1]), index)?;
                }
                return Ok(());
            }
            return self.add_contract_order(group, index, true);
        }
        self.add_order(u32::from(group[0]), index)
    }

    /// `addExpansion(anOrder, expandChars)`: the new expansion's index.
    fn add_expansion(&mut self, order: i32, expansion: &[u16]) -> Result<i32, JavaException> {
        let mut values = Vec::with_capacity(expansion.len() + 1);
        if order != UNMAPPED {
            values.push(order);
        }
        let mut index = 0;
        while index < expansion.len() {
            let first = expansion[index];
            let point = if is_high_surrogate(first) {
                index += 1;
                match expansion.get(index) {
                    Some(&second) if is_low_surrogate(second) => to_code_point(first, second),
                    _ => break,
                }
            } else {
                u32::from(first)
            };
            let mapped = self.tables.char_order(point)?;
            values.push(if mapped == UNMAPPED {
                CHAR_INDEX.wrapping_add(point as i32)
            } else {
                mapped
            });
            index += 1;
        }
        let table = EXPAND_CHAR_INDEX.wrapping_add(self.tables.expansions.len() as i32);
        self.tables.expansions.push(values);
        Ok(table)
    }

    /// `addComposedChars()`.
    fn add_composed_characters(&mut self) -> Result<(), JavaException> {
        for (point, decomposition) in composed_characters() {
            if self.tables.char_order(*point)? != UNMAPPED {
                continue;
            }
            if decomposition.len() == 1
                || (decomposition.len() == 2 && is_high_surrogate(decomposition[0]))
            {
                let order = self.tables.char_order(first_code_point(decomposition))?;
                if order != UNMAPPED {
                    self.add_order(*point, order)?;
                }
                continue;
            }
            let order = self.contract_order(decomposition)?;
            if order != UNMAPPED {
                self.add_order(*point, order)?;
                continue;
            }
            let mut all_there = true;
            for &unit in decomposition {
                if self.tables.char_order(u32::from(unit))? == UNMAPPED {
                    all_there = false;
                    break;
                }
            }
            if all_there {
                let index = self.add_expansion(UNMAPPED, decomposition)?;
                self.add_order(*point, index)?;
            }
        }
        Ok(())
    }

    /// `commit()`: resolves the characters an expansion named before they
    /// were ordered.
    fn commit(&mut self) -> Result<(), JavaException> {
        for list in 0..self.tables.expansions.len() {
            for at in 0..self.tables.expansions[list].len() {
                let order = self.tables.expansions[list][at];
                if order < EXPAND_CHAR_INDEX && order > CHAR_INDEX {
                    let point = (order - CHAR_INDEX) as u32;
                    let real = self.tables.char_order(point)?;
                    self.tables.expansions[list][at] = if real == UNMAPPED {
                        IGNORABLE_MASK & point as i32
                    } else {
                        real
                    };
                }
            }
        }
        Ok(())
    }
}

/// `addContractFlags(chars)`: the flags only serve
/// `CollationElementIterator.setOffset`, which keys never call, but the scan
/// reads past a trailing high surrogate.
fn check_contract_flags(chars: &[u16]) -> Result<(), JavaException> {
    let mut index = 0;
    while index < chars.len() {
        if is_high_surrogate(chars[index]) {
            index += 1;
            if index >= chars.len() {
                return Err(JavaException::string_index_out_of_bounds(format!(
                    "Index {index} out of bounds for length {}",
                    chars.len()
                )));
            }
        }
        index += 1;
    }
    Ok(())
}
