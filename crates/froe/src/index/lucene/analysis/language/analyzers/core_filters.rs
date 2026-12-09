//! The generic filters the language analyzers put around their language
//! steps: `StopFilter`, `LowerCaseFilter`, `StandardFilter` and
//! `StemmerOverrideFilter`, as 4.7.2 has them.
//!
//! They live here, beside the analyzers, because these chains need them
//! with fixed arguments; the factories of the same names belong to the
//! generic half of the analysis port.

use std::collections::HashMap;

use super::super::words::lower_case_code_points;
use super::super::{LanguageFilter, MatchVersion, TermSet, TermStream};
use crate::index::lucene::analysis::unicode::to_lower_case;

/// Whether a filtering filter folds the increments of what it removes into
/// what it keeps — `setEnablePositionIncrements`, which only the Irish
/// analyzer turns off, and only before `LUCENE_44`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PositionIncrements {
    /// The default: a removed token's increment moves to the next kept one,
    /// and the trailing ones to `end()`.
    Preserved,
    /// The old mode: increments of removed tokens are lost, and only the
    /// first kept token is lifted from an increment of 0 to 1.
    Discarded,
}

/// `StopFilter` over `FilteringTokenFilter`.
#[derive(Clone, Debug)]
pub(crate) struct StopFilter {
    words: TermSet,
    increments: PositionIncrements,
}

impl StopFilter {
    /// A filter removing the set's words.
    pub(crate) fn new(words: TermSet, increments: PositionIncrements) -> Self {
        Self { words, increments }
    }
}

impl LanguageFilter for StopFilter {
    fn filter(&self, input: TermStream) -> TermStream {
        let mut kept = Vec::with_capacity(input.terms.len());
        let mut skipped = 0u32;
        let mut first = true;
        for mut term in input.terms {
            if self.words.contains(&term.term) {
                skipped = skipped.wrapping_add(term.position_increment);
                continue;
            }
            match self.increments {
                PositionIncrements::Preserved => {
                    term.position_increment = term.position_increment.wrapping_add(skipped);
                }
                PositionIncrements::Discarded => {
                    if first && term.position_increment == 0 {
                        term.position_increment = 1;
                    }
                    first = false;
                }
            }
            skipped = 0;
            kept.push(term);
        }
        let mut end = input.end;
        // `end()` adds what the final, exhausted pull skipped.
        if self.increments == PositionIncrements::Preserved {
            end.position_increment = end.position_increment.wrapping_add(skipped);
        }
        TermStream {
            terms: kept,
            end,
            failure: input.failure,
        }
    }
}

/// `LowerCaseFilter(matchVersion)`: per code point from `LUCENE_31`, per
/// UTF-16 unit before it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LowerCaseFilter {
    match_version: MatchVersion,
}

impl LowerCaseFilter {
    /// The filter of this version.
    pub(crate) fn new(match_version: MatchVersion) -> Self {
        Self { match_version }
    }
}

impl LanguageFilter for LowerCaseFilter {
    fn filter(&self, mut input: TermStream) -> TermStream {
        for term in &mut input.terms {
            term.term = if self.match_version.on_or_after(MatchVersion::Lucene31) {
                lower_case_code_points(&term.term)
            } else {
                term.term
                    .iter()
                    .map(|&unit| to_lower_case(u32::from(unit)) as u16)
                    .collect()
            };
        }
        input
    }
}

/// `StandardFilter(matchVersion)`: nothing at all from `LUCENE_31`; before
/// it, the classic grammar's clean-up — a trailing `'s` or `'S` off an
/// `<APOSTROPHE>` token, the dots out of an `<ACRONYM>`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct StandardFilter {
    match_version: MatchVersion,
}

impl StandardFilter {
    /// The filter of this version.
    pub(crate) fn new(match_version: MatchVersion) -> Self {
        Self { match_version }
    }
}

impl LanguageFilter for StandardFilter {
    fn filter(&self, mut input: TermStream) -> TermStream {
        if self.match_version.on_or_after(MatchVersion::Lucene31) {
            return input;
        }
        let apostrophe = u16::from(b'\'');
        for term in &mut input.terms {
            let length = term.term.len();
            if term.token_type == "<APOSTROPHE>"
                && length >= 2
                && term.term[length - 2] == apostrophe
                && matches!(term.term[length - 1], 0x73 | 0x53)
            {
                term.term.truncate(length - 2);
            } else if term.token_type == "<ACRONYM>" {
                term.term.retain(|&unit| unit != u16::from(b'.'));
            }
        }
        input
    }
}

/// `StemmerOverrideFilter` over a case-sensitive dictionary: a term that is
/// not yet a keyword and is a whole key becomes its value, and a keyword.
#[derive(Clone, Debug)]
pub(crate) struct StemmerOverrideFilter {
    dictionary: HashMap<Vec<u16>, Vec<u16>>,
}

impl StemmerOverrideFilter {
    /// A filter over these `(word, stem)` pairs.
    pub(crate) fn new(pairs: &[(&str, &str)]) -> Self {
        Self {
            dictionary: pairs
                .iter()
                .map(|(word, stem)| (word.encode_utf16().collect(), stem.encode_utf16().collect()))
                .collect(),
        }
    }
}

impl LanguageFilter for StemmerOverrideFilter {
    fn filter(&self, mut input: TermStream) -> TermStream {
        for term in &mut input.terms {
            if term.keyword {
                continue;
            }
            if let Some(stem) = self.dictionary.get(&term.term) {
                term.term.clone_from(stem);
                term.keyword = true;
            }
        }
        input
    }
}

#[cfg(test)]
mod tests {
    use super::{LanguageFilter, PositionIncrements, StopFilter};
    use crate::index::lucene::analysis::language::{
        MatchVersion, StreamEnd, Term, TermSet, TermStream,
    };

    fn stream(words: &[&str]) -> TermStream {
        let mut offset = 0;
        let terms = words
            .iter()
            .map(|word| {
                let length = word.len() as u32;
                let term = Term::new(word, offset, offset + length);
                offset += length + 1;
                term
            })
            .collect();
        TermStream {
            terms,
            end: StreamEnd {
                position_increment: 0,
                offset,
            },
            failure: None,
        }
    }

    #[test]
    fn removed_words_lend_their_increments_forward_and_to_the_end() {
        let filter = StopFilter::new(
            TermSet::of(MatchVersion::Lucene47, false, ["the"]),
            PositionIncrements::Preserved,
        );
        let filtered = filter.filter(stream(&["the", "cat", "the", "the"]));
        assert_eq!(filtered.terms.len(), 1);
        assert_eq!(filtered.terms[0].position_increment, 2);
        assert_eq!(filtered.end.position_increment, 2);
    }

    #[test]
    fn the_old_mode_drops_increments() {
        let filter = StopFilter::new(
            TermSet::of(MatchVersion::Lucene43, true, ["h"]),
            PositionIncrements::Discarded,
        );
        let filtered = filter.filter(stream(&["H", "cat"]));
        assert_eq!(filtered.terms[0].position_increment, 1);
        assert_eq!(filtered.end.position_increment, 0);
    }
}
