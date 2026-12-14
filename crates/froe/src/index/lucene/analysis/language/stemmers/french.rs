//! `fr/FrenchLightStemmer` and `fr/FrenchMinimalStemmer`, Savoy's light
//! and plural-only French stemmers.
//!
//! The light stemmer's normalization collapses doubled letters, and asks
//! `Character.isLetter(char)` — the running JVM's — whether a unit is one.

use super::buffer::{ends_with, fold, unit};
use super::jdk_text::is_letter;

fn at(s: &[u16], index: usize, character: char) -> bool {
    s[index] == unit(character)
}

/// Writes characters over the end of the logical length: `tail[i]` lands
/// on `s[len - tail.len() + i]`.
fn write_tail(s: &mut [u16], len: usize, tail: &str) {
    let tail: Vec<u16> = tail.encode_utf16().collect();
    s[len - tail.len()..len].copy_from_slice(&tail);
}

/// `FrenchLightStemmer.stem`.
pub(super) fn light(s: &mut [u16], mut len: usize) -> usize {
    if len > 5 && at(s, len - 1, 'x') {
        if at(s, len - 3, 'a') && at(s, len - 2, 'u') && !at(s, len - 4, 'e') {
            s[len - 2] = unit('l');
        }
        len -= 1;
    }
    if len > 3 && at(s, len - 1, 'x') {
        len -= 1;
    }
    if len > 3 && at(s, len - 1, 's') {
        len -= 1;
    }
    if let Some(len) = light_derivation(s, len) {
        return norm(s, len);
    }
    light_tail(s, len)
}

/// The derivational endings that end stemming by normalizing at once:
/// (length exceeded, ending, units cut, what to write over the new end).
const DERIVATIONS: [(usize, &str, usize, &str); 8] = [
    (9, "issement", 6, "r"),
    (8, "issant", 4, "r"),
    (11, "ficatrice", 5, "er"),
    (10, "ficateur", 4, "er"),
    (9, "catrice", 3, "quer"),
    (8, "cateur", 2, "quer"),
    (8, "atrice", 4, "er"),
    (7, "ateur", 3, "er"),
];

/// The first block of rules, whose every match normalizes and returns.
fn light_derivation(s: &mut [u16], len: usize) -> Option<usize> {
    // `-ement` sits between `-issant` and `-ficatrice` in Java's order.
    for (index, (minimum, ending, cut, tail)) in DERIVATIONS.iter().enumerate() {
        if index == 2 && len > 6 && ends_with(s, len, "ement") {
            let mut len = len - 4;
            if len > 3 && ends_with(s, len, "ive") {
                len -= 1;
                s[len - 1] = unit('f');
            }
            return Some(len);
        }
        if len > *minimum && ends_with(s, len, ending) {
            let len = len - cut;
            write_tail(s, len, tail);
            return Some(len);
        }
    }
    None
}

/// The rest of the light stemmer, from `-trice` on.
fn light_tail(s: &mut [u16], mut len: usize) -> usize {
    if len > 6 && ends_with(s, len, "trice") {
        len -= 1;
        write_tail(s, len, "eur");
    }
    if len > 5 && ends_with(s, len, "ième") {
        return norm(s, len - 4);
    }
    if let Some(len) = light_agent(s, len) {
        return norm(s, len);
    }
    if len > 4 && ends_with(s, len, "ète") {
        len -= 1;
        s[len - 2] = unit('e');
    }
    if len > 8 && ends_with(s, len, "ique") {
        len -= 4;
    }
    let len = light_nominal(s, len);
    norm(s, len)
}

/// `-teuse` to `-nnel`, each normalizing at once.
fn light_agent(s: &mut [u16], len: usize) -> Option<usize> {
    if len > 7 && ends_with(s, len, "teuse") {
        let len = len - 2;
        s[len - 1] = unit('r');
        return Some(len);
    }
    if len > 6 && ends_with(s, len, "teur") {
        let len = len - 1;
        s[len - 1] = unit('r');
        return Some(len);
    }
    if len > 5 && ends_with(s, len, "euse") {
        return Some(len - 2);
    }
    if len > 8 && ends_with(s, len, "ère") {
        let len = len - 1;
        s[len - 2] = unit('e');
        return Some(len);
    }
    if len > 7 && ends_with(s, len, "ive") {
        let len = len - 1;
        s[len - 1] = unit('f');
        return Some(len);
    }
    if len > 4 && (ends_with(s, len, "folle") || ends_with(s, len, "molle")) {
        let len = len - 2;
        s[len - 1] = unit('u');
        return Some(len);
    }
    if len > 9 && ends_with(s, len, "nnelle") {
        return Some(len - 5);
    }
    if len > 9 && ends_with(s, len, "nnel") {
        return Some(len - 3);
    }
    None
}

/// `-esse` to `-ition`; the result is normalized by the caller either way.
fn light_nominal(s: &mut [u16], len: usize) -> usize {
    if len > 8 && ends_with(s, len, "esse") {
        return len - 3;
    }
    if len > 7 && ends_with(s, len, "inage") {
        return len - 3;
    }
    if len > 9 && ends_with(s, len, "isation") {
        let len = len - 7;
        if len > 5 && ends_with(s, len, "ual") {
            s[len - 2] = unit('e');
        }
        return len;
    }
    if len > 9 && ends_with(s, len, "isateur") {
        return len - 7;
    }
    if len > 8 && (ends_with(s, len, "ation") || ends_with(s, len, "ition")) {
        return len - 5;
    }
    len
}

/// `FrenchLightStemmer.norm`.
fn norm(s: &mut [u16], mut len: usize) -> usize {
    if len > 4 {
        fold(s, len, |character| match character {
            'à' | 'á' | 'â' => Some('a'),
            'ô' => Some('o'),
            'è' | 'é' | 'ê' => Some('e'),
            'ù' | 'û' => Some('u'),
            'î' => Some('i'),
            'ç' => Some('c'),
            _ => None,
        });
        let mut previous = s[0];
        let mut write = 1;
        for read in 1..len {
            let unit = s[read];
            if unit == previous && is_letter(previous) {
                continue;
            }
            s[write] = unit;
            write += 1;
            previous = unit;
        }
        len = write;
    }
    if len > 4 && ends_with(s, len, "ie") {
        len -= 2;
    }
    if len > 4 {
        for character in ['r', 'e', 'e'] {
            if at(s, len - 1, character) {
                len -= 1;
            }
        }
        if s[len - 1] == s[len - 2] && is_letter(s[len - 1]) {
            len -= 1;
        }
    }
    len
}

/// `FrenchMinimalStemmer.stem`.
pub(super) fn minimal(s: &mut [u16], mut len: usize) -> usize {
    if len < 6 {
        return len;
    }
    if at(s, len - 1, 'x') {
        if at(s, len - 3, 'a') && at(s, len - 2, 'u') {
            s[len - 2] = unit('l');
        }
        return len - 1;
    }
    for character in ['s', 'r', 'e', 'é'] {
        if at(s, len - 1, character) {
            len -= 1;
        }
    }
    if s[len - 1] == s[len - 2] {
        len -= 1;
    }
    len
}

#[cfg(test)]
mod tests {
    use super::super::buffer::units;
    use super::{light, minimal};

    fn stemmed(stemmer: fn(&mut [u16], usize) -> usize, word: &str) -> String {
        let mut buffer = units(word);
        let len = buffer.len();
        let len = stemmer(&mut buffer, len);
        String::from_utf16_lossy(&buffer[..len])
    }

    #[test]
    fn light_stems_lucene_examples() {
        assert_eq!(stemmed(light, "chevaux"), "cheval");
        assert_eq!(stemmed(light, "hiboux"), "hibou");
        assert_eq!(stemmed(light, "maximum"), "maximum");
    }

    #[test]
    fn minimal_stems_plurals() {
        assert_eq!(stemmed(minimal, "chevaux"), "cheval");
        assert_eq!(stemmed(minimal, "chats"), "chats");
    }

    #[test]
    fn french_light_norm_100k_chars_completes_linearly() {
        let word = "b".repeat(100_000);
        let started = std::time::Instant::now();
        let out = stemmed(light, &word);
        let elapsed = started.elapsed();
        assert_eq!(out, "b");
        assert!(elapsed.as_secs_f64() < 1.0, "took {elapsed:?}");
    }
}
