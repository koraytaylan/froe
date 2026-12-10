//! `CharArraySet`: Lucene's word set, case-folded or not.
//!
//! A case-insensitive set stores each word lower-cased in place by
//! `CharacterUtils.toLowerCase` and compares a probe code point by code
//! point through `Character.toLowerCase`. Under a match version before 3.1
//! (`Java4CharacterUtils`) both work per UTF-16 unit, so a supplementary
//! character is never folded. No JDK 21 case mapping changes a code
//! point's plane (`java::unicode`'s parity tests check it), so folding the probe
//! the same way and comparing exactly is the same relation.

use std::collections::HashSet;

use super::jdk_character::{code_point_at, to_lower_case, write_code_point};
use super::version::Version;

/// A set of words.
#[derive(Clone, Debug)]
pub(crate) struct CharArraySet {
    ignore_case: bool,
    per_unit: bool,
    words: HashSet<Vec<u16>>,
}

impl CharArraySet {
    /// `new CharArraySet(matchVersion, capacity, ignoreCase)`.
    pub(crate) fn new(version: Version, ignore_case: bool) -> Self {
        Self {
            ignore_case,
            per_unit: !version.on_or_after(Version::Lucene31),
            words: HashSet::new(),
        }
    }

    /// The set's own form of `word`: folded when the set ignores case.
    fn key_of(&self, word: &[u16]) -> Vec<u16> {
        let mut key = word.to_vec();
        if self.ignore_case {
            lower_case_in_place(&mut key, self.per_unit);
        }
        key
    }

    /// `add`.
    pub(crate) fn add(&mut self, word: &[u16]) {
        let key = self.key_of(word);
        self.words.insert(key);
    }

    /// `add(String)`.
    pub(crate) fn add_str(&mut self, word: &str) {
        let units: Vec<u16> = word.encode_utf16().collect();
        self.add(&units);
    }

    /// `contains(char[], int, int)`.
    pub(crate) fn contains(&self, word: &[u16]) -> bool {
        if self.ignore_case {
            self.words.contains(&self.key_of(word))
        } else {
            self.words.contains(word)
        }
    }
}

/// `CharacterUtils.toLowerCase(buffer, 0, length)`, which writes each
/// lowered code point back where it was read.
pub(crate) fn lower_case_in_place(units: &mut [u16], per_unit: bool) {
    let mut at = 0;
    while at < units.len() {
        let point = if per_unit {
            u32::from(units[at])
        } else {
            code_point_at(units, at, units.len())
        };
        at += write_code_point(units, at, to_lower_case(point));
    }
}
