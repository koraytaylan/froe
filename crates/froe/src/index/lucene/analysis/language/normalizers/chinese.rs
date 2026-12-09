//! `ChineseFilter`, deprecated since 3.1 but still registered as
//! `chinese`.
//!
//! It drops English stop words, and keeps a token only when the
//! `Character.getType` of its **first unit** is a lower- or upper-case
//! letter (and the token is longer than one unit) or another letter. A
//! dropped token simply vanishes: unlike `FilteringTokenFilter`, nothing
//! adds its position increment to the next one, and `end()` is the
//! input's own.
//!
//! An empty term has no first unit, yet Java reads `buffer[0]` anyway —
//! whatever the shared term buffer last held. The filter keeps that unit
//! across streams, as the reused attribute does: the first unit of the
//! last non-empty term it was given, `0` before any.

use std::sync::Mutex;

use super::super::{LanguageFilter, MatchVersion, TermSet, TermStream};
use super::categories::{Category, category};

/// `ChineseFilter.STOP_WORDS`.
const STOP_WORDS: [&str; 31] = [
    "and", "are", "as", "at", "be", "but", "by", "for", "if", "in", "into", "is", "it", "no",
    "not", "of", "on", "or", "such", "that", "the", "their", "then", "there", "these", "they",
    "this", "to", "was", "will", "with",
];

/// `ChineseFilter`.
#[derive(Debug)]
pub(crate) struct ChineseFilter {
    stop_words: TermSet,
    /// `buffer[0]` of the shared term attribute.
    stale_first_unit: Mutex<u16>,
}

impl Default for ChineseFilter {
    fn default() -> Self {
        Self {
            stop_words: TermSet::of(MatchVersion::Current, false, STOP_WORDS),
            stale_first_unit: Mutex::new(0),
        }
    }
}

impl LanguageFilter for ChineseFilter {
    fn filter(&self, mut input: TermStream) -> TermStream {
        let mut stale = self
            .stale_first_unit
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        input.terms.retain(|term| {
            let first = term.term.first().copied().unwrap_or(*stale);
            *stale = first;
            if self.stop_words.contains(&term.term) {
                return false;
            }
            match category(u32::from(first)) {
                Some(Category::Ll | Category::Lu) => term.term.len() > 1,
                Some(Category::Lo) => true,
                _ => false,
            }
        });
        input
    }
}

#[cfg(test)]
mod tests {
    use super::ChineseFilter;
    use crate::index::lucene::analysis::language::{LanguageFilter, StreamEnd, Term, TermStream};

    #[test]
    fn keeps_han_and_long_latin_words_only() {
        let terms = ["中", "the", "a", "ab", "1"]
            .iter()
            .map(|text| Term::new(text, 0, 1))
            .collect();
        let produced = ChineseFilter::default().filter(TermStream {
            terms,
            end: StreamEnd::default(),
            failure: None,
        });
        let texts: Vec<String> = produced.terms.iter().map(Term::text).collect();
        assert_eq!(texts, ["中", "ab"]);
    }
}
