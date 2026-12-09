//! Savoy's light stemmers for Spanish, Italian and Portuguese:
//! `es/SpanishLightStemmer`, `it/ItalianLightStemmer`,
//! `pt/PortugueseLightStemmer`.

use super::buffer::{ends_with, ends_with_any, fold, unit, unit_char};

/// The accents Spanish and Italian fold away, five vowels each.
fn fold_vowels(character: char) -> Option<char> {
    match character {
        'à' | 'á' | 'â' | 'ä' => Some('a'),
        'ò' | 'ó' | 'ô' | 'ö' => Some('o'),
        'è' | 'é' | 'ê' | 'ë' => Some('e'),
        'ù' | 'ú' | 'û' | 'ü' => Some('u'),
        'ì' | 'í' | 'î' | 'ï' => Some('i'),
        _ => None,
    }
}

fn at(s: &[u16], index: usize, character: char) -> bool {
    s[index] == unit(character)
}

/// `SpanishLightStemmer.stem`.
pub(super) fn spanish(s: &mut [u16], len: usize) -> usize {
    if len < 5 {
        return len;
    }
    fold(s, len, fold_vowels);
    match unit_char(s[len - 1]) {
        'o' | 'a' | 'e' => len - 1,
        's' => {
            if at(s, len - 2, 'e') && at(s, len - 3, 's') && at(s, len - 4, 'e') {
                return len - 2;
            }
            if at(s, len - 2, 'e') && at(s, len - 3, 'c') {
                s[len - 3] = unit('z');
                return len - 2;
            }
            if matches!(unit_char(s[len - 2]), 'o' | 'a' | 'e') {
                return len - 2;
            }
            len
        }
        _ => len,
    }
}

/// `ItalianLightStemmer.stem`.
pub(super) fn italian(s: &mut [u16], len: usize) -> usize {
    if len < 6 {
        return len;
    }
    fold(s, len, fold_vowels);
    let before = unit_char(s[len - 2]);
    let two = match unit_char(s[len - 1]) {
        'e' | 'i' => before == 'i' || before == 'h',
        'a' | 'o' => before == 'i',
        _ => return len,
    };
    if two { len - 2 } else { len - 1 }
}

/// `PortugueseLightStemmer.stem`.
pub(super) fn portuguese(s: &mut [u16], len: usize) -> usize {
    if len < 4 {
        return len;
    }
    let mut len = portuguese_suffix(s, len);
    if len > 3 && at(s, len - 1, 'a') {
        len = portuguese_feminine(s, len);
    }
    if len > 4 && matches!(unit_char(s[len - 1]), 'e' | 'a' | 'o') {
        len -= 1;
    }
    fold(s, len, |character| match character {
        'à' | 'á' | 'â' | 'ä' | 'ã' => Some('a'),
        'ò' | 'ó' | 'ô' | 'ö' | 'õ' => Some('o'),
        'è' | 'é' | 'ê' | 'ë' => Some('e'),
        'ù' | 'ú' | 'û' | 'ü' => Some('u'),
        'ì' | 'í' | 'î' | 'ï' => Some('i'),
        'ç' => Some('c'),
        _ => None,
    });
    len
}

fn portuguese_suffix(s: &mut [u16], len: usize) -> usize {
    if len > 4 && ends_with(s, len, "es") && matches!(unit_char(s[len - 3]), 'r' | 's' | 'l' | 'z')
    {
        return len - 2;
    }
    if len > 3 && ends_with(s, len, "ns") {
        s[len - 2] = unit('m');
        return len - 1;
    }
    if len > 4 && (ends_with(s, len, "eis") || ends_with(s, len, "éis")) {
        s[len - 3] = unit('e');
        s[len - 2] = unit('l');
        return len - 1;
    }
    if len > 4 && ends_with(s, len, "ais") {
        s[len - 2] = unit('l');
        return len - 1;
    }
    if len > 4 && ends_with(s, len, "óis") {
        s[len - 3] = unit('o');
        s[len - 2] = unit('l');
        return len - 1;
    }
    if len > 4 && ends_with(s, len, "is") {
        s[len - 1] = unit('l');
        return len;
    }
    if len > 3 && (ends_with(s, len, "ões") || ends_with(s, len, "ães")) {
        s[len - 3] = unit('ã');
        s[len - 2] = unit('o');
        return len - 1;
    }
    if len > 6 && ends_with(s, len, "mente") {
        return len - 5;
    }
    if len > 3 && at(s, len - 1, 's') {
        return len - 1;
    }
    len
}

fn portuguese_feminine(s: &mut [u16], len: usize) -> usize {
    if len > 7 && ends_with_any(s, len, &["inha", "iaca", "eira"]) {
        s[len - 1] = unit('o');
        return len;
    }
    if len <= 6 {
        return len;
    }
    if ends_with_any(s, len, &["osa", "ica", "ida", "ada", "iva", "ama"]) {
        s[len - 1] = unit('o');
        return len;
    }
    if ends_with(s, len, "ona") {
        s[len - 3] = unit('ã');
        s[len - 2] = unit('o');
        return len - 1;
    }
    if ends_with(s, len, "ora") {
        return len - 1;
    }
    if ends_with(s, len, "esa") {
        s[len - 3] = unit('ê');
        return len - 1;
    }
    if ends_with(s, len, "na") {
        s[len - 1] = unit('o');
    }
    len
}
