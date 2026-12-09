//! `KStem` — `en/KStemmer.java` of Lucene 4.7.2, Bob Krovetz's
//! dictionary-based inflectional and derivational stemmer.
//!
//! The dictionary is `KStemmer`'s static `dict_ht`: the 27,495 head words
//! of `KStemData1`…`KStemData8` (`data/kstem_head_words.txt`, extracted
//! from the Java string literals in file order) and the stemmer's own
//! tables (`data/kstem_tables.txt`): exception words that map to
//! themselves and are never cached, direct conflations and nationalities
//! with their roots, the supplement and the proper nouns. Java refuses a
//! duplicate while loading; there is none.
//!
//! Two Java quirks are load-bearing and kept:
//!
//! * the working word is an `OpenStringBuilder`, whose `setLength` may
//!   *extend* the word over characters an earlier step left in its buffer
//!   (`-er` handling restores a stripped `e` that way), and whose
//!   `charAt` reads the buffer without checking the length — so the word
//!   here is a buffer and a length, not a `Vec` of the word alone;
//! * `wordInDict` answers the **cached** `matchedEntry` whenever one is
//!   set, whatever the word has become since, so a match found by one
//!   step ends the stemming even if a later step changed the word.

mod endings;

use std::collections::HashMap;
use std::sync::OnceLock;

/// The longest word stemmed is 49 characters (`k < MaxWordLen - 1`).
const MAXIMUM_WORD_LENGTH: usize = 50;

/// `DictEntry`.
#[derive(Debug)]
struct Entry {
    /// The root this word maps to; `None` means the word is its own stem.
    root: Option<&'static str>,
    /// Whether the word is an exception, which `wordInDict` never caches.
    exception: bool,
}

/// `dict_ht`, built once.
fn dictionary() -> &'static HashMap<Vec<u16>, Entry> {
    static DICTIONARY: OnceLock<HashMap<Vec<u16>, Entry>> = OnceLock::new();
    DICTIONARY.get_or_init(build_dictionary)
}

fn build_dictionary() -> HashMap<Vec<u16>, Entry> {
    let mut map = HashMap::new();
    let mut put = |word: &'static str, entry: Entry| {
        let previous = map.insert(word.encode_utf16().collect(), entry);
        assert!(previous.is_none(), "KStem dictionary repeats {word}");
    };
    for line in include_str!("../data/kstem_tables.txt").lines() {
        let mut fields = line.split(' ');
        let (kind, word, root) = (fields.next(), fields.next(), fields.next());
        let word = word.expect("a word");
        let entry = match kind {
            Some("exception") => Entry {
                root: Some(word),
                exception: true,
            },
            Some("conflation" | "nationality") => Entry {
                root,
                exception: false,
            },
            _ => Entry {
                root: None,
                exception: false,
            },
        };
        put(word, entry);
    }
    for word in include_str!("../data/kstem_head_words.txt").lines() {
        put(
            word,
            Entry {
                root: None,
                exception: false,
            },
        );
    }
    map
}

/// `KStemmer.stem(char[], int)`: the stem, or `None` where Java reports
/// no change and the filter leaves the term alone.
pub(super) fn stem(term: &[u16]) -> Option<Vec<u16>> {
    if term.len() <= 2 || term.len() >= MAXIMUM_WORD_LENGTH {
        return None;
    }
    if let Some(entry) = dictionary().get(term) {
        return entry.root.map(|root| root.encode_utf16().collect());
    }
    if !term
        .iter()
        .all(|&unit| (u16::from(b'a')..=u16::from(b'z')).contains(&unit))
    {
        return None;
    }
    let mut stemmer = Stemmer::new(term);
    stemmer.run();
    Some(match stemmer.matched {
        Some(Entry {
            root: Some(root), ..
        }) => root.encode_utf16().collect(),
        _ => stemmer.word.text(),
    })
}

/// `OpenStringBuilder`: a buffer and a length that need not agree.
struct Word {
    buffer: Vec<u16>,
    length: usize,
}

impl Word {
    fn char_at(&self, index: usize) -> u16 {
        self.buffer[index]
    }

    fn set_char_at(&mut self, index: usize, character: u8) {
        self.buffer[index] = u16::from(character);
    }

    fn set_length(&mut self, length: usize) {
        self.length = length;
    }

    /// `unsafeWrite`: no growth, as in Java (the stemmer reserved ten
    /// spare characters up front).
    fn push(&mut self, character: u16) {
        self.buffer[self.length] = character;
        self.length += 1;
    }

    /// `append(CharSequence)`: reserves, then writes.
    fn append(&mut self, text: &str) {
        let needed = self.length + text.len();
        if needed > self.buffer.len() {
            // `resize` copies only the first `length` characters.
            let mut grown = vec![0; (self.buffer.len() << 1).max(needed)];
            grown[..self.length].copy_from_slice(&self.buffer[..self.length]);
            self.buffer = grown;
        }
        for byte in text.bytes() {
            self.push(u16::from(byte));
        }
    }

    fn text(&self) -> Vec<u16> {
        self.buffer[..self.length].to_vec()
    }
}

/// The stemmer's state for one word: the word, `k` (the index of its last
/// letter), `j` (the index before the suffix `endsIn` matched) and the
/// cached entry.
struct Stemmer {
    word: Word,
    j: isize,
    k: isize,
    matched: Option<&'static Entry>,
}

impl Stemmer {
    fn new(term: &[u16]) -> Self {
        // `word.reserve(len + 10)` over a fresh 32-character builder.
        let mut buffer = vec![0; 32.max(term.len() + 10)];
        buffer[..term.len()].copy_from_slice(term);
        Self {
            word: Word {
                buffer,
                length: term.len(),
            },
            j: 0,
            k: term.len() as isize - 1,
            matched: None,
        }
    }

    /// The steps in Java's order, stopping at the first that leaves a
    /// match cached. `wordInDict` runs once between `alEndings` and
    /// `iveEndings` for its caching alone.
    fn run(&mut self) {
        let early: [fn(&mut Self); 9] = [
            Self::plural,
            Self::past_tense,
            Self::aspect,
            Self::ity_endings,
            Self::ness_endings,
            Self::ion_endings,
            Self::er_and_or_endings,
            Self::ly_endings,
            Self::al_endings,
        ];
        for step in early {
            step(self);
            if self.matched.is_some() {
                return;
            }
        }
        self.word_in_dict();
        let late: [fn(&mut Self); 8] = [
            Self::ive_endings,
            Self::ize_endings,
            Self::ment_endings,
            Self::ble_endings,
            Self::ism_endings,
            Self::ic_endings,
            Self::ncy_endings,
            Self::nce_endings,
        ];
        for step in late {
            step(self);
            if self.matched.is_some() {
                return;
            }
        }
    }

    fn at(&self, index: isize) -> u16 {
        self.word.char_at(index as usize)
    }

    fn is(&self, index: isize, character: u8) -> bool {
        self.at(index) == u16::from(character)
    }

    fn set(&mut self, index: isize, character: u8) {
        self.word.set_char_at(index as usize, character);
    }

    fn truncate(&mut self, length: isize) {
        self.word.set_length(length as usize);
    }

    fn push(&mut self, character: u8) {
        self.word.push(u16::from(character));
    }

    fn push_unit(&mut self, character: u16) {
        self.word.push(character);
    }

    fn length(&self) -> isize {
        self.word.length as isize
    }

    /// `isCons`: `y` is a consonant at the start or after a vowel.
    fn is_consonant(&self, index: isize) -> bool {
        match u8::try_from(self.at(index)) {
            Ok(b'a' | b'e' | b'i' | b'o' | b'u') => false,
            Ok(b'y') => index == 0 || !self.is_consonant(index - 1),
            _ => true,
        }
    }

    fn vowel_in_stem(&self) -> bool {
        (0..=self.j).any(|index| !self.is_consonant(index))
    }

    fn double_consonant(&self, index: isize) -> bool {
        index >= 1 && self.at(index) == self.at(index - 1) && self.is_consonant(index)
    }

    /// `endsIn(char…)` for two to four characters: compares the last
    /// letters, refusing words too short (`length > k` refuses, so a
    /// suffix as long as the word never matches).
    fn ends_in(&mut self, suffix: &str) -> bool {
        let length = suffix.len() as isize;
        if length > self.k {
            return false;
        }
        let start = self.k - length + 1;
        let matches = suffix
            .bytes()
            .enumerate()
            .all(|(offset, byte)| self.is(start + offset as isize, byte));
        if matches {
            self.j = self.k - length;
        }
        matches
    }

    /// `endsIn(char[])`, used for the long `-ion` suffixes: it measures
    /// from the builder's length rather than `k`, and sets `j = k` before
    /// comparing, so a failed comparison still moves `j`.
    fn ends_in_long(&mut self, suffix: &str) -> bool {
        let length = suffix.len() as isize;
        if length > self.k {
            return false;
        }
        let start = self.length() - length;
        self.j = self.k;
        let matches = suffix
            .bytes()
            .enumerate()
            .all(|(offset, byte)| self.is(start + offset as isize, byte));
        if matches {
            self.j = start - 1;
        }
        matches
    }

    /// `lookup()`: caches whatever the dictionary holds for the word.
    fn lookup(&mut self) -> bool {
        self.matched = dictionary().get(&self.word.buffer[..self.word.length]);
        self.matched.is_some()
    }

    /// `wordInDict()`: the cached entry if any, else a lookup cached only
    /// when it is not an exception.
    fn word_in_dict(&mut self) -> Option<&'static Entry> {
        if self.matched.is_some() {
            return self.matched;
        }
        let entry = dictionary().get(&self.word.buffer[..self.word.length]);
        if entry.is_some_and(|entry| !entry.exception) {
            self.matched = entry;
        }
        entry
    }

    /// `setSuffix(s)`: replaces everything after `j` with `s`.
    fn set_suffix(&mut self, suffix: &str) {
        self.truncate(self.j + 1);
        for byte in suffix.bytes() {
            self.push(byte);
        }
        self.k = self.j + suffix.len() as isize;
    }
}

#[cfg(test)]
mod tests {
    use super::{dictionary, stem};

    fn stemmed(word: &str) -> String {
        let units: Vec<u16> = word.encode_utf16().collect();
        String::from_utf16_lossy(&stem(&units).unwrap_or(units))
    }

    #[test]
    fn dictionary_loads_every_entry_once() {
        assert_eq!(dictionary().len(), 27_495 + 41 + 40 + 149 + 16 + 253);
    }

    #[test]
    fn krovetz_examples() {
        for (word, expected) in [
            ("italians", "italy"),
            ("calories", "calorie"),
            ("dying", "die"),
            ("immunity", "immune"),
            ("microcoded", "microcode"),
            ("backfilled", "backfill"),
            ("aides", "aide"),
        ] {
            assert_eq!(stemmed(word), expected, "{word}");
        }
    }

    #[test]
    fn leaves_non_letters_and_short_words() {
        assert_eq!(stem(&"Cats".encode_utf16().collect::<Vec<_>>()), None);
        assert_eq!(stem(&"is".encode_utf16().collect::<Vec<_>>()), None);
    }
}
