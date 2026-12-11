//! The terms a `FuzzyQuery` accepts and the boost each gets: Lucene
//! 4.7.2's `FuzzyTermsEnum` over `LevenshteinAutomata` of distance 1 and 2,
//! with or without transpositions.
//!
//! Ported in meaning from the Apache-licensed
//! `search/{FuzzyQuery,FuzzyTermsEnum}.java` and
//! `util/automaton/LevenshteinAutomata.java` that `oak-lucene` 1.90.0
//! vendors. `LevenshteinAutomata(word, transpositions).toAutomaton(n)`
//! accepts exactly the strings within edit distance `n` of the word, over
//! code points: Levenshtein's insertions, deletions and substitutions, and
//! with transpositions also the swap of two adjacent code points counted
//! as one edit (the restricted, "optimal string alignment" distance, the
//! one Schulz and Mihov's `Lev1T`/`Lev2T` descriptions compute). The image's
//! jar agrees on every word of up to five letters over three
//! (`tests/fixtures/lucene-multi-term`). froe therefore computes the
//! distance rather than the automaton; the spell checker (QI §6.4) shares
//! [`edit_distance`].

use super::automaton::{code_points_of_units, decode_code_points, java_utf8};

/// `LevenshteinAutomata.MAXIMUM_SUPPORTED_DISTANCE`.
pub(crate) const MAXIMUM_SUPPORTED_DISTANCE: u32 = 2;

/// Which edits a distance counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Edits {
    /// Insertions, deletions and substitutions.
    Levenshtein,
    /// Those and the transposition of two adjacent code points.
    WithTranspositions,
}

/// The edit distance between `word` and `candidate` when it is at most
/// `limit`, else `None`.
pub(crate) fn edit_distance(
    word: &[u32],
    candidate: &[u32],
    limit: u32,
    edits: Edits,
) -> Option<u32> {
    let limit = limit as usize;
    if word.len().abs_diff(candidate.len()) > limit {
        return None;
    }
    // Rows of the dynamic programme over `candidate`'s prefixes; the row
    // before the previous one serves the transposition step.
    let width = candidate.len() + 1;
    let mut before: Vec<usize> = vec![0; width];
    let mut previous: Vec<usize> = (0..width).collect();
    let mut current: Vec<usize> = vec![0; width];
    for (row, &letter) in word.iter().enumerate() {
        current[0] = row + 1;
        let mut smallest = current[0];
        for column in 1..width {
            let substitution = previous[column - 1] + usize::from(letter != candidate[column - 1]);
            let mut best = substitution
                .min(previous[column] + 1)
                .min(current[column - 1] + 1);
            if edits == Edits::WithTranspositions
                && row > 0
                && column > 1
                && letter == candidate[column - 2]
                && word[row - 1] == candidate[column - 1]
            {
                best = best.min(before[column - 2] + 1);
            }
            current[column] = best;
            smallest = smallest.min(best);
        }
        if smallest > limit {
            return None;
        }
        std::mem::swap(&mut before, &mut previous);
        std::mem::swap(&mut previous, &mut current);
    }
    let distance = previous[width - 1];
    (distance <= limit).then(|| u32::try_from(distance).unwrap_or(u32::MAX))
}

/// The terms one `FuzzyQuery` accepts in a field, and their boosts.
#[derive(Clone, Debug)]
pub(crate) enum FuzzyTerms {
    /// `SingleTermsEnum`: with `maxEdits == 0`, or a prefix at least as
    /// long as the text (in UTF-16 units), only the query's own bytes, at
    /// the `BoostAttribute` default `1.0f`.
    Exact(Vec<u8>),
    /// `FuzzyTermsEnum`.
    Edits(FuzzyMatcher),
}

/// `FuzzyTermsEnum` with an integral `minSimilarity` (`raw`): every term
/// whose first `prefix` code points are the text's and whose rest is
/// within `max_edits` of the text's rest.
#[derive(Clone, Debug)]
pub(crate) struct FuzzyMatcher {
    /// `termText`: the code points of `term.text()`.
    text: Vec<u32>,
    /// `realPrefixLength`.
    prefix: usize,
    max_edits: u32,
    edits: Edits,
}

impl FuzzyTerms {
    /// `FuzzyQuery.getTermsEnum` for a query whose `term.text()` is
    /// `text_units` and whose bytes are `bytes`, after the constructor's
    /// checks.
    pub(crate) fn new(
        bytes: &[u8],
        text_units: &[u16],
        max_edits: u32,
        prefix_length: usize,
        edits: Edits,
    ) -> Self {
        if max_edits == 0 || prefix_length >= text_units.len() {
            return Self::Exact(bytes.to_vec());
        }
        let text = code_points_of_units(text_units);
        let prefix = prefix_length.min(text.len());
        Self::Edits(FuzzyMatcher {
            text,
            prefix,
            max_edits,
            edits,
        })
    }

    /// The bytes every accepted term starts with, where the enumeration
    /// may seek.
    pub(crate) fn seek_prefix(&self) -> Vec<u8> {
        match self {
            Self::Exact(bytes) => bytes.clone(),
            Self::Edits(matcher) => java_utf8(&matcher.text[..matcher.prefix]),
        }
    }

    /// The term's `BoostAttribute` when the enumeration accepts it.
    pub(crate) fn boost(&self, term: &[u8]) -> Option<f32> {
        match self {
            Self::Exact(bytes) => (term == bytes.as_slice()).then_some(1.0),
            Self::Edits(matcher) => matcher.boost(term),
        }
    }
}

impl FuzzyMatcher {
    /// `AutomatonFuzzyTermsEnum.accept`: the smallest distance an automaton
    /// accepts the term at, and `similarity = 1 - ed / min(codePoints,
    /// termLength)` in `float`, accepted when above `minSimilarity` (0)
    /// and boosted by `(similarity - minSimilarity) * scale_factor` (× 1).
    fn boost(&self, term: &[u8]) -> Option<f32> {
        let code_points = decode_code_points(term)?;
        let (prefix, rest) = self.text.split_at(self.prefix);
        if code_points.len() < prefix.len() || &code_points[..prefix.len()] != prefix {
            return None;
        }
        let distance = edit_distance(
            rest,
            &code_points[prefix.len()..],
            self.max_edits,
            self.edits,
        )?;
        if distance == 0 {
            return Some(1.0);
        }
        let shorter = code_points.len().min(self.text.len());
        #[expect(clippy::cast_precision_loss, reason = "Java's (float) of an int")]
        let similarity = 1.0f32 - (distance as f32 / shorter as f32);
        let minimum_similarity = 0.0f32;
        let scale_factor = 1.0f32 / (1.0f32 - minimum_similarity);
        (similarity > minimum_similarity)
            .then_some((similarity - minimum_similarity) * scale_factor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str) -> Vec<u32> {
        text.chars().map(u32::from).collect()
    }

    fn distance(first: &str, second: &str, edits: Edits) -> Option<u32> {
        edit_distance(&word(first), &word(second), 2, edits)
    }

    #[test]
    fn transpositions_count_once_without_editing_between() {
        assert_eq!(distance("ab", "ba", Edits::WithTranspositions), Some(1));
        assert_eq!(distance("ab", "ba", Edits::Levenshtein), Some(2));
        // Optimal string alignment: "ca" to "abc" is 3, not Damerau's 2.
        assert_eq!(distance("ca", "abc", Edits::WithTranspositions), None);
        assert_eq!(distance("abc", "abc", Edits::Levenshtein), Some(0));
    }

    #[test]
    fn a_prefix_must_match_exactly() {
        let units: Vec<u16> = "abc".encode_utf16().collect();
        let terms = FuzzyTerms::new(b"abc", &units, 1, 1, Edits::WithTranspositions);
        assert_eq!(terms.boost(b"abd"), Some(1.0 - 1.0 / 3.0));
        assert_eq!(terms.boost(b"xbc"), None);
        assert_eq!(terms.boost(b"abc"), Some(1.0));
        assert_eq!(terms.seek_prefix(), b"a");
    }

    #[test]
    fn similarity_must_stay_positive() {
        let units: Vec<u16> = "a".encode_utf16().collect();
        let terms = FuzzyTerms::new(b"a", &units, 2, 0, Edits::Levenshtein);
        assert_eq!(terms.boost(b"b"), None);
        assert_eq!(terms.boost(b"ab"), None);
        assert_eq!(terms.boost(b"a"), Some(1.0));
    }

    #[test]
    fn a_prefix_as_long_as_the_text_takes_only_the_term() {
        let units: Vec<u16> = "\u{1d538}b".encode_utf16().collect();
        let bytes = "\u{1d538}b".as_bytes();
        // Two code points, three UTF-16 units: a prefix of 2 still edits.
        assert!(matches!(
            FuzzyTerms::new(bytes, &units, 1, 2, Edits::Levenshtein),
            FuzzyTerms::Edits(_)
        ));
        assert!(matches!(
            FuzzyTerms::new(bytes, &units, 1, 3, Edits::Levenshtein),
            FuzzyTerms::Exact(_)
        ));
        assert!(matches!(
            FuzzyTerms::new(bytes, &units, 0, 0, Edits::Levenshtein),
            FuzzyTerms::Exact(_)
        ));
    }
}
