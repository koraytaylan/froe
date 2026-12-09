//! `id/IndonesianStemmer`: Tala's algorithm — particles and possessive
//! pronouns, then (optionally) derivational prefixes and suffixes, all
//! gated on the word still having more than two syllables.
//!
//! The Java object keeps its syllable count and removed-prefix flags in
//! fields, but resets both at the start of every call, so nothing carries
//! from one term to the next.

use super::buffer::{delete_n, ends_with, starts_with, unit};

const REMOVED_KE: u8 = 1;
const REMOVED_PENG: u8 = 2;
const REMOVED_DI: u8 = 4;
const REMOVED_MENG: u8 = 8;
const REMOVED_TER: u8 = 16;
const REMOVED_BER: u8 = 32;
const REMOVED_PE: u8 = 64;

/// One call's state.
struct Stemming<'a> {
    text: &'a mut [u16],
    length: usize,
    syllables: usize,
    flags: u8,
}

/// `IndonesianStemmer.stem(text, length, stemDerivational)`.
pub(super) fn stem(text: &mut [u16], length: usize, stem_derivational: bool) -> usize {
    let syllables = text[..length]
        .iter()
        .filter(|&&unit| is_vowel(unit))
        .count();
    let mut stemming = Stemming {
        text,
        length,
        syllables,
        flags: 0,
    };
    if stemming.syllables > 2 {
        stemming.remove_particle();
    }
    if stemming.syllables > 2 {
        stemming.remove_possessive_pronoun();
    }
    if stem_derivational {
        stemming.stem_derivational();
    }
    stemming.length
}

fn is_vowel(unit: u16) -> bool {
    matches!(u8::try_from(unit), Ok(b'a' | b'e' | b'i' | b'o' | b'u'))
}

impl Stemming<'_> {
    fn ends_with(&self, suffix: &str) -> bool {
        ends_with(self.text, self.length, suffix)
    }

    fn starts_with(&self, prefix: &str) -> bool {
        starts_with(self.text, self.length, prefix)
    }

    fn cut_end(&mut self, count: usize) {
        self.syllables -= 1;
        self.length -= count;
    }

    fn cut_front(&mut self, count: usize, flag: u8) {
        self.flags |= flag;
        self.syllables -= 1;
        self.length = delete_n(self.text, 0, self.length, count);
    }

    fn stem_derivational(&mut self) {
        let old_length = self.length;
        if self.syllables > 2 {
            self.remove_first_order_prefix();
        }
        if old_length == self.length {
            if self.syllables > 2 {
                self.remove_second_order_prefix();
            }
            if self.syllables > 2 {
                self.remove_suffix();
            }
            return;
        }
        let old_length = self.length;
        if self.syllables > 2 {
            self.remove_suffix();
        }
        if old_length != self.length && self.syllables > 2 {
            self.remove_second_order_prefix();
        }
    }

    fn remove_particle(&mut self) {
        if self.ends_with("kah") || self.ends_with("lah") || self.ends_with("pun") {
            self.cut_end(3);
        }
    }

    fn remove_possessive_pronoun(&mut self) {
        if self.ends_with("ku") || self.ends_with("mu") {
            self.cut_end(2);
        } else if self.ends_with("nya") {
            self.cut_end(3);
        }
    }

    /// Whether the unit at `at`, inside the word, is a vowel.
    fn vowel_at(&self, at: usize) -> bool {
        self.length > at && is_vowel(self.text[at])
    }

    fn remove_first_order_prefix(&mut self) {
        if self.starts_with("meng") {
            self.cut_front(4, REMOVED_MENG);
        } else if self.starts_with("meny") && self.vowel_at(4) {
            self.text[3] = unit('s');
            self.cut_front(3, REMOVED_MENG);
        } else if self.starts_with("men") || self.starts_with("mem") {
            self.cut_front(3, REMOVED_MENG);
        } else if self.starts_with("me") {
            self.cut_front(2, REMOVED_MENG);
        } else if self.starts_with("peng") {
            self.cut_front(4, REMOVED_PENG);
        } else if self.starts_with("peny") && self.vowel_at(4) {
            self.text[3] = unit('s');
            self.cut_front(3, REMOVED_PENG);
        } else if self.starts_with("peny") {
            self.cut_front(4, REMOVED_PENG);
        } else if self.starts_with("pen") && self.vowel_at(3) {
            self.text[2] = unit('t');
            self.cut_front(2, REMOVED_PENG);
        } else if self.starts_with("pen") || self.starts_with("pem") {
            self.cut_front(3, REMOVED_PENG);
        } else if self.starts_with("di") {
            self.cut_front(2, REMOVED_DI);
        } else if self.starts_with("ter") {
            self.cut_front(3, REMOVED_TER);
        } else if self.starts_with("ke") {
            self.cut_front(2, REMOVED_KE);
        }
    }

    fn remove_second_order_prefix(&mut self) {
        if self.starts_with("ber") || (self.length == 7 && self.starts_with("belajar")) {
            self.cut_front(3, REMOVED_BER);
        } else if self.starts_with("be")
            && self.length > 4
            && !is_vowel(self.text[2])
            && self.text[3] == unit('e')
            && self.text[4] == unit('r')
        {
            self.cut_front(2, REMOVED_BER);
        } else if self.starts_with("per") || (self.length == 7 && self.starts_with("pelajar")) {
            self.cut_front(3, 0);
        } else if self.starts_with("pe") {
            self.cut_front(2, REMOVED_PE);
        }
    }

    fn remove_suffix(&mut self) {
        let removed = |flags: u8, flag: u8| flags & flag != 0;
        let flags = self.flags;
        if self.ends_with("kan")
            && !removed(flags, REMOVED_KE)
            && !removed(flags, REMOVED_PENG)
            && !removed(flags, REMOVED_PE)
        {
            self.cut_end(3);
        } else if self.ends_with("an")
            && !removed(flags, REMOVED_DI)
            && !removed(flags, REMOVED_MENG)
            && !removed(flags, REMOVED_TER)
        {
            self.cut_end(2);
        } else if self.ends_with("i")
            && !self.ends_with("si")
            && !removed(flags, REMOVED_BER)
            && !removed(flags, REMOVED_KE)
            && !removed(flags, REMOVED_PENG)
        {
            self.cut_end(1);
        }
    }
}
