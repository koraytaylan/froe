//! `cz/CzechStemmer`: Dolamic and Savoy's light stemmer — case endings,
//! possessives, then a consonant normalization.

use super::buffer::{ends_with, ends_with_any, unit, unit_char};

/// `CzechStemmer.stem`.
pub(super) fn stem(s: &mut [u16], len: usize) -> usize {
    let mut len = remove_case(s, len);
    len = remove_possessives(s, len);
    if len > 0 {
        len = normalize(s, len);
    }
    len
}

const CASE_FOUR: [&str; 3] = ["ětem", "etem", "atům"];

const CASE_THREE: [&str; 25] = [
    "ech", "ich", "ích", "ého", "ěmi", "emi", "ému", "ěte", "ete", "ěti", "eti", "ího", "iho",
    "ími", "ímu", "imu", "ách", "ata", "aty", "ých", "ama", "ami", "ové", "ovi", "ými",
];

const CASE_TWO: [&str; 12] = [
    "em", "es", "ém", "ím", "ům", "at", "ám", "os", "us", "ým", "mi", "ou",
];

fn remove_case(s: &[u16], len: usize) -> usize {
    if len > 7 && ends_with(s, len, "atech") {
        return len - 5;
    }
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
            'a' | 'e' | 'i' | 'o' | 'u' | 'ů' | 'y' | 'á' | 'é' | 'í' | 'ý' | 'ě'
        )
    {
        return len - 1;
    }
    len
}

fn remove_possessives(s: &[u16], len: usize) -> usize {
    if len > 5 && ends_with_any(s, len, &["ov", "in", "ův"]) {
        return len - 2;
    }
    len
}

fn normalize(s: &mut [u16], len: usize) -> usize {
    if ends_with(s, len, "čt") {
        s[len - 2] = unit('c');
        s[len - 1] = unit('k');
        return len;
    }
    if ends_with(s, len, "št") {
        s[len - 2] = unit('s');
        s[len - 1] = unit('k');
        return len;
    }
    match unit_char(s[len - 1]) {
        'c' | 'č' => {
            s[len - 1] = unit('k');
            return len;
        }
        'z' | 'ž' => {
            s[len - 1] = unit('h');
            return len;
        }
        _ => {}
    }
    if len > 1 && s[len - 2] == unit('e') {
        s[len - 2] = s[len - 1];
        return len - 1;
    }
    if len > 2 && s[len - 2] == unit('ů') {
        s[len - 2] = unit('o');
    }
    len
}
