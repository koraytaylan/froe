//! The English filters of `lucene-analyzers-common` 4.7.2: Porter, `KStem`,
//! the minimal stemmer and the possessive filter.
//!
//! `docs/analysis/lucene-language-english.md` is the specification. Every
//! filter rewrites terms one for one — no token is added or dropped, no
//! offset, increment or type changes — so a term's `stop` passes through.
//! The three stemmers leave a keyword alone; the possessive filter, as in
//! Java, does not look at the keyword attribute.
//!
//! # For the analyzers
//!
//! `EnglishAnalyzer` builds its chain from [`porter_stem_filter`] and
//! [`english_possessive_filter`]; [`kstem_filter`] and
//! [`english_minimal_stem_filter`] are there for any other chain.

mod kstem;
mod porter;

use super::{
    BuildError, FactoryArguments, LanguageFilter, MatchVersion, ResourceLoader, TermStream,
};

/// The SPI names this group answers to.
pub(super) const NAMES: &[&str] = &[
    "porterstem",
    "kstem",
    "englishminimalstem",
    "englishpossessive",
];

/// Builds one of this group's factories.
pub(super) fn build(
    name: &str,
    arguments: FactoryArguments,
    _loader: &dyn ResourceLoader,
) -> Option<Result<Box<dyn LanguageFilter>, BuildError>> {
    let built = match name {
        "porterstem" => arguments.finish().map(|()| porter_stem_filter()),
        "kstem" => arguments.finish().map(|()| kstem_filter()),
        "englishminimalstem" => arguments.finish().map(|()| english_minimal_stem_filter()),
        "englishpossessive" => arguments
            .assure_match_version("org.apache.lucene.analysis.en.EnglishPossessiveFilterFactory")
            .and_then(|version| {
                arguments
                    .finish()
                    .map(|()| english_possessive_filter(version))
            }),
        _ => return None,
    };
    Some(built)
}

/// `new PorterStemFilter(input)`.
#[must_use]
pub(crate) fn porter_stem_filter() -> Box<dyn LanguageFilter> {
    Box::new(Stemming(Stemmer::Porter))
}

/// `new KStemFilter(input)`.
#[must_use]
pub(crate) fn kstem_filter() -> Box<dyn LanguageFilter> {
    Box::new(Stemming(Stemmer::KStem))
}

/// `new EnglishMinimalStemFilter(input)`.
#[must_use]
pub(crate) fn english_minimal_stem_filter() -> Box<dyn LanguageFilter> {
    Box::new(Stemming(Stemmer::Minimal))
}

/// `new EnglishPossessiveFilter(matchVersion, input)`.
#[must_use]
pub(crate) fn english_possessive_filter(match_version: MatchVersion) -> Box<dyn LanguageFilter> {
    Box::new(Possessive { match_version })
}

/// Which stemmer a [`Stemming`] filter runs.
#[derive(Clone, Copy, Debug)]
enum Stemmer {
    Porter,
    KStem,
    Minimal,
}

/// A stemmer over every term that is not a keyword.
#[derive(Debug)]
struct Stemming(Stemmer);

impl LanguageFilter for Stemming {
    fn filter(&self, mut input: TermStream) -> TermStream {
        for term in input.terms.iter_mut().filter(|term| !term.keyword) {
            match self.0 {
                Stemmer::Porter => term.term = porter::stem(&term.term),
                Stemmer::KStem => {
                    if let Some(stem) = kstem::stem(&term.term) {
                        term.term = stem;
                    }
                }
                Stemmer::Minimal => {
                    let length = minimal_stem(&mut term.term);
                    term.term.truncate(length);
                }
            }
        }
        input
    }
}

/// `EnglishMinimalStemmer.stem`, in place, answering the stemmed length:
/// plural `-s` removed unless after `u` or
/// `s`; `-ies` to `-y` unless after `a` or `e`; `-es` kept after a vowel
/// as `-e`; and `-ies`, `-aes`, `-oes`, `-ees` otherwise kept.
fn minimal_stem(word: &mut [u16]) -> usize {
    let length = word.len();
    if length < 3 || word[length - 1] != u16::from(b's') {
        return length;
    }
    let is = |index: usize, character: u8| word[index] == u16::from(character);
    match u8::try_from(word[length - 2]) {
        Ok(b'u' | b's') => length,
        Ok(b'e') => {
            if length > 3 && is(length - 3, b'i') && !is(length - 4, b'a') && !is(length - 4, b'e')
            {
                word[length - 3] = u16::from(b'y');
                return length - 2;
            }
            if is(length - 3, b'i')
                || is(length - 3, b'a')
                || is(length - 3, b'o')
                || is(length - 3, b'e')
            {
                return length;
            }
            length - 1
        }
        _ => length - 1,
    }
}

/// `EnglishPossessiveFilter`: a trailing `'s` (or, from `LUCENE_36`,
/// `’s` and `＇s`), in either case of `s`, is removed — keyword or not.
#[derive(Debug)]
struct Possessive {
    match_version: MatchVersion,
}

impl LanguageFilter for Possessive {
    fn filter(&self, mut input: TermStream) -> TermStream {
        let modern = self.match_version.on_or_after(MatchVersion::Lucene36);
        for term in &mut input.terms {
            let length = term.term.len();
            if length < 2 {
                continue;
            }
            let apostrophe = term.term[length - 2];
            let is_apostrophe = apostrophe == u16::from(b'\'')
                || (modern && (apostrophe == 0x2019 || apostrophe == 0xff07));
            let last = term.term[length - 1];
            if is_apostrophe && (last == u16::from(b's') || last == u16::from(b'S')) {
                term.term.truncate(length - 2);
            }
        }
        input
    }
}
