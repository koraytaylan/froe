//! `LikePattern` (QL §8.4): the pattern `LIKE` and an unescaped full-text
//! term with a wildcard match with, and the bounds a `LIKE` restriction
//! hands to the indexes.
//!
//! Ported from Oak 1.90.0 `oak-query-spi`
//! `spi/query/fulltext/LikePattern.java` (Apache-2.0). Patterns, values and
//! bounds are UTF-16 units, as Java's `String`s are: an upper bound may end
//! in a lone surrogate.

/// The type of one pattern element (`LikePattern.MATCH`, `ONE`, `ANY`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Element {
    /// The unit must equal the pattern's unit.
    Match,
    /// `_`: exactly one unit.
    One,
    /// `%`: any sequence of units.
    Any,
}

/// A compiled `LIKE` pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LikePattern {
    /// `invalidPattern`: the pattern ends in an unescaped `\`; it matches
    /// nothing and has no bounds.
    invalid: bool,
    /// `patternChars[0..patternLength]`: one unit per element, escapes
    /// removed. Where an `ANY` and a `ONE` swapped types, the units stayed.
    units: Vec<u16>,
    /// `patternTypes[0..patternLength]`.
    types: Vec<Element>,
    /// `getLowerBound()`.
    lower_bound: Option<Vec<u16>>,
    /// `getUpperBound()`.
    upper_bound: Option<Vec<u16>>,
}

impl LikePattern {
    /// `new LikePattern(pattern)`: `initPattern` then `initBounds`.
    pub(crate) fn new(pattern: &[u16]) -> Self {
        let mut like = Self {
            invalid: false,
            units: Vec::with_capacity(pattern.len()),
            types: Vec::with_capacity(pattern.len()),
            lower_bound: None,
            upper_bound: None,
        };
        like.init_pattern(pattern);
        like.init_bounds();
        like
    }

    /// `initPattern`: `\` escapes the next unit, consecutive `%` collapse
    /// (a `_` between them does not reset the run, so `%_%` is `%_`), and
    /// each `ANY` directly followed by a `ONE` swaps types with it, left to
    /// right, so an `ANY` moves past every `ONE` after it.
    fn init_pattern(&mut self, pattern: &[u16]) {
        let mut last_any = false;
        let mut at = 0;
        while at < pattern.len() {
            let mut unit = pattern[at];
            let element = if unit == u16::from(b'\\') {
                if at + 1 >= pattern.len() {
                    // Oak returns here: the elements read so far stay, but
                    // an invalid pattern never consults them.
                    self.invalid = true;
                    return;
                }
                at += 1;
                unit = pattern[at];
                last_any = false;
                Element::Match
            } else if unit == u16::from(b'%') {
                if last_any {
                    at += 1;
                    continue;
                }
                last_any = true;
                Element::Any
            } else if unit == u16::from(b'_') {
                Element::One
            } else {
                last_any = false;
                Element::Match
            };
            self.types.push(element);
            self.units.push(unit);
            at += 1;
        }
        for index in 0..self.types.len().saturating_sub(1) {
            if self.types[index] == Element::Any && self.types[index + 1] == Element::One {
                self.types[index] = Element::One;
                self.types[index + 1] = Element::Any;
            }
        }
    }

    /// `initBounds`: for a pattern starting with a literal unit, the
    /// literal prefix is the lower bound; with no wildcard at all it is
    /// both bounds; otherwise the upper bound is the prefix with its last
    /// unit raised by the first `i` in `1..2000` for which the result
    /// compares greater — `+1`, unless that unit is `U+FFFF`, whose every
    /// raise wraps to a smaller unit, leaving no upper bound.
    fn init_bounds(&mut self) {
        if self.invalid || self.types.first() != Some(&Element::Match) {
            return;
        }
        let literal = self
            .types
            .iter()
            .take_while(|element| **element == Element::Match)
            .count();
        let lower = self.units[..literal].to_vec();
        if literal == self.types.len() {
            self.upper_bound = Some(lower.clone());
            self.lower_bound = Some(lower);
            return;
        }
        let next = lower[lower.len() - 1];
        for raise in 1..2000_u16 {
            // `(char) (next + i)` wraps; `upper.compareTo(lower) > 0`
            // compares the last units, the prefixes being equal.
            let raised = next.wrapping_add(raise);
            if raised > next {
                let mut upper = lower.clone();
                *upper.last_mut().expect("the prefix is not empty") = raised;
                self.upper_bound = Some(upper);
                break;
            }
        }
        self.lower_bound = Some(lower);
    }

    /// `matches(value)`: never for an invalid pattern.
    ///
    /// Oak's `compareAt` backtracks recursively, one level per `ANY`: at an
    /// `ANY` it tries each later position whose unit equals the next
    /// element's, and fails when none succeeds. Since an `ANY` is only ever
    /// followed by a literal (the collapsing and swapping of
    /// [`init_pattern`](Self::init_pattern) leave no `ANY` before an `ANY`
    /// or a `ONE`), the elements between two `ANY`s have a fixed width, and
    /// a later `ANY` can absorb whatever an earlier one would have taken
    /// further: when the latest `ANY` has tried every position, no choice
    /// of an earlier one can succeed. So resuming only the latest `ANY`
    /// gives Oak's answer, without recursion and in `O(pattern × value)`.
    pub(crate) fn matches(&self, value: &[u16]) -> bool {
        if self.invalid {
            return false;
        }
        let types = &self.types;
        let units = &self.units;
        let mut element = 0;
        let mut at = 0;
        // The latest `ANY`: its index and the first position not yet tried.
        let mut resume: Option<(usize, usize)> = None;
        loop {
            let advanced = if element < types.len() {
                match types[element] {
                    Element::Match => {
                        if at < value.len() && units[element] == value[at] {
                            element += 1;
                            at += 1;
                            true
                        } else {
                            false
                        }
                    }
                    Element::One => {
                        if at < value.len() {
                            element += 1;
                            at += 1;
                            true
                        } else {
                            false
                        }
                    }
                    Element::Any => {
                        if element + 1 >= types.len() {
                            return true;
                        }
                        resume = Some((element, at));
                        false
                    }
                }
            } else if at == value.len() {
                return true;
            } else {
                false
            };
            if advanced {
                continue;
            }
            // Resume the latest `ANY` at the next position whose unit is
            // the element after it; the element is then checked again.
            let Some((any, from)) = resume else {
                return false;
            };
            let wanted = units[any + 1];
            let Some(found) = value[from.min(value.len())..]
                .iter()
                .position(|unit| *unit == wanted)
            else {
                return false;
            };
            element = any + 1;
            at = from + found;
            resume = Some((any, at + 1));
        }
    }

    /// `getLowerBound()`.
    pub(crate) fn lower_bound(&self) -> Option<&[u16]> {
        self.lower_bound.as_deref()
    }

    /// `getUpperBound()`.
    pub(crate) fn upper_bound(&self) -> Option<&[u16]> {
        self.upper_bound.as_deref()
    }

    /// `toString()`: the element units with escapes removed, or `None`
    /// (Java's `null`) for an invalid pattern.
    #[cfg(test)]
    pub(crate) fn pattern_text(&self) -> Option<&[u16]> {
        (!self.invalid).then_some(self.units.as_slice())
    }

    /// `invalidPattern`.
    #[cfg(test)]
    pub(crate) fn is_invalid(&self) -> bool {
        self.invalid
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn like(pattern: &str) -> LikePattern {
        LikePattern::new(&units(pattern))
    }

    fn matches(pattern: &str, value: &str) -> bool {
        like(pattern).matches(&units(value))
    }

    /// Oak's recursive `compareAt`, transcribed, as the reference the
    /// iterative matcher is checked against.
    fn oak_compare_at(like: &LikePattern, s: &[u16], mut pi: usize, mut si: usize) -> bool {
        while pi < like.types.len() {
            match like.types[pi] {
                Element::Match => {
                    if si >= s.len() || like.units[pi] != s[si] {
                        return false;
                    }
                    si += 1;
                }
                Element::One => {
                    if si >= s.len() {
                        return false;
                    }
                    si += 1;
                }
                Element::Any => {
                    pi += 1;
                    if pi >= like.types.len() {
                        return true;
                    }
                    while si < s.len() {
                        if like.units[pi] == s[si] && oak_compare_at(like, s, pi, si) {
                            return true;
                        }
                        si += 1;
                    }
                    return false;
                }
            }
            pi += 1;
        }
        si == s.len()
    }

    #[test]
    fn wildcards_match_as_oak_matches_them() {
        // `%_` is `_%`; in `%_%` the second `%` collapses into the first.
        let cases = [
            ("abc", "abc", true),
            ("abc", "abcd", false),
            ("abc", "ABC", false),
            ("a%", "a", true),
            ("a%", "abc", true),
            ("%c", "abc", true),
            ("%c", "abcd", false),
            ("a_c", "abc", true),
            ("a_c", "ac", false),
            ("%", "", true),
            ("", "", true),
            ("", "a", false),
            ("%b%", "abc", true),
            ("a%b%c", "aXbYbZc", true),
            ("a%b%c", "aXcYb", false),
            ("%_", "a", true),
            ("%_", "", false),
            ("%_%", "a", true),
            ("%_%", "", false),
            ("%%%x", "abx", true),
            ("a%%_b", "aXb", true),
            ("a%%_b", "ab", false),
        ];
        for (pattern, value, expected) in cases {
            assert_eq!(
                matches(pattern, value),
                expected,
                "{pattern:?} on {value:?}"
            );
        }
    }

    #[test]
    fn escapes_make_wildcards_literal() {
        assert!(matches("a\\%", "a%"));
        assert!(!matches("a\\%", "ab"));
        assert!(matches("\\_x", "_x"));
        assert!(!matches("\\_x", "ax"));
        assert!(matches("a\\\\b", "a\\b"));
        // An escaped `%` resets the collapsing run.
        assert!(matches("%\\%%", "x%y"));
    }

    #[test]
    fn a_trailing_backslash_makes_the_pattern_invalid() {
        let pattern = like("abc\\");
        assert!(pattern.is_invalid());
        assert!(!pattern.matches(&units("abc\\")));
        assert!(!pattern.matches(&units("abc")));
        assert_eq!(pattern.lower_bound(), None);
        assert_eq!(pattern.upper_bound(), None);
        assert_eq!(pattern.pattern_text(), None);
    }

    #[test]
    fn bounds_follow_the_literal_prefix() {
        let exact = like("abc");
        assert_eq!(exact.lower_bound(), Some(units("abc").as_slice()));
        assert_eq!(exact.upper_bound(), Some(units("abc").as_slice()));

        let prefix = like("ab%");
        assert_eq!(prefix.lower_bound(), Some(units("ab").as_slice()));
        assert_eq!(prefix.upper_bound(), Some(units("ac").as_slice()));

        let escaped = like("a\\%b_");
        assert_eq!(escaped.lower_bound(), Some(units("a%b").as_slice()));
        assert_eq!(escaped.upper_bound(), Some(units("a%c").as_slice()));

        for pattern in ["%a", "_a", "", "%"] {
            let none = like(pattern);
            assert_eq!(none.lower_bound(), None, "{pattern}");
            assert_eq!(none.upper_bound(), None, "{pattern}");
        }

        // The last unit U+FFFF wraps for every raise: no upper bound.
        let top = LikePattern::new(&[u16::from(b'a'), 0xFFFF, u16::from(b'%')]);
        assert_eq!(
            top.lower_bound(),
            Some([u16::from(b'a'), 0xFFFF].as_slice())
        );
        assert_eq!(top.upper_bound(), None);

        // U+D7FF + 1 is a lone high surrogate, kept as Java keeps it.
        let surrogate = LikePattern::new(&[0xD7FF, u16::from(b'%')]);
        assert_eq!(surrogate.upper_bound(), Some([0xD800].as_slice()));
    }

    #[test]
    fn the_text_keeps_the_units_and_drops_the_escapes() {
        assert_eq!(
            like("a\\%b%%_").pattern_text(),
            Some(units("a%b%_").as_slice())
        );
    }

    #[test]
    fn matching_works_on_utf16_units() {
        // `_` is one UTF-16 unit, so an astral character needs two.
        assert!(!matches("_", "\u{1F600}"));
        assert!(matches("__", "\u{1F600}"));
        assert!(matches("%\u{1F600}", "x\u{1F600}"));
    }

    #[test]
    fn the_iterative_matcher_agrees_with_oaks_recursion() {
        // Every pattern and value over a small alphabet, up to the lengths
        // that exercise every interaction of `%`, `_`, `\` and literals.
        let pattern_alphabet = ['a', 'b', '%', '_', '\\'];
        let value_alphabet = ['a', 'b', '%', '_'];
        let patterns = strings(&pattern_alphabet, 5);
        let values = strings(&value_alphabet, 5);
        for pattern in &patterns {
            let compiled = LikePattern::new(pattern);
            for value in &values {
                let expected = !compiled.invalid && oak_compare_at(&compiled, value, 0, 0);
                assert_eq!(
                    compiled.matches(value),
                    expected,
                    "{:?} on {:?}",
                    String::from_utf16_lossy(pattern),
                    String::from_utf16_lossy(value)
                );
            }
        }
    }

    /// Every string over `alphabet` of length at most `max`.
    fn strings(alphabet: &[char], max: usize) -> Vec<Vec<u16>> {
        let mut all = vec![Vec::new()];
        let mut layer = vec![Vec::new()];
        for _ in 0..max {
            let mut next = Vec::new();
            for prefix in &layer {
                for letter in alphabet {
                    let mut extended: Vec<u16> = prefix.clone();
                    extended.push(*letter as u16);
                    next.push(extended);
                }
            }
            all.extend(next.iter().cloned());
            layer = next;
        }
        all
    }

    #[test]
    fn a_long_pattern_is_not_recursive_or_exponential() {
        let pattern: Vec<u16> = "%a".repeat(5_000).encode_utf16().collect();
        let value: Vec<u16> = "a".repeat(4_999).encode_utf16().collect();
        assert!(!LikePattern::new(&pattern).matches(&value));
        let value: Vec<u16> = "a".repeat(5_000).encode_utf16().collect();
        assert!(LikePattern::new(&pattern).matches(&value));
    }
}
