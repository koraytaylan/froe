//! `hu/HungarianLightStemmer`: Savoy's light stemmer — accents, case,
//! possessive, plural, then a final vowel.

use super::buffer::{ends_with_any, fold, unit_char};

fn is_vowel(unit: u16) -> bool {
    matches!(unit_char(unit), 'a' | 'e' | 'i' | 'o' | 'u' | 'y')
}

/// `HungarianLightStemmer.stem`.
pub(super) fn stem(s: &mut [u16], len: usize) -> usize {
    fold(s, len, |character| match character {
        'á' => Some('a'),
        'ë' | 'é' => Some('e'),
        'í' => Some('i'),
        'ó' | 'ő' | 'õ' | 'ö' => Some('o'),
        'ú' | 'ű' | 'ũ' | 'û' | 'ü' => Some('u'),
        _ => None,
    });
    let mut len = remove_case(s, len);
    len = remove_possessive(s, len);
    len = remove_plural(s, len);
    normalize(s, len)
}

const CASE_THREE: [&str; 14] = [
    "nak", "nek", "val", "vel", "ert", "rol", "ban", "ben", "bol", "nal", "nel", "hoz", "hez",
    "tol",
];

const CASE_TWO: [&str; 11] = [
    "at", "et", "ot", "va", "ve", "ra", "re", "ba", "be", "ul", "ig",
];

fn remove_case(s: &[u16], len: usize) -> usize {
    if len > 6 && ends_with_any(s, len, &["kent"]) {
        return len - 4;
    }
    if len > 5 {
        if ends_with_any(s, len, &CASE_THREE) {
            return len - 3;
        }
        if ends_with_any(s, len, &["al", "el"]) && !is_vowel(s[len - 3]) && s[len - 3] == s[len - 4]
        {
            return len - 3;
        }
    }
    if len > 4 {
        if ends_with_any(s, len, &CASE_TWO) {
            return len - 2;
        }
        if ends_with_any(s, len, &["on", "en"]) && !is_vowel(s[len - 3]) {
            return len - 2;
        }
        match unit_char(s[len - 1]) {
            't' | 'n' => return len - 1,
            'a' | 'e' if s[len - 2] == s[len - 3] && !is_vowel(s[len - 2]) => return len - 2,
            _ => {}
        }
    }
    len
}

fn remove_possessive(s: &[u16], len: usize) -> usize {
    if len > 6 {
        if !is_vowel(s[len - 5]) && ends_with_any(s, len, &["atok", "otok", "etek"]) {
            return len - 4;
        }
        if ends_with_any(s, len, &["itek", "itok"]) {
            return len - 4;
        }
    }
    if len > 5 {
        if !is_vowel(s[len - 4]) && ends_with_any(s, len, &["unk", "tok", "tek"]) {
            return len - 3;
        }
        if is_vowel(s[len - 4]) && ends_with_any(s, len, &["juk"]) {
            return len - 3;
        }
        if ends_with_any(s, len, &["ink"]) {
            return len - 3;
        }
    }
    if len > 4 {
        if !is_vowel(s[len - 3])
            && ends_with_any(s, len, &["am", "em", "om", "ad", "ed", "od", "uk"])
        {
            return len - 2;
        }
        if is_vowel(s[len - 3]) && ends_with_any(s, len, &["nk", "ja", "je"]) {
            return len - 2;
        }
        if ends_with_any(s, len, &["im", "id", "ik"]) {
            return len - 2;
        }
    }
    if len > 3 {
        let previous_is_vowel = is_vowel(s[len - 2]);
        match unit_char(s[len - 1]) {
            'a' | 'e' if !previous_is_vowel => return len - 1,
            'm' | 'd' if previous_is_vowel => return len - 1,
            'i' => return len - 1,
            _ => {}
        }
    }
    len
}

fn remove_plural(s: &[u16], len: usize) -> usize {
    if len > 3 && s[len - 1] == u16::from(b'k') {
        return match unit_char(s[len - 2]) {
            'a' | 'o' | 'e' if len > 4 => len - 2,
            _ => len - 1,
        };
    }
    len
}

fn normalize(s: &[u16], len: usize) -> usize {
    if len > 3 && matches!(unit_char(s[len - 1]), 'a' | 'e' | 'i' | 'o') {
        return len - 1;
    }
    len
}
