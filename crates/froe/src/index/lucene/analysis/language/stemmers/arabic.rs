//! `ar/ArabicStemmer`: light stemming after Larkey, Ballesteros and
//! Connell — one prefix off the front, then suffixes off the back.

use super::buffer::{delete_n, ends_with};

/// The prefixes in the order they are tried: `ال`, `وال`, `بال`, `كال`,
/// `فال`, `لل`, `و`. The first that fits is removed, and only it.
const PREFIXES: [&str; 7] = [
    "\u{627}\u{644}",
    "\u{648}\u{627}\u{644}",
    "\u{628}\u{627}\u{644}",
    "\u{643}\u{627}\u{644}",
    "\u{641}\u{627}\u{644}",
    "\u{644}\u{644}",
    "\u{648}",
];

/// The suffixes in the order they are tried; **every** one that fits is
/// removed in turn, so `يه` and then `ه` may both go.
const SUFFIXES: [&str; 10] = [
    "\u{647}\u{627}",
    "\u{627}\u{646}",
    "\u{627}\u{62a}",
    "\u{648}\u{646}",
    "\u{64a}\u{646}",
    "\u{64a}\u{647}",
    "\u{64a}\u{629}",
    "\u{647}",
    "\u{629}",
    "\u{64a}",
];

/// `ArabicStemmer.stem`.
pub(super) fn stem(s: &mut [u16], len: usize) -> usize {
    let len = stem_prefix(s, len);
    stem_suffix(s, len)
}

fn stem_prefix(s: &mut [u16], len: usize) -> usize {
    for prefix in PREFIXES {
        let prefix_length = prefix.chars().count();
        // `wa-` alone needs a word of four; the others leave two behind.
        let long_enough = if prefix_length == 1 {
            len >= 4
        } else {
            len >= prefix_length + 2
        };
        if long_enough && s[..prefix_length].iter().copied().eq(prefix.encode_utf16()) {
            return delete_n(s, 0, len, prefix_length);
        }
    }
    len
}

fn stem_suffix(s: &mut [u16], mut len: usize) -> usize {
    for suffix in SUFFIXES {
        let suffix_length = suffix.chars().count();
        if len >= suffix_length + 2 && ends_with(s, len, suffix) {
            len -= suffix_length;
        }
    }
    len
}
