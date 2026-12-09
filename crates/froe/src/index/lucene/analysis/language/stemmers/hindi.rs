//! `hi/HindiStemmer`: Ramanathan and Rao's lightweight stemmer — the
//! longest listed suffix group that fits, removed once.

use super::buffer::ends_with_any;

/// Suffix groups by length, each with the length a word must exceed.
const GROUPS: [(usize, &[&str]); 5] = [
    (6, &["ाएंगी", "ाएंगे", "ाऊंगी", "ाऊंगा", "ाइयाँ", "ाइयों", "ाइयां"]),
    (
        5,
        &[
            "ाएगी",
            "ाएगा",
            "ाओगी",
            "ाओगे",
            "एंगी",
            "ेंगी",
            "एंगे",
            "ेंगे",
            "ूंगी",
            "ूंगा",
            "ातीं",
            "नाओं",
            "नाएं",
            "ताओं",
            "ताएं",
            "ियाँ",
            "ियों",
            "ियां",
        ],
    ),
    (
        4,
        &[
            "ाकर",
            "ाइए",
            "ाईं",
            "ाया",
            "ेगी",
            "ेगा",
            "ोगी",
            "ोगे",
            "ाने",
            "ाना",
            "ाते",
            "ाती",
            "ाता",
            "तीं",
            "ाओं",
            "ाएं",
            "ुओं",
            "ुएं",
            "ुआं",
        ],
    ),
    (
        3,
        &[
            "कर", "ाओ", "िए", "ाई", "ाए", "ने", "नी", "ना", "ते", "ीं", "ती", "ता", "ाँ", "ां", "ों", "ें",
        ],
    ),
    (2, &["ो", "े", "ू", "ु", "ी", "ि", "ा"]),
];

/// `HindiStemmer.stem`.
pub(super) fn stem(s: &[u16], len: usize) -> usize {
    for (minimum, suffixes) in GROUPS {
        if len > minimum && ends_with_any(s, len, suffixes) {
            // Each group's suffixes are as long as its minimum less one.
            return len - (minimum - 1);
        }
    }
    len
}
