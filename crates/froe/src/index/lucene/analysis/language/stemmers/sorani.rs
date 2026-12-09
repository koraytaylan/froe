//! `ckb/SoraniStemmer`: postpositions and possessives, then the first
//! matching number/definiteness ending.

use super::buffer::{ends_with, ends_with_any};

/// The closing endings, in order: (minimum length exceeded, suffix, units
/// removed). The first match ends stemming. `ایە` and `ەیە` remove only
/// two of their three units.
const ENDINGS: [(usize, &str, usize); 18] = [
    (6, "ێکی", 3),
    (7, "یەکی", 4),
    (5, "ێک", 2),
    (6, "یەک", 3),
    (6, "ەکە", 3),
    (5, "کە", 2),
    (7, "ەکان", 4),
    (6, "کان", 3),
    (7, "یانی", 4),
    (6, "انی", 3),
    (6, "یان", 3),
    (5, "ان", 2),
    (7, "یانە", 4),
    (6, "انە", 3),
    (5, "ایە", 2),
    (5, "ەیە", 2),
    (4, "ە", 1),
    (4, "ی", 1),
];

/// `SoraniStemmer.stem`.
pub(super) fn stem(s: &[u16], mut len: usize) -> usize {
    // Postposition.
    if len > 5 && ends_with(s, len, "دا") {
        len -= 2;
    } else if len > 4 && ends_with(s, len, "نا") {
        len -= 1;
    } else if len > 6 && ends_with(s, len, "ەوە") {
        len -= 3;
    }
    // Possessive pronoun.
    if len > 6 && ends_with_any(s, len, &["مان", "یان", "تان"]) {
        len -= 3;
    }
    for (minimum, suffix, removed) in ENDINGS {
        if len > minimum && ends_with(s, len, suffix) {
            return len - removed;
        }
    }
    len
}
