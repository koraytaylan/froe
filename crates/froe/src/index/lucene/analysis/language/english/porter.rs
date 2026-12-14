//! Lucene's own Porter stemmer — `en/PorterStemmer.java`, Martin Porter's
//! original algorithm as Lucene 4.7.2 carries it, **not** the Snowball
//! `PorterStemmer`.
//!
//! The Java object keeps its buffer between words, but every read stays
//! within the current word (`k` never grows past its start, and `setto`
//! only writes where a longer suffix stood), so a fresh buffer per word is
//! the same machine. Characters are compared as UTF-16 units: anything
//! but `a e i o u` (and `y` after a vowel) is a consonant, so upper case,
//! digits and other scripts all count as consonants, exactly as in Java.

/// Stems one term, returning the result. The Java filter replaces the
/// term only when the stemmer reports a change, and an unchanged run
/// leaves the buffer as it was, so the result can always be taken.
pub(super) fn stem(word: &[u16]) -> Vec<u16> {
    let mut stemmer = Stemmer {
        b: word.to_vec(),
        k: word.len() as isize - 1,
        j: 0,
    };
    if stemmer.k > 1 {
        stemmer.step1();
        stemmer.step2();
        stemmer.step3();
        stemmer.step4();
        stemmer.step5();
        stemmer.step6();
    }
    stemmer.b.truncate((stemmer.k + 1).max(0) as usize);
    stemmer.b
}

/// The working state: the word, the index of its last letter `k`, and
/// `j`, which `ends` leaves just before the suffix it matched. `k0` is
/// always 0 for the filter's calls.
struct Stemmer {
    b: Vec<u16>,
    k: isize,
    j: isize,
}

const fn unit(character: u8) -> u16 {
    character as u16
}

impl Stemmer {
    fn at(&self, index: isize) -> u16 {
        self.b[index as usize]
    }

    /// `cons(i)`: `y` is a consonant at the start or after a vowel.
    fn cons(&self, mut index: isize) -> bool {
        let mut negate = false;
        loop {
            let result = match u8::try_from(self.at(index)) {
                Ok(b'a' | b'e' | b'i' | b'o' | b'u') => false,
                Ok(b'y') if index == 0 => true,
                Ok(b'y') => {
                    negate = !negate;
                    index -= 1;
                    continue;
                }
                _ => true,
            };
            return result ^ negate;
        }
    }

    /// `m()`: the number of consonant-vowel sequences in `0..=j`.
    fn m(&self) -> usize {
        let mut count = 0;
        let mut index = 0;
        loop {
            if index > self.j {
                return count;
            }
            if !self.cons(index) {
                break;
            }
            index += 1;
        }
        index += 1;
        loop {
            loop {
                if index > self.j {
                    return count;
                }
                if self.cons(index) {
                    break;
                }
                index += 1;
            }
            index += 1;
            count += 1;
            loop {
                if index > self.j {
                    return count;
                }
                if !self.cons(index) {
                    break;
                }
                index += 1;
            }
            index += 1;
        }
    }

    fn vowel_in_stem(&self) -> bool {
        (0..=self.j).any(|index| !self.cons(index))
    }

    fn double_consonant(&self, index: isize) -> bool {
        index >= 1 && self.at(index) == self.at(index - 1) && self.cons(index)
    }

    /// `cvc(i)`: consonant, vowel, consonant ending at `i`, the last not
    /// `w`, `x` or `y`.
    fn cvc(&self, index: isize) -> bool {
        if index < 2 || !self.cons(index) || self.cons(index - 1) || !self.cons(index - 2) {
            return false;
        }
        !matches!(u8::try_from(self.at(index)), Ok(b'w' | b'x' | b'y'))
    }

    fn ends(&mut self, suffix: &str) -> bool {
        let length = suffix.len() as isize;
        let start = self.k - length + 1;
        if start < 0 {
            return false;
        }
        let matches = suffix
            .bytes()
            .enumerate()
            .all(|(offset, byte)| self.at(start + offset as isize) == unit(byte));
        if matches {
            self.j = self.k - length;
        }
        matches
    }

    /// `setto(s)`: replaces `j+1..=k` with `s`.
    fn set_to(&mut self, replacement: &str) {
        let start = (self.j + 1) as usize;
        for (offset, byte) in replacement.bytes().enumerate() {
            self.b[start + offset] = unit(byte);
        }
        self.k = self.j + replacement.len() as isize;
    }

    fn replace_if_measured(&mut self, replacement: &str) {
        if self.m() > 0 {
            self.set_to(replacement);
        }
    }

    /// Plurals, `-ed` and `-ing`.
    fn step1(&mut self) {
        if self.at(self.k) == unit(b's') {
            if self.ends("sses") {
                self.k -= 2;
            } else if self.ends("ies") {
                self.set_to("i");
            } else if self.at(self.k - 1) != unit(b's') {
                self.k -= 1;
            }
        }
        if self.ends("eed") {
            if self.m() > 0 {
                self.k -= 1;
            }
        } else if (self.ends("ed") || self.ends("ing")) && self.vowel_in_stem() {
            self.k = self.j;
            self.restore_after_ed_or_ing();
        }
    }

    fn restore_after_ed_or_ing(&mut self) {
        if self.ends("at") {
            self.set_to("ate");
        } else if self.ends("bl") {
            self.set_to("ble");
        } else if self.ends("iz") {
            self.set_to("ize");
        } else if self.double_consonant(self.k) {
            let last = self.at(self.k);
            self.k -= 1;
            if last == unit(b'l') || last == unit(b's') || last == unit(b'z') {
                self.k += 1;
            }
        } else if self.m() == 1 && self.cvc(self.k) {
            self.set_to("e");
        }
    }

    /// A final `y` becomes `i` after a vowel in the stem.
    fn step2(&mut self) {
        if self.ends("y") && self.vowel_in_stem() {
            let k = self.k as usize;
            self.b[k] = unit(b'i');
        }
    }

    /// Double suffixes to single ones, keyed on the penultimate letter.
    fn step3(&mut self) {
        if self.k == 0 {
            return;
        }
        let rules: &[(&str, &str)] = match u8::try_from(self.at(self.k - 1)) {
            Ok(b'a') => &[("ational", "ate"), ("tional", "tion")],
            Ok(b'c') => &[("enci", "ence"), ("anci", "ance")],
            Ok(b'e') => &[("izer", "ize")],
            Ok(b'l') => &[
                ("bli", "ble"),
                ("alli", "al"),
                ("entli", "ent"),
                ("eli", "e"),
                ("ousli", "ous"),
            ],
            Ok(b'o') => &[("ization", "ize"), ("ation", "ate"), ("ator", "ate")],
            Ok(b's') => &[
                ("alism", "al"),
                ("iveness", "ive"),
                ("fulness", "ful"),
                ("ousness", "ous"),
            ],
            Ok(b't') => &[("aliti", "al"), ("iviti", "ive"), ("biliti", "ble")],
            Ok(b'g') => &[("logi", "log")],
            _ => &[],
        };
        self.first_rule(rules);
    }

    /// `-ic-`, `-full`, `-ness` and the like, keyed on the last letter.
    fn step4(&mut self) {
        let rules: &[(&str, &str)] = match u8::try_from(self.at(self.k)) {
            Ok(b'e') => &[("icate", "ic"), ("ative", ""), ("alize", "al")],
            Ok(b'i') => &[("iciti", "ic")],
            Ok(b'l') => &[("ical", "ic"), ("ful", "")],
            Ok(b's') => &[("ness", "")],
            _ => &[],
        };
        self.first_rule(rules);
    }

    /// The first rule whose suffix ends the word applies (if the stem
    /// measures above zero); the rest are not tried.
    fn first_rule(&mut self, rules: &[(&str, &str)]) {
        for (suffix, replacement) in rules {
            if self.ends(suffix) {
                self.replace_if_measured(replacement);
                return;
            }
        }
    }

    /// `-ant`, `-ence` and the like, in a stem of measure above one.
    fn step5(&mut self) {
        if self.k == 0 {
            return;
        }
        let candidates: &[&str] = match u8::try_from(self.at(self.k - 1)) {
            Ok(b'a') => &["al"],
            Ok(b'c') => &["ance", "ence"],
            Ok(b'e') => &["er"],
            Ok(b'i') => &["ic"],
            Ok(b'l') => &["able", "ible"],
            Ok(b'n') => &["ant", "ement", "ment", "ent"],
            Ok(b'o') => {
                if !self.ends_in_sion_or_tion() && !self.ends("ou") {
                    return;
                }
                &[]
            }
            Ok(b's') => &["ism"],
            Ok(b't') => &["ate", "iti"],
            Ok(b'u') => &["ous"],
            Ok(b'v') => &["ive"],
            Ok(b'z') => &["ize"],
            _ => return,
        };
        if !candidates.is_empty() && !candidates.iter().any(|suffix| self.ends(suffix)) {
            return;
        }
        if self.m() > 1 {
            self.k = self.j;
        }
    }

    fn ends_in_sion_or_tion(&mut self) -> bool {
        self.ends("ion")
            && self.j >= 0
            && (self.at(self.j) == unit(b's') || self.at(self.j) == unit(b't'))
    }

    /// A final `-e`, and a double `-ll`, in a long enough stem.
    fn step6(&mut self) {
        self.j = self.k;
        if self.at(self.k) == unit(b'e') {
            let measure = self.m();
            if measure > 1 || measure == 1 && !self.cvc(self.k - 1) {
                self.k -= 1;
            }
        }
        if self.at(self.k) == unit(b'l') && self.double_consonant(self.k) && self.m() > 1 {
            self.k -= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::stem;

    fn stemmed(word: &str) -> String {
        String::from_utf16_lossy(&stem(&word.encode_utf16().collect::<Vec<_>>()))
    }

    #[test]
    fn porters_own_examples() {
        for (word, expected) in [
            ("caresses", "caress"),
            ("ponies", "poni"),
            ("cats", "cat"),
            ("agreed", "agre"),
            ("matting", "mat"),
            ("meetings", "meet"),
            ("relational", "relat"),
            ("generalization", "gener"),
        ] {
            assert_eq!(stemmed(word), expected, "{word}");
        }
    }

    #[test]
    fn short_words_are_untouched() {
        assert_eq!(stemmed("is"), "is");
        assert_eq!(stemmed(""), "");
    }

    #[test]
    fn long_run_of_y_does_not_stack_overflow() {
        let word = "y".repeat(50_000);
        assert_eq!(stemmed(&word), format!("{}i", "y".repeat(49_999)));
        let with_suffix = format!("{}ies", "y".repeat(50_000));
        assert_eq!(stemmed(&with_suffix), format!("{}i", "y".repeat(50_000)));
    }
}
