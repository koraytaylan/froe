//! `nl/DutchStemmer`: the deprecated Dutch stemmer behind
//! `DutchStemFilter` (`DutchAnalyzer` before `LUCENE_31`), with its
//! optional stem dictionary.
//!
//! The term is lower-cased (`nl_NL`) first; a term with a non-letter comes
//! back lower-cased, and a term the dictionary holds (compared exactly,
//! after lower-casing) comes back as the dictionary's value. Otherwise the
//! Snowball-like steps run over R1 (at least three) and R2.
//!
//! Java fails on an empty term (`storeYandI` reads its first unit and
//! throws `StringIndexOutOfBoundsException`); the filter raises that
//! exception before calling [`stem`] (`Stemmer::throws_on`), so `stem`
//! never sees an empty term and returns it unchanged if it did.

use std::collections::HashMap;

use super::jdk_text::{is_letter, lower_case_with_locale};

/// `DutchAnalyzer.DEFAULT_STEM_DICT`.
pub(crate) fn default_dictionary() -> HashMap<Vec<u16>, Vec<u16>> {
    [
        ("fiets", "fiets"),
        ("bromfiets", "bromfiets"),
        ("ei", "eier"),
        ("kind", "kinder"),
    ]
    .into_iter()
    .map(|(word, stem)| (word.encode_utf16().collect(), stem.encode_utf16().collect()))
    .collect()
}

/// `DutchStemmer.stem`, with the dictionary `setStemDictionary` gave it.
pub(super) fn stem(term: &[u16], dictionary: Option<&HashMap<Vec<u16>, Vec<u16>>>) -> Vec<u16> {
    let term = lower_case_with_locale(term);
    if !term.iter().all(|&unit| is_letter(unit)) {
        return term;
    }
    if let Some(stem) = dictionary.and_then(|dictionary| dictionary.get(&term)) {
        return stem.clone();
    }
    if term.is_empty() {
        return term;
    }
    let mut dutch = Dutch {
        word: term,
        r1: 0,
        r2: 0,
        removed_e: false,
    };
    dutch.substitute();
    dutch.store_y_and_i();
    dutch.r1 = dutch.r_index(0).max(3);
    dutch.step1();
    dutch.step2();
    dutch.r2 = dutch.r_index(dutch.r1);
    dutch.step3a();
    dutch.step3b();
    dutch.step4();
    for unit in &mut dutch.word {
        if *unit == u16::from(b'I') || *unit == u16::from(b'Y') {
            *unit += 0x20;
        }
    }
    dutch.word
}

struct Dutch {
    word: Vec<u16>,
    r1: usize,
    r2: usize,
    removed_e: bool,
}

fn is_vowel(unit: u16) -> bool {
    matches!(
        char::from_u32(u32::from(unit)),
        Some('e' | 'a' | 'o' | 'i' | 'u' | 'y' | 'è')
    )
}

fn is(unit: u16, character: u8) -> bool {
    unit == u16::from(character)
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

impl Dutch {
    fn ends(&self, suffix: &str) -> bool {
        self.word.ends_with(&units(suffix))
    }

    /// The index where `suffix` starts, if the word ends with it at or
    /// after `region`.
    fn ending_at(&self, suffix: &str, region: usize) -> Option<usize> {
        let at = self.word.len().checked_sub(suffix.len())?;
        (self.ends(suffix) && at >= region).then_some(at)
    }

    fn delete(&mut self, from: usize, count: usize) {
        self.word.drain(from..from + count);
    }

    fn substitute(&mut self) {
        for unit in &mut self.word {
            let plain = match char::from_u32(u32::from(*unit)) {
                Some('ä' | 'á') => b'a',
                Some('ë' | 'é') => b'e',
                Some('ü' | 'ú') => b'u',
                Some('ï') => b'i',
                Some('ö' | 'ó') => b'o',
                _ => continue,
            };
            *unit = u16::from(plain);
        }
    }

    fn store_y_and_i(&mut self) {
        let word = &mut self.word;
        if is(word[0], b'y') {
            word[0] = u16::from(b'Y');
        }
        let last = word.len() - 1;
        for at in 1..last {
            if is(word[at], b'i') && is_vowel(word[at - 1]) && is_vowel(word[at + 1]) {
                word[at] = u16::from(b'I');
            } else if is(word[at], b'y') && is_vowel(word[at - 1]) {
                word[at] = u16::from(b'Y');
            }
        }
        if last > 0 && is(word[last], b'y') && is_vowel(word[last - 1]) {
            word[last] = u16::from(b'Y');
        }
    }

    /// `getRIndex`: one past the first non-vowel after a vowel, from
    /// `start` (at least one) on; one past the end if there is none.
    fn r_index(&self, start: usize) -> usize {
        let start = start.max(1);
        (start..self.word.len())
            .find(|&at| !is_vowel(self.word[at]) && is_vowel(self.word[at - 1]))
            .unwrap_or_else(|| self.word.len().max(start))
            + 1
    }

    fn valid_s_ending(&self, at: usize) -> bool {
        let unit = self.word[at];
        !is_vowel(unit) && !is(unit, b'j')
    }

    fn valid_en_ending(&self, at: usize) -> bool {
        let unit = self.word[at];
        if is_vowel(unit) || unit < 3 {
            return false;
        }
        !(is(unit, b'm') && is(self.word[at - 2], b'g') && is(self.word[at - 1], b'e'))
    }

    fn un_double(&mut self, end: usize) {
        let head = &self.word[..end];
        if ["kk", "tt", "dd", "nn", "mm", "ff"]
            .iter()
            .any(|pair| head.ends_with(&units(pair)))
        {
            self.word.remove(end - 1);
        }
    }

    fn en_ending(&mut self) -> bool {
        for ending in ["ene", "en"] {
            if let Some(at) = self.ending_at(ending, self.r1)
                && self.valid_en_ending(at - 1)
            {
                self.delete(at, ending.len());
                self.un_double(at);
                return true;
            }
        }
        false
    }

    fn step1(&mut self) {
        if self.r1 >= self.word.len() {
            return;
        }
        if self.ends("heden") {
            let region = replace_all(&self.word[self.r1..], &units("heden"), &units("heid"));
            self.word.truncate(self.r1);
            self.word.extend(region);
            return;
        }
        if self.en_ending() {
            return;
        }
        for ending in ["se", "s"] {
            if let Some(at) = self.ending_at(ending, self.r1)
                && self.valid_s_ending(at - 1)
            {
                self.delete(at, ending.len());
                return;
            }
        }
    }

    fn step2(&mut self) {
        self.removed_e = false;
        if self.r1 >= self.word.len() {
            return;
        }
        let at = self.word.len() - 1;
        if at >= self.r1 && self.ends("e") && !is_vowel(self.word[at - 1]) {
            self.word.truncate(at);
            self.un_double(at);
            self.removed_e = true;
        }
    }

    fn step3a(&mut self) {
        if self.r2 >= self.word.len() {
            return;
        }
        if let Some(at) = self.ending_at("heid", self.r2)
            && !is(self.word[at - 1], b'c')
        {
            self.delete(at, 4);
            self.en_ending();
        }
    }

    fn step3b(&mut self) {
        if self.r2 >= self.word.len() {
            return;
        }
        let at = self
            .ending_at("end", self.r2)
            .or_else(|| self.ending_at("ing", self.r2));
        if let Some(at) = at {
            self.delete(at, 3);
            if is(self.word[at - 2], b'i') && is(self.word[at - 1], b'g') {
                if !is(self.word[at - 3], b'e') && at - 2 >= self.r2 {
                    self.delete(at - 2, 2);
                }
            } else {
                self.un_double(at);
            }
            return;
        }
        if let Some(at) = self.ending_at("ig", self.r2) {
            if !is(self.word[at - 1], b'e') {
                self.delete(at, 2);
            }
            return;
        }
        if let Some(at) = self.ending_at("lijk", self.r2) {
            self.delete(at, 4);
            self.step2();
            return;
        }
        if let Some(at) = self.ending_at("baar", self.r2) {
            self.delete(at, 4);
            return;
        }
        if let Some(at) = self.ending_at("bar", self.r2)
            && self.removed_e
        {
            self.delete(at, 3);
        }
    }

    fn step4(&mut self) {
        let len = self.word.len();
        if len < 4 {
            return;
        }
        let [c, v1, v2, d] = [
            self.word[len - 4],
            self.word[len - 3],
            self.word[len - 2],
            self.word[len - 1],
        ];
        if v1 == v2 && !is(d, b'I') && !is(v1, b'i') && is_vowel(v1) && !is_vowel(d) && !is_vowel(c)
        {
            self.word.remove(len - 2);
        }
    }
}

/// `String.replaceAll` with a literal pattern: non-overlapping, from the
/// left.
fn replace_all(text: &[u16], pattern: &[u16], replacement: &[u16]) -> Vec<u16> {
    let mut result = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        if text[at..].starts_with(pattern) {
            result.extend_from_slice(replacement);
            at += pattern.len();
        } else {
            result.push(text[at]);
            at += 1;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{default_dictionary, stem};

    fn stemmed(word: &str) -> String {
        let dictionary = default_dictionary();
        let term: Vec<u16> = word.encode_utf16().collect();
        String::from_utf16_lossy(&stem(&term, Some(&dictionary)))
    }

    #[test]
    fn stems_lucene_examples() {
        assert_eq!(stemmed("lichamelijk"), "licham");
        assert_eq!(stemmed("Kind"), "kinder");
        assert_eq!(stemmed("opheffen"), "ophef");
        assert_eq!(stemmed(""), "");
    }
}
