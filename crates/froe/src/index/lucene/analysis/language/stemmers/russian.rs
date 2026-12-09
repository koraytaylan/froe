//! `ru/RussianLightStemmer`: Savoy's light stemmer — case endings, then
//! a soft sign, `и` or doubled `н`.

use super::buffer::{ends_with_any, unit, unit_char};

const CASE_FOUR: [&str; 2] = ["иями", "оями"];

const CASE_THREE: [&str; 15] = [
    "иям", "иях", "оях", "ями", "оям", "оьв", "ами", "его", "ему", "ери", "ими", "ого", "ому",
    "ыми", "оев",
];

const CASE_TWO: [&str; 30] = [
    "ая", "яя", "ях", "юю", "ах", "ею", "их", "ия", "ию", "ьв", "ою", "ую", "ям", "ых", "ея", "ам",
    "ем", "ей", "ём", "ев", "ий", "им", "ое", "ой", "ом", "ов", "ые", "ый", "ым", "ми",
];

/// `RussianLightStemmer.stem`.
pub(super) fn stem(s: &[u16], len: usize) -> usize {
    let len = remove_case(s, len);
    normalize(s, len)
}

fn normalize(s: &[u16], len: usize) -> usize {
    if len > 3 {
        match unit_char(s[len - 1]) {
            'ь' | 'и' => return len - 1,
            'н' if s[len - 2] == unit('н') => return len - 1,
            _ => {}
        }
    }
    len
}

fn remove_case(s: &[u16], len: usize) -> usize {
    if len > 6 && ends_with_any(s, len, &CASE_FOUR) {
        return len - 4;
    }
    if len > 5 && ends_with_any(s, len, &CASE_THREE) {
        return len - 3;
    }
    if len > 4 && ends_with_any(s, len, &CASE_TWO) {
        return len - 2;
    }
    if len > 3
        && matches!(
            unit_char(s[len - 1]),
            'а' | 'е' | 'и' | 'о' | 'у' | 'й' | 'ы' | 'я' | 'ь'
        )
    {
        return len - 1;
    }
    len
}
