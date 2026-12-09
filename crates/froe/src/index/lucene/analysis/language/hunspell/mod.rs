//! `HunspellStemFilterFactory` of Lucene 4.7.2 — the pre-4.8 Hunspell
//! stemmer, before Lucene rewrote it over an FST.
//!
//! `docs/analysis/lucene-language-hunspell.md` is the specification.
//!
//! # The factory
//!
//! `dictionary` (required; comma-separated resource names, split as
//! `String.split(",")` splits — no trimming), `affix` (one resource),
//! `ignoreCase` (default false), `strictAffixParsing` (default true) and
//! `recursionCap` (default 2). It needs `luceneMatchVersion`, which also
//! decides how an ignore-case dictionary folds case. There is no `dedup`
//! parameter in 4.7.2: the factory always de-duplicates. The dictionaries
//! are opened first, then the affix file, through the definition's
//! resource loader.
//!
//! # The filter
//!
//! A keyword passes untouched. Any other term the stemmer has no stem for
//! passes unchanged; otherwise the term becomes its first stem and each
//! further stem follows as its own token at position increment 0, with
//! the first token's offsets, type, flags and payload. The extra tokens
//! are emitted without pulling the source, so they share the first
//! token's `stop`.
//!
//! The filter keeps one piece of state across streams, as the reused
//! Java filter does: the capacity of the term attribute's buffer (see
//! [`stemmer::unique_stems`]). It starts at Lucene's 16 and grows with
//! every term this filter sees or writes, by `ArrayUtil.oversize`.

mod charset;
mod dictionary;
mod jis;
mod stemmer;
mod text;
mod tries;
mod utf;

use std::sync::{Arc, Mutex};

use self::dictionary::Dictionary;
use super::{BuildError, FactoryArguments, LanguageFilter, ResourceLoader, TermStream};

/// The SPI names this group answers to.
pub(super) const NAMES: &[&str] = &["hunspellstem"];

/// The factory class, as `assureMatchVersion` names it.
const FACTORY_CLASS: &str = "org.apache.lucene.analysis.hunspell.HunspellStemFilterFactory";

/// Builds one of this group's factories.
pub(super) fn build(
    name: &str,
    arguments: FactoryArguments,
    loader: &dyn ResourceLoader,
) -> Option<Result<Box<dyn LanguageFilter>, BuildError>> {
    (name == "hunspellstem").then(|| build_hunspell(arguments, loader))
}

fn build_hunspell(
    mut arguments: FactoryArguments,
    loader: &dyn ResourceLoader,
) -> Result<Box<dyn LanguageFilter>, BuildError> {
    let version = arguments.assure_match_version(FACTORY_CLASS)?;
    let dictionary_names = arguments.require("dictionary")?;
    let affix_name = arguments.get("affix");
    let ignore_case = arguments.get_boolean("ignoreCase", false);
    let strict = arguments.get_boolean("strictAffixParsing", true);
    let recursion_cap = arguments.get_int("recursionCap", 2)?;
    arguments.finish()?;
    let open = |name: &str| {
        loader
            .open(name)
            .ok_or_else(|| BuildError::MissingResource {
                name: name.to_owned(),
            })
    };
    let dictionaries = split_dictionary_names(&dictionary_names)
        .iter()
        .map(|name| open(name))
        .collect::<Result<Vec<_>, _>>()?;
    let affix_name = affix_name.ok_or_else(|| BuildError::Configuration {
        message: "the hunspellstem factory opens its affix file without an 'affix' argument"
            .to_owned(),
    })?;
    let affix = open(&affix_name)?;
    let dictionary = Dictionary::read(&affix, &dictionaries, version, ignore_case, strict)?;
    Ok(hunspell_stem_filter(Arc::new(dictionary), recursion_cap))
}

/// `dictionaryArg.split(",")`: unlike the factories' `splitFileNames`,
/// no escaping — so the split is the plain `String.split`.
fn split_dictionary_names(names: &str) -> Vec<String> {
    let units: Vec<u16> = names.encode_utf16().collect();
    text::split_commas(&units)
        .into_iter()
        .map(String::from_utf16_lossy)
        .collect()
}

/// `new HunspellStemFilter(input, dictionary, recursionCap)`, which
/// de-duplicates.
fn hunspell_stem_filter(
    dictionary: Arc<Dictionary>,
    recursion_cap: i32,
) -> Box<dyn LanguageFilter> {
    Box::new(HunspellStemFilter {
        dictionary,
        recursion_cap,
        capacity: Mutex::new(INITIAL_CAPACITY),
    })
}

/// `ArrayUtil.oversize(10, 2)`: the term attribute's first buffer.
const INITIAL_CAPACITY: usize = 16;

/// `ArrayUtil.oversize(minimum, 2)` on a 64-bit JVM: an eighth more (at
/// least three), rounded up to a multiple of four.
fn oversize(minimum: usize) -> usize {
    if minimum == 0 {
        return 0;
    }
    (minimum + (minimum >> 3).max(3) + 3) & !3
}

/// The buffer capacity after the term attribute holds `length` units.
fn grown(capacity: usize, length: usize) -> usize {
    if capacity < length {
        oversize(length)
    } else {
        capacity
    }
}

/// The filter: a shared dictionary and the term buffer's capacity.
#[derive(Debug)]
struct HunspellStemFilter {
    dictionary: Arc<Dictionary>,
    recursion_cap: i32,
    capacity: Mutex<usize>,
}

impl LanguageFilter for HunspellStemFilter {
    fn filter(&self, input: TermStream) -> TermStream {
        let mut capacity = self
            .capacity
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut terms = Vec::with_capacity(input.terms.len());
        for term in input.terms {
            *capacity = grown(*capacity, term.term.len());
            if term.keyword {
                terms.push(term);
                continue;
            }
            let found =
                stemmer::unique_stems(&self.dictionary, &term.term, *capacity, self.recursion_cap);
            let mut stems = found.stems.into_iter();
            let Some(first) = stems.next() else {
                terms.push(term);
                continue;
            };
            *capacity = grown(*capacity, first.len());
            let mut stemmed = term;
            stemmed.term = first;
            let template = stemmed.clone();
            terms.push(stemmed);
            for stem in stems {
                *capacity = grown(*capacity, stem.len());
                let mut extra = template.clone();
                extra.term = stem;
                extra.position_increment = 0;
                terms.push(extra);
            }
        }
        TermStream {
            terms,
            end: input.end,
            failure: input.failure,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{grown, oversize, split_dictionary_names};

    #[test]
    fn oversize_matches_array_util_on_64_bit() {
        assert_eq!(oversize(10), 16);
        assert_eq!(oversize(17), 20);
        assert_eq!(oversize(100), 112);
        assert_eq!(grown(16, 16), 16);
        assert_eq!(grown(16, 17), 20);
    }

    #[test]
    fn dictionary_names_split_without_trimming_or_escapes() {
        assert_eq!(split_dictionary_names("a.dic, b.dic"), ["a.dic", " b.dic"]);
        assert!(split_dictionary_names(",").is_empty());
    }
}
