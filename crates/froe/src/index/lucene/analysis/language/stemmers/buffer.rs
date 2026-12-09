//! The term buffer the stemmers work on, and `StemmerUtil`.
//!
//! Lucene's algorithmic stemmers rewrite a `char[]` in place and return
//! its new logical length. The characters past that length are not
//! cleared, and several stemmers rely on it — the Greek stemmer "adds
//! back" a suffix it had cut off by growing the length again, the Latvian
//! one reads the character it has just removed. So the stemmers here take
//! the buffer and its length, exactly that contract, and the filter
//! truncates once at the end.

/// A UTF-16 unit as a `char` for matching, or U+FFFF for a surrogate —
/// a value no stemmer's table names.
pub(super) fn unit_char(unit: u16) -> char {
    char::from_u32(u32::from(unit)).unwrap_or('\u{ffff}')
}

/// A BMP character as the unit Java stores.
pub(super) const fn unit(character: char) -> u16 {
    character as u16
}

/// `StemmerUtil.endsWith(s, len, suffix)`: whether the first `len` units
/// end with the suffix.
pub(super) fn ends_with(s: &[u16], len: usize, suffix: &str) -> bool {
    let suffix_length = suffix.encode_utf16().count();
    suffix_length <= len
        && s[len - suffix_length..len]
            .iter()
            .copied()
            .eq(suffix.encode_utf16())
}

/// `StemmerUtil.endsWith(s, len, char[])`.
pub(super) fn ends_with_units(s: &[u16], len: usize, suffix: &[u16]) -> bool {
    suffix.len() <= len && s[len - suffix.len()..len] == *suffix
}

/// Whether any of the suffixes ends the first `len` units.
pub(super) fn ends_with_any(s: &[u16], len: usize, suffixes: &[&str]) -> bool {
    suffixes.iter().any(|suffix| ends_with(s, len, suffix))
}

/// `StemmerUtil.startsWith(s, len, prefix)`.
pub(super) fn starts_with(s: &[u16], len: usize, prefix: &str) -> bool {
    let prefix_length = prefix.encode_utf16().count();
    prefix_length <= len && s[..prefix_length].iter().copied().eq(prefix.encode_utf16())
}

/// `StemmerUtil.delete(s, pos, len)`: removes one unit, shifting the rest
/// of the logical length left.
pub(super) fn delete(s: &mut [u16], position: usize, len: usize) -> usize {
    delete_n(s, position, len, 1)
}

/// `StemmerUtil.deleteN(s, pos, len, nChars)`.
pub(super) fn delete_n(s: &mut [u16], position: usize, len: usize, count: usize) -> usize {
    s.copy_within(position + count..len, position);
    len - count
}

/// Replaces each unit of the first `len` through `fold`, leaving units it
/// answers `None` for — the accent-folding loops every light stemmer
/// opens or closes with.
pub(super) fn fold(s: &mut [u16], len: usize, fold: impl Fn(char) -> Option<char>) {
    for slot in &mut s[..len] {
        if let Some(folded) = fold(unit_char(*slot)) {
            *slot = unit(folded);
        }
    }
}

/// UTF-16 of a string, for building terms and tables.
#[cfg(test)]
pub(super) fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

#[cfg(test)]
mod tests {
    use super::{delete_n, ends_with, starts_with, units};

    #[test]
    fn suffix_tests_see_only_the_logical_length() {
        let word = units("häuserxx");
        assert!(ends_with(&word, 6, "ser"));
        assert!(!ends_with(&word, 6, "xx"));
        assert!(!ends_with(&word, 2, "äus"));
        assert!(starts_with(&word, 3, "hä"));
        assert!(!starts_with(&word, 1, "hä"));
    }

    #[test]
    fn delete_n_shifts_within_the_length_only() {
        let mut word = units("abcdef");
        assert_eq!(delete_n(&mut word, 1, 4, 2), 2);
        assert_eq!(word, units("adcdef"));
    }
}
