//! `lv/LatvianStemmer`: Kreslins' light stemmer — the first affix whose
//! vowel count the word exceeds comes off, and some affixes then undo the
//! consonant palatalization they caused.

use super::buffer::{ends_with, unit, unit_char};

/// (suffix, vowels in it, whether removing it fires the palatalization
/// rules), in the order tried.
const AFFIXES: [(&str, usize, bool); 38] = [
    ("ajiem", 3, false),
    ("ajai", 3, false),
    ("ajam", 2, false),
    ("ajām", 2, false),
    ("ajos", 2, false),
    ("ajās", 2, false),
    ("iem", 2, true),
    ("ajā", 2, false),
    ("ais", 2, false),
    ("ai", 2, false),
    ("ei", 2, false),
    ("ām", 1, false),
    ("am", 1, false),
    ("ēm", 1, false),
    ("īm", 1, false),
    ("im", 1, false),
    ("um", 1, false),
    ("us", 1, true),
    ("as", 1, false),
    ("ās", 1, false),
    ("es", 1, false),
    ("os", 1, true),
    ("ij", 1, false),
    ("īs", 1, false),
    ("ēs", 1, false),
    ("is", 1, false),
    ("ie", 1, false),
    ("u", 1, true),
    ("a", 1, true),
    ("i", 1, true),
    ("e", 1, false),
    ("ā", 1, false),
    ("ē", 1, false),
    ("ī", 1, false),
    ("ū", 1, false),
    ("o", 1, false),
    ("s", 0, false),
    ("š", 0, false),
];

/// `LatvianStemmer.stem`.
pub(super) fn stem(s: &mut [u16], len: usize) -> usize {
    let vowels = s[..len]
        .iter()
        .filter(|&&unit| {
            matches!(
                unit_char(unit),
                'a' | 'e' | 'i' | 'o' | 'u' | 'ā' | 'ī' | 'ē' | 'ū'
            )
        })
        .count();
    for (affix, affix_vowels, palatalizes) in AFFIXES {
        let affix_length = affix.chars().count();
        if vowels > affix_vowels && len >= affix_length + 3 && ends_with(s, len, affix) {
            let len = len - affix_length;
            return if palatalizes {
                unpalatalize(s, len)
            } else {
                len
            };
        }
    }
    len
}

/// Two-letter endings rewritten in place: (ending, replacement).
const PAIRS: [(&str, [char; 2]); 6] = [
    ("šņ", ['s', 'n']),
    ("žņ", ['z', 'n']),
    ("šļ", ['s', 'l']),
    ("žļ", ['z', 'l']),
    ("ļņ", ['l', 'n']),
    ("ļļ", ['l', 'l']),
];

fn unpalatalize(s: &mut [u16], len: usize) -> usize {
    // The removed character is still there: only after `-u` (genitive
    // plural) do these two apply.
    if s[len] == unit('u') {
        if ends_with(s, len, "kš") {
            s[len - 1] = unit('s');
            s[len] = unit('t');
            return len + 1;
        }
        if ends_with(s, len, "ņņ") {
            s[len - 2] = unit('n');
            s[len - 1] = unit('n');
            return len;
        }
    }
    if ["pj", "bj", "mj", "vj"]
        .iter()
        .any(|ending| ends_with(s, len, ending))
    {
        return len - 1;
    }
    for (ending, [first, second]) in PAIRS {
        if ends_with(s, len, ending) {
            s[len - 2] = unit(first);
            s[len - 1] = unit(second);
            return len;
        }
    }
    let last = match unit_char(s[len - 1]) {
        'č' => 'c',
        'ļ' => 'l',
        'ņ' => 'n',
        _ => return len,
    };
    s[len - 1] = unit(last);
    len
}
