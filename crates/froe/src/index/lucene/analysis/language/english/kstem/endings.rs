//! `KStem`'s suffix steps, one method per Java routine and in its order of
//! trial within each: try a candidate root, `lookup()` it, and either stop
//! on a match or restore the word and move on.
//!
//! Each step leaves `k`, `j` and the word exactly as the Java leaves them,
//! including the restorations that rely on the builder's buffer still
//! holding characters past its length.

use super::Stemmer;

impl Stemmer {
    /// `plural()`: `-ies` to `-y` (or `-ie`), `-es` to `-e` or nothing,
    /// and a final `-s` dropped unless it follows `s` or ends `-ous`.
    pub(super) fn plural(&mut self) {
        if !self.is(self.k, b's') {
            return;
        }
        if self.ends_in("ies") {
            self.truncate(self.j + 3);
            self.k -= 1;
            if self.lookup() {
                return;
            }
            self.k += 1;
            self.push(b's');
            self.set_suffix("y");
            self.lookup();
        } else if self.ends_in("es") {
            self.plural_es();
        } else if self.length() > 3 && !self.is(self.k - 1, b's') && !self.ends_in("ous") {
            self.truncate(self.k);
            self.k -= 1;
            self.lookup();
        }
    }

    fn plural_es(&mut self) {
        self.truncate(self.j + 2);
        self.k -= 1;
        let try_e = self.j > 0 && !(self.is(self.j, b's') && self.is(self.j - 1, b's'));
        if try_e && self.lookup() {
            return;
        }
        self.truncate(self.j + 1);
        self.k -= 1;
        if self.lookup() {
            return;
        }
        self.push(b'e');
        self.k += 1;
        if !try_e {
            self.lookup();
        }
    }

    /// `pastTense()`: `-ied` to `-y`, `-ed` to `-e`, nothing, an undoubled
    /// consonant, or — the default — `-e`.
    pub(super) fn past_tense(&mut self) {
        if self.length() <= 4 {
            return;
        }
        if self.ends_in("ied") {
            self.truncate(self.j + 3);
            self.k -= 1;
            if self.lookup() {
                return;
            }
            self.k += 1;
            self.push(b'd');
            self.set_suffix("y");
            self.lookup();
            return;
        }
        if self.ends_in("ed") && self.vowel_in_stem() {
            self.past_tense_ed();
        }
    }

    fn past_tense_ed(&mut self) {
        self.truncate(self.j + 2);
        self.k = self.j + 1;
        if self.word_in_dict().is_some_and(|entry| !entry.exception) {
            return;
        }
        self.truncate(self.j + 1);
        self.k = self.j;
        if self.lookup() {
            return;
        }
        if self.double_consonant(self.k) {
            self.truncate(self.k);
            self.k -= 1;
            if self.lookup() {
                return;
            }
            self.push_unit(self.at(self.k));
            self.k += 1;
            self.lookup();
            return;
        }
        if self.is(0, b'u') && self.is(1, b'n') {
            self.push(b'e');
            self.push(b'd');
            self.k += 2;
            return;
        }
        self.truncate(self.j + 1);
        self.push(b'e');
        self.k = self.j + 1;
    }

    /// `aspect()`: `-ing` to `-e`, nothing, an undoubled consonant, or by
    /// default `-e` unless two consonants precede.
    pub(super) fn aspect(&mut self) {
        if self.length() <= 5 {
            return;
        }
        if !(self.ends_in("ing") && self.vowel_in_stem()) {
            return;
        }
        self.set(self.j + 1, b'e');
        self.truncate(self.j + 2);
        self.k = self.j + 1;
        if self.word_in_dict().is_some_and(|entry| !entry.exception) {
            return;
        }
        self.truncate(self.k);
        self.k -= 1;
        if self.lookup() {
            return;
        }
        if self.double_consonant(self.k) {
            self.k -= 1;
            self.truncate(self.k + 1);
            if self.lookup() {
                return;
            }
            self.push_unit(self.at(self.k));
            self.k += 1;
            self.lookup();
            return;
        }
        if self.j > 0 && self.is_consonant(self.j) && self.is_consonant(self.j - 1) {
            self.k = self.j;
            self.truncate(self.k + 1);
            return;
        }
        self.truncate(self.j + 1);
        self.push(b'e');
        self.k = self.j + 1;
    }

    /// `ityEndings()`: `-ity` removed, or to `-e`, `-ble`, `-ive`, `-al`.
    pub(super) fn ity_endings(&mut self) {
        let old_k = self.k;
        if !self.ends_in("ity") {
            return;
        }
        self.truncate(self.j + 1);
        self.k = self.j;
        if self.lookup() {
            return;
        }
        self.push(b'e');
        self.k = self.j + 1;
        if self.lookup() {
            return;
        }
        self.set(self.j + 1, b'i');
        self.word.append("ty");
        self.k = old_k;
        let j = self.j;
        if j > 0 && self.is(j - 1, b'i') && self.is(j, b'l') {
            self.truncate(j - 1);
            self.word.append("le");
            self.k = j;
            self.lookup();
            return;
        }
        if j > 0 && self.is(j - 1, b'i') && self.is(j, b'v') {
            self.truncate(j + 1);
            self.push(b'e');
            self.k = j + 1;
            self.lookup();
            return;
        }
        if j > 0 && self.is(j - 1, b'a') && self.is(j, b'l') {
            self.truncate(j + 1);
            self.k = j;
            self.lookup();
            return;
        }
        if self.lookup() {
            return;
        }
        self.truncate(j + 1);
        self.k = j;
    }

    /// `nceEndings()`: `-ence` / `-ance` to `-e`, or removed.
    pub(super) fn nce_endings(&mut self) {
        let old_k = self.k;
        if !self.ends_in("nce") {
            return;
        }
        let ending = self.at(self.j);
        if ending != u16::from(b'e') && ending != u16::from(b'a') {
            return;
        }
        self.truncate(self.j);
        self.push(b'e');
        self.k = self.j;
        if self.lookup() {
            return;
        }
        self.truncate(self.j);
        self.k = self.j - 1;
        if self.lookup() {
            return;
        }
        self.push_unit(ending);
        self.word.append("nce");
        self.k = old_k;
    }

    /// `nessEndings()`: `-ness` removed, a final `i` back to `y`.
    pub(super) fn ness_endings(&mut self) {
        if self.ends_in("ness") {
            self.truncate(self.j + 1);
            self.k = self.j;
            if self.is(self.j, b'i') {
                self.set(self.j, b'y');
            }
            self.lookup();
        }
    }

    /// `ismEndings()`: `-ism` removed.
    pub(super) fn ism_endings(&mut self) {
        if self.ends_in("ism") {
            self.truncate(self.j + 1);
            self.k = self.j;
            self.lookup();
        }
    }

    /// `mentEndings()`: `-ment` removed if that is a word.
    pub(super) fn ment_endings(&mut self) {
        let old_k = self.k;
        if self.ends_in("ment") {
            self.truncate(self.j + 1);
            self.k = self.j;
            if self.lookup() {
                return;
            }
            self.word.append("ment");
            self.k = old_k;
        }
    }

    /// `izeEndings()`: `-ize` removed (with an undoubled consonant), or to
    /// `-e`.
    pub(super) fn ize_endings(&mut self) {
        let old_k = self.k;
        if !self.ends_in("ize") {
            return;
        }
        let j = self.j;
        self.truncate(j + 1);
        self.k = j;
        if self.lookup() {
            return;
        }
        self.push(b'i');
        if self.double_consonant(j) {
            self.truncate(j);
            self.k = j - 1;
            if self.lookup() {
                return;
            }
            self.push_unit(self.at(j - 1));
        }
        self.truncate(j + 1);
        self.push(b'e');
        self.k = j + 1;
        if self.lookup() {
            return;
        }
        self.truncate(j + 1);
        self.word.append("ize");
        self.k = old_k;
    }

    /// `ncyEndings()`: `-ency` / `-ancy` to `-ent` / `-ant`, else `-nce`.
    pub(super) fn ncy_endings(&mut self) {
        if !self.ends_in("ncy") {
            return;
        }
        let j = self.j;
        if !(self.is(j, b'e') || self.is(j, b'a')) {
            return;
        }
        self.set(j + 2, b't');
        self.truncate(j + 3);
        self.k = j + 2;
        if self.lookup() {
            return;
        }
        self.set(j + 2, b'c');
        self.push(b'e');
        self.k = j + 3;
        self.lookup();
    }

    /// `bleEndings()`: `-able` / `-ible` removed (with an undoubled
    /// consonant), or to `-e` or `-ate`.
    pub(super) fn ble_endings(&mut self) {
        let old_k = self.k;
        if !self.ends_in("ble") {
            return;
        }
        let j = self.j;
        if !(self.is(j, b'a') || self.is(j, b'i')) {
            return;
        }
        let vowel = self.at(j);
        self.truncate(j);
        self.k = j - 1;
        if self.lookup() {
            return;
        }
        if self.double_consonant(self.k) {
            self.truncate(self.k);
            self.k -= 1;
            if self.lookup() {
                return;
            }
            self.k += 1;
            self.push_unit(self.at(self.k - 1));
        }
        self.truncate(j);
        self.push(b'e');
        self.k = j;
        if self.lookup() {
            return;
        }
        self.truncate(j);
        self.word.append("ate");
        self.k = j + 2;
        if self.lookup() {
            return;
        }
        self.truncate(j);
        self.push_unit(vowel);
        self.word.append("ble");
        self.k = old_k;
    }

    /// `icEndings()`: `-ic` to `-ical`, `-y`, `-e`, or removed.
    pub(super) fn ic_endings(&mut self) {
        if !self.ends_in("ic") {
            return;
        }
        let j = self.j;
        self.truncate(j + 3);
        self.word.append("al");
        self.k = j + 4;
        if self.lookup() {
            return;
        }
        self.set(j + 1, b'y');
        self.truncate(j + 2);
        self.k = j + 1;
        if self.lookup() {
            return;
        }
        self.set(j + 1, b'e');
        if self.lookup() {
            return;
        }
        self.truncate(j + 1);
        self.k = j;
        if self.lookup() {
            return;
        }
        self.word.append("ic");
        self.k = j + 2;
    }

    /// `ionEndings()`: `-ization` to `-ize`, `-ition`, `-ation` and
    /// `-ication` to their roots, and plain `-ion` to `-e` or removed.
    pub(super) fn ion_endings(&mut self) {
        let old_k = self.k;
        if !self.ends_in("ion") {
            return;
        }
        if self.ends_in_long("ization") {
            self.truncate(self.j + 3);
            self.push(b'e');
            self.k = self.j + 3;
            self.lookup();
            return;
        }
        if self.ends_in_long("ition") {
            if self.try_root(1, b'e') {
                return;
            }
            self.restore("ition", old_k);
        } else if self.ends_in_long("ation") && self.ation_roots(old_k) {
            return;
        }
        if self.ends_in_long("ication") {
            if self.try_root(1, b'y') {
                return;
            }
            self.restore("ication", old_k);
        }
        self.j = self.k - 3;
        if self.try_root(1, b'e') {
            return;
        }
        self.truncate(self.j + 1);
        self.k = self.j;
        if self.lookup() {
            return;
        }
        self.restore("ion", old_k);
    }

    /// `-ation` to `-ate`, `-e`, or removed; restored if none is a word.
    fn ation_roots(&mut self, old_k: isize) -> bool {
        if self.try_root(3, b'e') || self.try_root(1, b'e') {
            return true;
        }
        self.truncate(self.j + 1);
        self.k = self.j;
        if self.lookup() {
            return true;
        }
        self.restore("ation", old_k);
        false
    }

    /// Keeps `kept` characters after `j`, appends `letter`, and looks the
    /// result up.
    fn try_root(&mut self, kept: isize, letter: u8) -> bool {
        self.truncate(self.j + kept);
        self.push(letter);
        self.k = self.j + kept;
        self.lookup()
    }

    /// Puts `suffix` back after `j` and `k` back where it was.
    fn restore(&mut self, suffix: &str, old_k: isize) {
        self.truncate(self.j + 1);
        self.word.append(suffix);
        self.k = old_k;
    }

    /// `erAndOrEndings()`: `-izer` to `-ize`; `-er` / `-or` with an
    /// undoubled consonant, `-ier` to `-y`, `-eer`, or removed.
    pub(super) fn er_and_or_endings(&mut self) {
        let old_k = self.k;
        if !self.is(self.k, b'r') {
            return;
        }
        if self.ends_in("izer") {
            self.truncate(self.j + 4);
            self.k = self.j + 3;
            self.lookup();
            return;
        }
        if !(self.ends_in("er") || self.ends_in("or")) {
            return;
        }
        let j = self.j;
        let vowel = self.at(j + 1);
        if self.double_consonant(j) {
            self.truncate(j);
            self.k = j - 1;
            if self.lookup() {
                return;
            }
            self.push_unit(self.at(j - 1));
        }
        if self.is(j, b'i') {
            self.set(j, b'y');
            self.truncate(j + 1);
            self.k = j;
            if self.lookup() {
                return;
            }
            self.set(j, b'i');
            self.push(b'e');
        }
        if self.is(j, b'e') {
            self.truncate(j);
            self.k = j - 1;
            if self.lookup() {
                return;
            }
            self.push(b'e');
        }
        self.er_or_roots(vowel, old_k);
    }

    /// The tail of `erAndOrEndings()`: `-r` removed, `-er` / `-or`
    /// removed, or `-or` to `-e`; restored if none is a word.
    fn er_or_roots(&mut self, vowel: u16, old_k: isize) {
        let j = self.j;
        // May extend the word over the `e`/`o` still in the buffer.
        self.truncate(j + 2);
        self.k = j + 1;
        if self.lookup() {
            return;
        }
        self.truncate(j + 1);
        self.k = j;
        if self.lookup() {
            return;
        }
        self.push(b'e');
        self.k = j + 1;
        if self.lookup() {
            return;
        }
        self.truncate(j + 1);
        self.push_unit(vowel);
        self.push(b'r');
        self.k = old_k;
    }

    /// `lyEndings()`: `-ly` to `-le` or removed, `-ally` to `-al`, `-ably`
    /// to `-able`, `-ily` to `-y`.
    pub(super) fn ly_endings(&mut self) {
        let old_k = self.k;
        if !self.ends_in("ly") {
            return;
        }
        let j = self.j;
        self.set(j + 2, b'e');
        if self.lookup() {
            return;
        }
        self.set(j + 2, b'y');
        self.truncate(j + 1);
        self.k = j;
        if self.lookup() {
            return;
        }
        if j > 0 && self.is(j - 1, b'a') && self.is(j, b'l') {
            return;
        }
        self.word.append("ly");
        self.k = old_k;
        if j > 0 && self.is(j - 1, b'a') && self.is(j, b'b') {
            self.set(j + 2, b'e');
            self.k = j + 2;
            return;
        }
        if self.is(j, b'i') {
            self.truncate(j);
            self.push(b'y');
            self.k = j;
            if self.lookup() {
                return;
            }
            self.truncate(j);
            self.word.append("ily");
            self.k = old_k;
        }
        self.truncate(j + 1);
        self.k = j;
    }

    /// `alEndings()`: `-al` removed (with an undoubled consonant), or to
    /// `-e` or `-um`; `-ical` to `-y` or `-ic`; `-ial` removed.
    pub(super) fn al_endings(&mut self) {
        let old_k = self.k;
        if self.length() < 4 || !self.ends_in("al") {
            return;
        }
        let j = self.j;
        self.truncate(j + 1);
        self.k = j;
        if self.lookup() {
            return;
        }
        if self.double_consonant(j) {
            self.truncate(j);
            self.k = j - 1;
            if self.lookup() {
                return;
            }
            self.push_unit(self.at(j - 1));
        }
        self.truncate(j + 1);
        self.push(b'e');
        self.k = j + 1;
        if self.lookup() {
            return;
        }
        self.truncate(j + 1);
        self.word.append("um");
        self.k = j + 2;
        if self.lookup() {
            return;
        }
        self.truncate(j + 1);
        self.word.append("al");
        self.k = old_k;
        self.al_ical_or_ial(old_k);
    }

    /// The tail of `alEndings()`, with the word restored to `-al`.
    fn al_ical_or_ial(&mut self, old_k: isize) {
        let j = self.j;
        if j > 0 && self.is(j - 1, b'i') && self.is(j, b'c') {
            self.truncate(j - 1);
            self.k = j - 2;
            if self.lookup() {
                return;
            }
            self.truncate(j - 1);
            self.push(b'y');
            self.k = j - 1;
            if self.lookup() {
                return;
            }
            self.truncate(j - 1);
            self.word.append("ic");
            self.k = j;
            self.lookup();
            return;
        }
        if self.is(j, b'i') {
            self.truncate(j);
            self.k = j - 1;
            if self.lookup() {
                return;
            }
            self.word.append("ial");
            self.k = old_k;
            self.lookup();
        }
    }

    /// `iveEndings()`: `-ive` removed or to `-e`, `-ative` to `-e` or
    /// removed, and `-ive` to `-ion`.
    pub(super) fn ive_endings(&mut self) {
        let old_k = self.k;
        if !self.ends_in("ive") {
            return;
        }
        let j = self.j;
        self.truncate(j + 1);
        self.k = j;
        if self.lookup() {
            return;
        }
        self.push(b'e');
        self.k = j + 1;
        if self.lookup() {
            return;
        }
        self.truncate(j + 1);
        self.word.append("ive");
        if j > 0 && self.is(j - 1, b'a') && self.is(j, b't') {
            self.set(j - 1, b'e');
            self.truncate(j);
            self.k = j - 1;
            if self.lookup() {
                return;
            }
            self.truncate(j - 1);
            if self.lookup() {
                return;
            }
            self.word.append("ative");
            self.k = old_k;
        }
        self.set(j + 2, b'o');
        self.set(j + 3, b'n');
        if self.lookup() {
            return;
        }
        self.set(j + 2, b'v');
        self.set(j + 3, b'e');
        self.k = old_k;
    }
}
