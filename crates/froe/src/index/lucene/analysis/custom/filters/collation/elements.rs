//! `java.text.CollationElementIterator`, forward only: what
//! `RuleBasedCollator.getCollationKey` reads.
//!
//! The text is the normalizer's output as code points (see
//! [`super::decomposition`]); `NormalizerBase.next`/`previous` are moves over
//! it, and the clone `nextContractChar` scans ahead with is a copy of the
//! position.

use super::super::super::error::JavaException;
use super::decomposition::{Decomposition, normalized_code_points};
use super::pattern::{PRIMARY, SECONDARY};
use super::tables::{CONTRACT_CHAR_INDEX, EXPAND_CHAR_INDEX, EntryPair, Tables, UNMAPPED};

/// `CollationElementIterator.NULLORDER`.
pub(crate) const NULL_ORDER: i32 = -1;
/// `CollationElementIterator.UNMAPPEDCHARVALUE`.
const UNMAPPED_CHAR_VALUE: i32 = 0x7fff_0000;
/// `RBCollationTables.PRIMARYDIFFERENCEONLY`.
const PRIMARY_DIFFERENCE_ONLY: i32 = 0xffff_0000_u32 as i32;
/// `RBCollationTables.SECONDARYDIFFERENCEONLY`.
const SECONDARY_DIFFERENCE_ONLY: i32 = 0xffff_ff00_u32 as i32;

/// `NormalizerBase` over the text.
struct Text {
    /// The normalized text.
    points: Vec<u32>,
    /// The index of the next code point.
    position: usize,
}

impl Text {
    /// `next()`: the next code point, `None` for `DONE`.
    fn next(&mut self) -> Option<u32> {
        let point = self.points.get(self.position).copied()?;
        self.position += 1;
        Some(point)
    }

    /// `previous()`.
    fn previous(&mut self) {
        self.position = self.position.saturating_sub(1);
    }
}

/// `Character.charCount(c)` of a `next()` result, `DONE` (-1) counting 1.
fn units_of(point: Option<u32>) -> usize {
    match point {
        Some(point) if point >= 0x1_0000 => 2,
        _ => 1,
    }
}

/// The iterator over one string.
pub(crate) struct ElementIterator<'tables> {
    /// `ordering`.
    tables: &'tables Tables,
    /// The owner's strength, for `strengthOrder`.
    strength: i32,
    /// `text`.
    text: Text,
    /// `buffer`: the expansion being returned.
    buffer: Option<Vec<i32>>,
    /// `expIndex`.
    expansion_index: usize,
    /// `swapOrder`: the unmapped character still to return.
    swap_order: u32,
}

/// `isThaiPreVowel`.
fn is_thai_pre_vowel(point: u32) -> bool {
    (0x0e40..=0x0e44).contains(&point)
}

/// `isThaiBaseConsonant`.
fn is_thai_base_consonant(point: u32) -> bool {
    (0x0e01..=0x0e2e).contains(&point)
}

/// `isLaoPreVowel`.
fn is_lao_pre_vowel(point: u32) -> bool {
    (0x0ec0..=0x0ec4).contains(&point)
}

/// `isLaoBaseConsonant`.
fn is_lao_base_consonant(point: u32) -> bool {
    (0x0e81..=0x0eae).contains(&point)
}

impl<'tables> ElementIterator<'tables> {
    /// `getCollationElementIterator(source)` / `setText(source)`.
    pub(crate) fn new(
        tables: &'tables Tables,
        strength: i32,
        decomposition: Decomposition,
        source: &[u16],
    ) -> Self {
        Self {
            tables,
            strength,
            text: Text {
                points: normalized_code_points(source, decomposition),
                position: 0,
            },
            buffer: None,
            expansion_index: 0,
            swap_order: 0,
        }
    }

    /// `strengthOrder(order)`.
    fn strength_order(&self, order: i32) -> i32 {
        match self.strength {
            PRIMARY => order & PRIMARY_DIFFERENCE_ONLY,
            SECONDARY => order & SECONDARY_DIFFERENCE_ONLY,
            _ => order,
        }
    }

    /// `next()`.
    pub(crate) fn next_order(&mut self) -> Result<i32, JavaException> {
        if let Some(buffer) = &self.buffer {
            if let Some(&order) = buffer.get(self.expansion_index) {
                self.expansion_index += 1;
                return Ok(self.strength_order(order));
            }
            self.buffer = None;
            self.expansion_index = 0;
        } else if self.swap_order != 0 {
            if (0x1_0000..0x11_0000).contains(&self.swap_order) {
                let offset = self.swap_order - 0x1_0000;
                let high = 0xd800 + (offset >> 10);
                self.swap_order = 0xdc00 + (offset & 0x3ff);
                return Ok((high << 16) as i32);
            }
            let order = (self.swap_order << 16) as i32;
            self.swap_order = 0;
            return Ok(order);
        }
        let Some(point) = self.text.next() else {
            return Ok(NULL_ORDER);
        };
        let mut value = self.tables.unicode_order(point);
        if value == UNMAPPED {
            self.swap_order = point;
            return Ok(UNMAPPED_CHAR_VALUE);
        }
        if value >= CONTRACT_CHAR_INDEX {
            value = self.next_contract_char(point)?;
        }
        if value >= EXPAND_CHAR_INDEX {
            let list = self.tables.expand_value_list(value)?.to_vec();
            value = *list.first().ok_or_else(|| {
                JavaException::array_index_out_of_bounds("Index 0 out of bounds for length 0")
            })?;
            self.buffer = Some(list);
            self.expansion_index = 1;
        }
        if self.tables.south_east_asian_swapping {
            if is_thai_pre_vowel(point) {
                value = self.reorder(value, is_thai_base_consonant)?;
            }
            if is_lao_pre_vowel(point) {
                value = self.reorder(value, is_lao_base_consonant)?;
            }
        }
        Ok(self.strength_order(value))
    }

    /// The pre-vowel swap: when a base consonant follows, the consonant's
    /// orders come first.
    fn reorder(&mut self, value: i32, is_consonant: fn(u32) -> bool) -> Result<i32, JavaException> {
        let consonant = self.text.next();
        match consonant {
            Some(consonant) if is_consonant(consonant) => {
                let buffer = self.make_reordered_buffer(consonant, value)?;
                let first = buffer[0];
                self.buffer = Some(buffer);
                self.expansion_index = 1;
                Ok(first)
            }
            Some(_) => {
                self.text.previous();
                Ok(value)
            }
            None => Ok(value),
        }
    }

    /// `makeReorderedBuffer(colFirst, lastValue, lastExpansion, true)`.
    fn make_reordered_buffer(
        &mut self,
        first: u32,
        last_value: i32,
    ) -> Result<Vec<i32>, JavaException> {
        let mut first_value = self.tables.unicode_order(first);
        if first_value >= CONTRACT_CHAR_INDEX {
            first_value = self.next_contract_char(first)?;
        }
        let first_expansion = if first_value >= EXPAND_CHAR_INDEX {
            Some(self.tables.expand_value_list(first_value)?.to_vec())
        } else {
            None
        };
        let last_expansion = self.buffer.take();
        let mut result = first_expansion.unwrap_or_else(|| vec![first_value]);
        match last_expansion {
            Some(expansion) => result.extend_from_slice(&expansion),
            None => result.push(last_value),
        }
        Ok(result)
    }

    /// `nextContractChar(ch)`: the longest forward contraction starting at
    /// `point`, which `next()` has just read.
    fn next_contract_char(&mut self, point: u32) -> Result<i32, JavaException> {
        let list: Vec<EntryPair> = self
            .tables
            .contract_values(point)?
            .map(<[EntryPair]>::to_vec)
            .unwrap_or_default();
        let mut order = list[0].value;
        let mut max_length = list[list.len() - 1].name.len() as isize;
        let mut scan = self.text.position.saturating_sub(1);
        let mut key: Vec<u16> = Vec::new();
        while max_length > 0 {
            let Some(&next) = self.text.points.get(scan) else {
                break;
            };
            scan += 1;
            super::super::super::jdk_character::push_code_point(&mut key, next);
            max_length -= if next >= 0x1_0000 { 2 } else { 1 };
        }
        let mut longest = 1;
        for pair in list.iter().skip(1).rev() {
            if pair.forward && key.starts_with(&pair.name) && pair.name.len() > longest {
                longest = pair.name.len();
                order = pair.value;
            }
        }
        while longest > 1 {
            let next = self.text.next();
            longest = longest.saturating_sub(units_of(next));
        }
        Ok(order)
    }
}
