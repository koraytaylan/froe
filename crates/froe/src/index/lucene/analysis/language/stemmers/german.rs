//! `de/GermanLightStemmer` and `de/GermanMinimalStemmer`, Savoy's light
//! and plural-only German stemmers.

use super::buffer::{fold, unit, unit_char};

/// `GermanLightStemmer.stem`: accents folded over the whole word, then
/// two suffix steps.
pub(super) fn light(s: &mut [u16], len: usize) -> usize {
    fold(s, len, |character| match character {
        'ä' | 'à' | 'á' | 'â' => Some('a'),
        'ö' | 'ò' | 'ó' | 'ô' => Some('o'),
        'ï' | 'ì' | 'í' | 'î' => Some('i'),
        'ü' | 'ù' | 'ú' | 'û' => Some('u'),
        _ => None,
    });
    let len = light_step1(s, len);
    light_step2(s, len)
}

/// The consonants an `-s` or `-st` may follow.
fn st_ending(unit: u16) -> bool {
    matches!(
        unit_char(unit),
        'b' | 'd' | 'f' | 'g' | 'h' | 'k' | 'l' | 'm' | 'n' | 't'
    )
}

fn at(s: &[u16], index: usize, character: char) -> bool {
    s[index] == unit(character)
}

fn light_step1(s: &[u16], len: usize) -> usize {
    if len > 5 && at(s, len - 3, 'e') && at(s, len - 2, 'r') && at(s, len - 1, 'n') {
        return len - 3;
    }
    if len > 4 && at(s, len - 2, 'e') && matches!(unit_char(s[len - 1]), 'm' | 'n' | 'r' | 's') {
        return len - 2;
    }
    if len > 3 && at(s, len - 1, 'e') {
        return len - 1;
    }
    if len > 3 && at(s, len - 1, 's') && st_ending(s[len - 2]) {
        return len - 1;
    }
    len
}

fn light_step2(s: &[u16], len: usize) -> usize {
    if len > 5 && at(s, len - 3, 'e') && at(s, len - 2, 's') && at(s, len - 1, 't') {
        return len - 3;
    }
    if len > 4 && at(s, len - 2, 'e') && (at(s, len - 1, 'r') || at(s, len - 1, 'n')) {
        return len - 2;
    }
    if len > 4 && at(s, len - 2, 's') && at(s, len - 1, 't') && st_ending(s[len - 3]) {
        return len - 2;
    }
    len
}

/// `GermanMinimalStemmer.stem`: plurals only, and nothing at all below
/// five units — not even the umlaut folding.
pub(super) fn minimal(s: &mut [u16], len: usize) -> usize {
    if len < 5 {
        return len;
    }
    fold(s, len, |character| match character {
        'ä' => Some('a'),
        'ö' => Some('o'),
        'ü' => Some('u'),
        _ => None,
    });
    if len > 6 && at(s, len - 3, 'n') && at(s, len - 2, 'e') && at(s, len - 1, 'n') {
        return len - 3;
    }
    if len > 5 {
        let removes_two = match unit_char(s[len - 1]) {
            'n' | 's' | 'r' => at(s, len - 2, 'e'),
            'e' => at(s, len - 2, 's'),
            _ => false,
        };
        if removes_two {
            return len - 2;
        }
    }
    if matches!(unit_char(s[len - 1]), 'n' | 'e' | 's' | 'r') {
        return len - 1;
    }
    len
}
