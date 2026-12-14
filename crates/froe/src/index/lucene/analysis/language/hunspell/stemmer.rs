//! `HunspellStemmer` of Lucene 4.7.2: affix stripping with recursion,
//! and `uniqueStems`, the only entry the filter uses.
//!
//! The search order is Java's and so is the result order: the word itself
//! if the dictionary holds it; then, for every suffix the word ends with —
//! shortest stem first, the whole word included, the empty suffix never —
//! each rule in file order; then every prefix from the longest to the
//! **empty** one. A rule applies when its flag is among the continuation
//! flags of the rule it continues (any flag at the top, or after a rule
//! without continuation flags), its condition matches the whole stripped
//! word, and the dictionary has the stripped word with the rule's flag;
//! a cross-product rule then recurses below `recursionCap`.

use super::dictionary::{Affix, Dictionary};
use super::text::fold;
use crate::index::lucene::analysis::language::words::lower_case_code_points;

/// Upper bound on recursive affix depth per token.
const MAX_RECURSION_CAP: i32 = 64;
/// Upper bound on total recursive stem evaluations per token.
const MAX_STEM_STEPS: usize = 10_000;

/// What `uniqueStems` answers for one term, and what it did to the term.
#[derive(Debug, Default)]
pub(super) struct Stems {
    /// The stems, in order.
    pub(super) stems: Vec<Vec<u16>>,
}

/// `uniqueStems(termBuffer, length)`.
///
/// `capacity` is the length of the term attribute's buffer, which Java
/// hands over whole: it adds the **entire buffer** to the de-duplication
/// set, so the word itself is only ever recognised again when the term
/// fills its buffer exactly. And with `ignoreCase` that same `add`
/// lower-cases the buffer in place, which is why a word found as it
/// stands comes back lower-cased.
pub(super) fn unique_stems(
    dictionary: &Dictionary,
    word: &[u16],
    capacity: usize,
    recursion_cap: i32,
) -> Stems {
    let mut seen: Vec<Vec<u16>> = Vec::new();
    let mut stems = Vec::new();
    let mut word = word.to_vec();
    if dictionary.lookup_word(&word).is_some() {
        if dictionary.ignore_case {
            word = fold(&word, dictionary.version);
        }
        if word.len() == capacity {
            seen.push(set_key(dictionary, &word));
        }
        stems.push(word.clone());
    }
    let mut searcher = Searcher {
        dictionary,
        recursion_cap: recursion_cap.min(MAX_RECURSION_CAP),
        steps: 0,
    };
    for stem in searcher.stem(&word, None, 0) {
        let key = set_key(dictionary, &stem);
        if !seen.contains(&key) {
            seen.push(key);
            stems.push(stem);
        }
    }
    Stems { stems }
}

/// The `CharArraySet` key of a stem.
fn set_key(dictionary: &Dictionary, stem: &[u16]) -> Vec<u16> {
    if dictionary.ignore_case {
        fold(stem, dictionary.version)
    } else {
        stem.to_vec()
    }
}

struct Searcher<'a> {
    dictionary: &'a Dictionary,
    recursion_cap: i32,
    steps: usize,
}

impl Searcher<'_> {
    /// `stem(word, length, flags, recursionDepth)`.
    fn stem(&mut self, word: &[u16], flags: Option<&[u16]>, depth: i32) -> Vec<Vec<u16>> {
        if self.steps >= MAX_STEM_STEPS {
            return Vec::new();
        }
        self.steps += 1;
        let mut stems = Vec::new();
        for split in 0..word.len() {
            if self.steps >= MAX_STEM_STEPS {
                break;
            }
            let Some(suffixes) = self.dictionary.lookup_suffix(&word[split..]) else {
                continue;
            };
            for suffix in suffixes.iter().filter(|affix| allows(flags, affix.flag)) {
                if self.steps >= MAX_STEM_STEPS {
                    break;
                }
                let mut stripped = word[..split].to_vec();
                stripped.extend_from_slice(&suffix.strip);
                stems.extend(self.apply(stripped, suffix, depth));
            }
        }
        for split in (0..word.len()).rev() {
            if self.steps >= MAX_STEM_STEPS {
                break;
            }
            let Some(prefixes) = self.dictionary.lookup_prefix(&word[..split]) else {
                continue;
            };
            for prefix in prefixes.iter().filter(|affix| allows(flags, affix.flag)) {
                if self.steps >= MAX_STEM_STEPS {
                    break;
                }
                let mut stripped = prefix.strip.clone();
                stripped.extend_from_slice(&word[split..]);
                stems.extend(self.apply(stripped, prefix, depth));
            }
        }
        stems
    }

    /// `applyAffix`.
    fn apply(&mut self, mut stripped: Vec<u16>, affix: &Affix, depth: i32) -> Vec<Vec<u16>> {
        if self.steps >= MAX_STEM_STEPS {
            return Vec::new();
        }
        self.steps += 1;
        if self.dictionary.ignore_case {
            stripped = lower_case_code_points(&stripped);
        }
        // A condition the port cannot evaluate (froe's regex bounds) is
        // taken as not matching; see the specification's limits.
        let text = String::from_utf16_lossy(&stripped);
        if !affix.condition.matches(&text).unwrap_or(false) {
            return Vec::new();
        }
        let mut stems = Vec::new();
        if self
            .dictionary
            .lookup_word(&stripped)
            .is_some_and(|flags| flags.binary_search(&affix.flag).is_ok())
        {
            stems.push(stripped.clone());
        }
        if affix.cross_product && depth < self.recursion_cap {
            stems.extend(self.stem(&stripped, affix.continuation.as_deref(), depth + 1));
        }
        stems
    }
}

/// `hasCrossCheckedFlag`.
fn allows(flags: Option<&[u16]>, flag: u16) -> bool {
    flags.is_none_or(|flags| flags.binary_search(&flag).is_ok())
}

#[cfg(test)]
mod tests {
    use super::super::super::{FactoryArguments, ResourceLoader, StreamEnd, Term, TermStream};
    use super::super::build_hunspell;
    use std::collections::BTreeMap;

    #[test]
    fn empty_cross_product_affixes_with_large_recursion_cap_do_not_hang_or_overflow() {
        struct Files(BTreeMap<String, Vec<u8>>);
        impl ResourceLoader for Files {
            fn open(&self, name: &str) -> Option<Vec<u8>> {
                self.0.get(name).cloned()
            }
        }
        let affix = b"SET UTF-8\nPFX A Y 1\nPFX A 0 0/AB .\nPFX B Y 1\nPFX B 0 0/AB .\nSFX C Y 1\nSFX C 0 0/ABC .\n".to_vec();
        let dict = b"1\nword/ABC\n".to_vec();
        let files = BTreeMap::from([("a.aff".to_owned(), affix), ("d.dic".to_owned(), dict)]);
        let args = FactoryArguments::new(BTreeMap::from([
            ("luceneMatchVersion".to_owned(), "LUCENE_47".to_owned()),
            ("dictionary".to_owned(), "d.dic".to_owned()),
            ("affix".to_owned(), "a.aff".to_owned()),
            ("recursionCap".to_owned(), i32::MAX.to_string()),
        ]))
        .expect("args");
        let filter = build_hunspell(args, &Files(files)).expect("build hunspell");
        let stream = TermStream {
            terms: vec![Term::new("word", 0, 4)],
            end: StreamEnd::default(),
            failure: None,
        };
        let out = filter.filter(stream);
        assert_eq!(out.terms.len(), 1);
        assert_eq!(out.terms[0].text(), "word");
    }
}
