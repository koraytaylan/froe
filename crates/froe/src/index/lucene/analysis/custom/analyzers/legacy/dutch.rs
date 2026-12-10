//! `DutchStemmer` (Lucene 4.7.2 `analysis/nl/DutchStemmer.java`,
//! deprecated): the pre-3.1 Dutch stemmer with `DutchAnalyzer`'s default
//! stem dictionary, on UTF-16 units as Java's `StringBuilder` holds them.
//!
//! An empty term reaches `storeYandI`, whose `sb.charAt(0)` throws
//! `StringIndexOutOfBoundsException: Index 0 out of bounds for length 0`
//! (JDK 21 in the image); `DutchStemFilter.incrementToken` lets it through
//! unwrapped, and so does this port.

use super::super::super::error::{AnalysisResult, JavaException};
use super::super::super::jdk_character::is_letter;
use super::lower_case::java_lower_case;

/// `DutchAnalyzer.DEFAULT_STEM_DICT`, which the `(Version)` constructor
/// hands the stemmer before 3.1.
const DEFAULT_STEM_DICTIONARY: [(&str, &str); 4] = [
    ("fiets", "fiets"),
    ("bromfiets", "bromfiets"),
    ("ei", "eier"),
    ("kind", "kinder"),
];

/// `text` as UTF-16.
fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// `String.endsWith` over units.
fn ends_with(source: &[u16], suffix: &str) -> bool {
    let suffix = units(suffix);
    source.len() >= suffix.len() && source[source.len() - suffix.len()..] == *suffix
}

/// Whether `unit` is the ASCII `character`.
fn is(unit: u16, character: u8) -> bool {
    unit == u16::from(character)
}

/// `DutchStemmer.isVowel`.
fn is_vowel(unit: u16) -> bool {
    matches!(
        char::from_u32(u32::from(unit)),
        Some('e' | 'a' | 'o' | 'i' | 'u' | 'y' | 'è')
    )
}

/// `DutchStemmer.substitute`: the accented vowels to their plain forms.
fn substitute(buffer: &mut [u16]) {
    for unit in buffer {
        let plain = match char::from_u32(u32::from(*unit)) {
            Some('ä' | 'á') => b'a',
            Some('ë' | 'é') => b'e',
            Some('ü' | 'ú') => b'u',
            Some('ï' | 'i') => b'i',
            Some('ö' | 'ó') => b'o',
            _ => continue,
        };
        *unit = u16::from(plain);
    }
}

/// `String.replaceAll("heden", "heid")`: every occurrence, left to right.
fn replace_heden(region: &[u16]) -> Vec<u16> {
    let heden = units("heden");
    let mut replaced = Vec::with_capacity(region.len());
    let mut index = 0;
    while index < region.len() {
        if region[index..].starts_with(&heden) {
            replaced.extend(units("heid"));
            index += heden.len();
        } else {
            replaced.push(region[index]);
            index += 1;
        }
    }
    replaced
}

/// `DutchStemmer`'s state over one term.
#[derive(Default)]
pub(crate) struct DutchStemmer {
    buffer: Vec<u16>,
    removed_e: bool,
    r1: usize,
    r2: usize,
}

impl DutchStemmer {
    /// `DutchStemmer.stem(term)`.
    pub(crate) fn stem(&mut self, term: &[u16]) -> AnalysisResult<Vec<u16>> {
        let term = java_lower_case(term)?;
        if !term.iter().all(|&unit| is_letter(u32::from(unit))) {
            return Ok(term);
        }
        if let Some((_, stem)) = DEFAULT_STEM_DICTIONARY
            .iter()
            .find(|(word, _)| units(word) == term)
        {
            return Ok(units(stem));
        }
        if term.is_empty() {
            // `storeYandI`'s `sb.charAt(0)`.
            return Err(JavaException::string_index_out_of_bounds(
                "Index 0 out of bounds for length 0",
            )
            .into());
        }
        self.buffer = term;
        substitute(&mut self.buffer);
        self.store_y_and_i();
        self.r1 = self.r_index(0).max(3);
        self.step1();
        self.step2();
        self.r2 = self.r_index(self.r1);
        self.step3a();
        self.step3b();
        self.step4();
        for unit in &mut self.buffer {
            if is(*unit, b'I') {
                *unit = u16::from(b'i');
            } else if is(*unit, b'Y') {
                *unit = u16::from(b'y');
            }
        }
        Ok(self.buffer.clone())
    }

    /// `enEnding`: deletes `ene` or `en` in R1 after a valid consonant.
    fn en_ending(&mut self) -> bool {
        for ending in ["ene", "en"] {
            if !ends_with(&self.buffer, ending) {
                continue;
            }
            let index = self.buffer.len() - ending.len();
            if index >= self.r1 && self.is_valid_en_ending(index - 1) {
                self.buffer.truncate(index);
                self.undouble(index);
                return true;
            }
        }
        false
    }

    /// `step1()`: `heden`, `en`, `se` and `s` endings.
    fn step1(&mut self) {
        let length = self.buffer.len();
        if self.r1 >= length {
            return;
        }
        if ends_with(&self.buffer, "heden") {
            let replaced = replace_heden(&self.buffer[self.r1..]);
            self.buffer.truncate(self.r1);
            self.buffer.extend(replaced);
            return;
        }
        if self.en_ending() {
            return;
        }
        if ends_with(&self.buffer, "se")
            && length - 2 >= self.r1
            && self.is_valid_s_ending(length - 3)
        {
            self.buffer.truncate(length - 2);
            return;
        }
        if ends_with(&self.buffer, "s") && length > self.r1 && self.is_valid_s_ending(length - 2) {
            self.buffer.truncate(length - 1);
        }
    }

    /// `step2()`: a final `e` in R1 after a consonant.
    fn step2(&mut self) {
        self.removed_e = false;
        let length = self.buffer.len();
        if self.r1 >= length {
            return;
        }
        let index = length - 1;
        if index >= self.r1 && is(self.buffer[index], b'e') && !is_vowel(self.buffer[index - 1]) {
            self.buffer.truncate(index);
            self.undouble(self.buffer.len());
            self.removed_e = true;
        }
    }

    /// `step3a()`: `heid` in R2 not after `c`.
    fn step3a(&mut self) {
        let length = self.buffer.len();
        if self.r2 >= length {
            return;
        }
        let index = length - 4;
        if ends_with(&self.buffer, "heid") && index >= self.r2 && !is(self.buffer[index - 1], b'c')
        {
            self.buffer.truncate(index);
            self.en_ending();
        }
    }

    /// `step3b()`: the derivational suffixes.
    fn step3b(&mut self) {
        let length = self.buffer.len();
        if self.r2 >= length {
            return;
        }
        let r2 = self.r2;
        if (ends_with(&self.buffer, "end") || ends_with(&self.buffer, "ing")) && length - 3 >= r2 {
            let index = length - 3;
            self.buffer.truncate(index);
            if is(self.buffer[index - 2], b'i') && is(self.buffer[index - 1], b'g') {
                if !is(self.buffer[index - 3], b'e') && index - 2 >= r2 {
                    self.buffer.truncate(index - 2);
                }
            } else {
                self.undouble(index);
            }
            return;
        }
        if ends_with(&self.buffer, "ig") && length - 2 >= r2 {
            if !is(self.buffer[length - 3], b'e') {
                self.buffer.truncate(length - 2);
            }
            return;
        }
        if ends_with(&self.buffer, "lijk") && length - 4 >= r2 {
            self.buffer.truncate(length - 4);
            self.step2();
            return;
        }
        if ends_with(&self.buffer, "baar") && length - 4 >= r2 {
            self.buffer.truncate(length - 4);
            return;
        }
        if ends_with(&self.buffer, "bar") && length - 3 >= r2 && self.removed_e {
            self.buffer.truncate(length - 3);
        }
    }

    /// `step4()`: undoubles the vowel of a final consonant, vowel pair,
    /// consonant.
    fn step4(&mut self) {
        let length = self.buffer.len();
        if length < 4 {
            return;
        }
        let [consonant, first, second, last] = [
            self.buffer[length - 4],
            self.buffer[length - 3],
            self.buffer[length - 2],
            self.buffer[length - 1],
        ];
        if first == second
            && !is(last, b'I')
            && !is(first, b'i')
            && is_vowel(first)
            && !is_vowel(last)
            && !is_vowel(consonant)
        {
            self.buffer.remove(length - 2);
        }
    }

    /// `isValidSEnding`.
    fn is_valid_s_ending(&self, index: usize) -> bool {
        let unit = self.buffer[index];
        !(is_vowel(unit) || is(unit, b'j'))
    }

    /// `isValidEnEnding`: a consonant, and not `gem`.
    fn is_valid_en_ending(&self, index: usize) -> bool {
        let unit = self.buffer[index];
        if is_vowel(unit) || unit < 3 {
            return false;
        }
        !(is(unit, b'm') && is(self.buffer[index - 2], b'g') && is(self.buffer[index - 1], b'e'))
    }

    /// `unDouble(sb, endIndex)`: drops one of a doubled `k`, `t`, `d`,
    /// `n`, `m` or `f` ending at `end`.
    fn undouble(&mut self, end: usize) {
        let head = &self.buffer[..end];
        if ["kk", "tt", "dd", "nn", "mm", "ff"]
            .iter()
            .any(|double| ends_with(head, double))
        {
            self.buffer.remove(end - 1);
        }
    }

    /// `getRIndex`: one past the first consonant after a vowel from
    /// `start` on.
    fn r_index(&self, start: usize) -> usize {
        let start = start.max(1);
        let mut index = start;
        while index < self.buffer.len() {
            if !is_vowel(self.buffer[index]) && is_vowel(self.buffer[index - 1]) {
                return index + 1;
            }
            index += 1;
        }
        index + 1
    }

    /// `storeYandI`: marks the consonantal `y` and `i` by upper-casing
    /// them.
    fn store_y_and_i(&mut self) {
        let buffer = &mut self.buffer;
        if is(buffer[0], b'y') {
            buffer[0] = u16::from(b'Y');
        }
        let last = buffer.len() - 1;
        for index in 1..last {
            let unit = buffer[index];
            if is(unit, b'i') && is_vowel(buffer[index - 1]) && is_vowel(buffer[index + 1]) {
                buffer[index] = u16::from(b'I');
            } else if is(unit, b'y') && is_vowel(buffer[index - 1]) {
                buffer[index] = u16::from(b'Y');
            }
        }
        if last > 0 && is(buffer[last], b'y') && is_vowel(buffer[last - 1]) {
            buffer[last] = u16::from(b'Y');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::super::error::{AnalysisError, JavaException};
    use super::{DutchStemmer, units};

    /// The image's `new DutchStemmer().stem("")` (Lucene 4.7.2, JDK
    /// 21.0.10), and `DutchStemFilter` over an empty token, both throw this
    /// with no cause.
    #[test]
    fn an_empty_term_throws_as_store_y_and_i_does() {
        let mut stemmer = DutchStemmer::default();
        assert_eq!(
            stemmer.stem(&[]),
            Err(AnalysisError::Java(JavaException::new(
                "java.lang.StringIndexOutOfBoundsException",
                "Index 0 out of bounds for length 0",
            )))
        );
        // The stemmer keeps working after the failure, as Java's does.
        assert_eq!(stemmer.stem(&units("fietsen")), Ok(units("fiets")));
    }
}
