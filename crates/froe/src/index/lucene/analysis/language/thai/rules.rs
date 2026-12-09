//! The rule tables of `sun.text.RuleBasedBreakIterator`, read from
//! `WordBreakIteratorData_th` as `setupTables` reads them.
//!
//! The file is `BIdata\0`, a version byte of 1, the length of the rest,
//! seven table lengths, a checksum, then the forward and backward state
//! tables, the end-state and lookahead-state flags, the BMP category
//! table, the supplementary category table, and the "additional data"
//! that `DictionaryBasedBreakIterator` turns into one flag per category:
//! whether characters of that category are looked up in the dictionary.

use super::tables::{CompactByteArray, INDEX_COUNT, Reader, SupplementaryTable};

/// `RuleBasedBreakIterator.LABEL`.
const LABEL: &[u8] = b"BIdata\0";

/// `RuleBasedBreakIterator.supportedVersion`.
const SUPPORTED_VERSION: i8 = 1;

/// `RuleBasedBreakIterator.IGNORE`: a category the state machine skips.
pub(super) const IGNORE: i32 = -1;

/// The tables one word-break iterator runs on.
#[derive(Debug)]
pub(super) struct Rules {
    states: Vec<i16>,
    end_states: Vec<bool>,
    lookahead_states: Vec<bool>,
    categories: CompactByteArray,
    supplementary_categories: SupplementaryTable,
    dictionary_categories: Vec<bool>,
    category_count: usize,
}

impl Rules {
    /// Reads and validates a rule file — `validateRuleData` then
    /// `setupTables`, then the dictionary iterator's
    /// `prepareCategoryFlags`.
    pub(super) fn parse(bytes: &[u8]) -> Self {
        let mut reader = Reader::new(bytes);
        assert_eq!(reader.bytes(LABEL.len()), LABEL, "Wrong magic number");
        assert_eq!(reader.byte(), SUPPORTED_VERSION, "Unsupported version");
        let length = reader.length();
        assert_eq!(reader.remaining(), length, "Wrong data length");

        let state_length = reader.length();
        let backward_length = reader.length();
        let end_length = reader.length();
        let lookahead_length = reader.length();
        let bmp_length = reader.length();
        let supplementary_length = reader.length();
        let additional_length = reader.length();
        let _checksum = reader.long();

        let states = reader.shorts(state_length);
        // The backward table serves `previous()` and `following()`, which
        // the Thai filter never calls; it is read past, not kept.
        let _backward = reader.shorts(backward_length);
        let end_states = flags(reader.bytes(end_length));
        let lookahead_states = flags(reader.bytes(lookahead_length));
        let indices = reader.shorts(INDEX_COUNT);
        let values = reader.signed_bytes(bmp_length);
        let supplementary = reader.ints(supplementary_length);
        let dictionary_categories = flags(reader.bytes(additional_length));
        assert_eq!(reader.position(), bytes.len(), "trailing rule data");

        let category_count = states.len() / end_states.len();
        Self {
            states,
            end_states,
            lookahead_states,
            categories: CompactByteArray::new(indices, values),
            supplementary_categories: SupplementaryTable::new(supplementary),
            dictionary_categories,
            category_count,
        }
    }

    /// `lookupCategory(int)` of the rule-based iterator.
    pub(super) fn category(&self, point: u32) -> i32 {
        if point < 0x1_0000 {
            self.categories.element_at(point as u16)
        } else {
            self.supplementary_categories.value(point)
        }
    }

    /// Whether a (non-`IGNORE`) category is one the dictionary covers.
    pub(super) fn is_dictionary_category(&self, category: i32) -> bool {
        self.dictionary_categories[category as usize]
    }

    /// `lookupState(state, category)`.
    pub(super) fn next_state(&self, state: i32, category: i32) -> i32 {
        i32::from(self.states[state as usize * self.category_count + category as usize])
    }

    /// `endStates[state]`.
    pub(super) fn is_end(&self, state: i32) -> bool {
        self.end_states[state as usize]
    }

    /// `lookaheadStates[state]`.
    pub(super) fn is_lookahead(&self, state: i32) -> bool {
        self.lookahead_states[state as usize]
    }
}

/// A byte array read as booleans: exactly `1` is true.
fn flags(bytes: &[u8]) -> Vec<bool> {
    bytes.iter().map(|&byte| byte == 1).collect()
}
