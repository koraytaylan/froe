//! `ThaiWordFilter` of Lucene 4.7.2 (SPI name `thaiword`), with the JDK
//! word-break iterator it delegates to.
//!
//! `docs/analysis/lucene-language-thai.md` is the specification. The
//! filter hands every token whose **first** `char` lies in the Thai block
//! (U+0E00–U+0E7F) to `BreakIterator.getWordInstance(new Locale("th"))` of
//! the running JVM and emits one token per segment — every segment,
//! spaces and punctuation included, since the filter keeps them all. In
//! the pinned image (Temurin 21.0.10+7, `jdk.localedata` present) that
//! iterator is `sun.text.DictionaryBasedBreakIterator` over
//! `WordBreakIteratorData_th` and `thai_dict`, which `data/` embeds byte
//! for byte (provenance in the specification), so `DBBI_AVAILABLE` is
//! true and the filter never refuses.
//!
//! The first segment keeps the token's attributes, increment included;
//! every later one is a copy of the token with the segment's text and an
//! increment of 1 (the original increment before `LUCENE_31`). Offsets
//! move with the segment unless the token's offsets do not span its text
//! — "a synonym", the filter says — in which case every segment keeps the
//! token's own. Before `LUCENE_31` the filter also lower-cases first, per
//! `char`, as its constructor wraps the input in a `LowerCaseFilter`.
//!
//! For the analyzers: [`ThaiWordFilter::new`] is the filter
//! `ThaiAnalyzer` builds with its match version.

mod breaker;
mod dictionary;
mod rules;
mod tables;

use std::sync::OnceLock;

use super::{
    BuildError, FactoryArguments, LanguageFilter, MatchVersion, ResourceLoader, Term, TermStream,
};
use crate::index::lucene::analysis::unicode::to_lower_case;
use breaker::{Breaker, DONE};

/// The SPI names this group answers to.
pub(super) const NAMES: &[&str] = &["thaiword"];

/// The factory's class, as `assureMatchVersion` names it.
const FACTORY_CLASS: &str = "org.apache.lucene.analysis.th.ThaiWordFilterFactory";

/// Builds `ThaiWordFilterFactory`: a match version is required, and no
/// other argument is accepted.
pub(super) fn build(
    name: &str,
    arguments: FactoryArguments,
    _loader: &dyn ResourceLoader,
) -> Option<Result<Box<dyn LanguageFilter>, BuildError>> {
    (name == "thaiword").then(|| build_factory(arguments))
}

/// The factory's constructor: `assureMatchVersion`, then the refusal of
/// anything left over.
fn build_factory(arguments: FactoryArguments) -> Result<Box<dyn LanguageFilter>, BuildError> {
    let match_version = arguments.assure_match_version(FACTORY_CLASS)?;
    arguments.finish()?;
    Ok(Box::new(ThaiWordFilter::new(match_version)))
}

/// The JDK's two Thai word-break data files, decoded once.
struct ThaiData {
    rules: rules::Rules,
    dictionary: dictionary::Dictionary,
}

/// The decoded data, shared by every filter.
fn data() -> &'static ThaiData {
    static DATA: OnceLock<ThaiData> = OnceLock::new();
    DATA.get_or_init(|| ThaiData {
        rules: rules::Rules::parse(include_bytes!("data/WordBreakIteratorData_th")),
        dictionary: dictionary::Dictionary::parse(include_bytes!("data/thai_dict")),
    })
}

/// `ThaiWordFilter`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ThaiWordFilter {
    match_version: MatchVersion,
}

impl ThaiWordFilter {
    /// `new ThaiWordFilter(matchVersion, input)`.
    pub(crate) fn new(match_version: MatchVersion) -> Self {
        Self { match_version }
    }

    /// Whether this version still lower-cases and keeps increments.
    fn is_legacy(self) -> bool {
        !self.match_version.on_or_after(MatchVersion::Lucene31)
    }
}

impl LanguageFilter for ThaiWordFilter {
    fn filter(&self, input: TermStream) -> TermStream {
        let mut terms = Vec::with_capacity(input.terms.len());
        let mut end = input.end;
        let mut failure = input.failure;
        for mut term in input.terms {
            if self.is_legacy() {
                term.term = lower_case_per_char(&term.term);
            }
            if split(term.clone(), !self.is_legacy(), &mut terms) == Split::StreamEnded {
                // `incrementToken` answered false with the source mid-way:
                // `end()` reports where the source stopped.
                end = term.stop;
                failure = None;
                break;
            }
        }
        TermStream {
            terms,
            end,
            failure,
        }
    }
}

/// Whether the filter carried on after a token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Split {
    Continued,
    /// The iterator answered `DONE` for a token's first segment, which
    /// makes `incrementToken` end the whole stream.
    StreamEnded,
}

/// One token through the filter: passed on, or split into its segments.
fn split(term: Term, handle_increments: bool, output: &mut Vec<Term>) -> Split {
    let is_thai = term
        .term
        .first()
        .is_some_and(|&unit| (0x0e00..=0x0e7f).contains(&unit));
    if !is_thai {
        output.push(term);
        return Split::Continued;
    }
    let illegal_offsets =
        i64::from(term.end_offset) - i64::from(term.start_offset) != term.term.len() as i64;
    let mut breaker = Breaker::new(&term.term);
    let first = breaker.next();
    if first == DONE {
        return Split::StreamEnded;
    }
    output.push(segment(&term, 0, first, illegal_offsets, None));
    loop {
        let start = breaker.current();
        let end = breaker.next();
        if end == DONE {
            return Split::Continued;
        }
        let increment = handle_increments.then_some(1);
        output.push(segment(&term, start, end, illegal_offsets, increment));
    }
}

/// A copy of the token holding one segment of its text.
fn segment(
    term: &Term,
    start: i32,
    end: i32,
    illegal_offsets: bool,
    position_increment: Option<u32>,
) -> Term {
    let (start, end) = (start as usize, end as usize);
    let mut part = term.clone();
    part.term = term.term[start..end].to_vec();
    if !illegal_offsets {
        part.start_offset = term.start_offset + start as u32;
        part.end_offset = term.start_offset + end as u32;
    }
    if let Some(increment) = position_increment {
        part.position_increment = increment;
    }
    part
}

/// `LowerCaseFilter` before `LUCENE_31`: `Character.toLowerCase(char)`
/// unit by unit, surrogates untouched.
fn lower_case_per_char(units: &[u16]) -> Vec<u16> {
    units
        .iter()
        .map(|&unit| {
            if (0xd800..0xe000).contains(&unit) {
                unit
            } else {
                to_lower_case(u32::from(unit)) as u16
            }
        })
        .collect()
}

#[cfg(test)]
mod tests;
