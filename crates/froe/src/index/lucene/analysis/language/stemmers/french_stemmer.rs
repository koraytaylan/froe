//! `fr/FrenchStemmer`: the deprecated Snowball-derived French stemmer
//! behind `FrenchStemFilter` (`FrenchAnalyzer` before `LUCENE_31`).
//!
//! A term is stemmed only when every unit is a letter and at most its
//! first unit is upper-case (`Character.isLetter(char)` and
//! `isUpperCase(char)` of the image's JVM); it is then lower-cased
//! (`fr_FR`), its vowels marked (`u`, `i`, `y` between vowels become
//! `U`, `I`, `Y`), and the six steps run. The regions R0 (the whole
//! word), RV, R1 and R2 are recomputed after every change, and each rule
//! reads them as they stand when it runs, as Java's argument evaluation
//! does.

use super::jdk_text::{is_letter, is_upper_case, lower_case_with_locale};

/// Which of the stemmer's strings a rule reads.
#[derive(Clone, Copy)]
enum Region {
    R0,
    Rv,
    R1,
    R2,
}

struct French {
    word: Vec<u16>,
    rv: Option<Vec<u16>>,
    r1: Option<Vec<u16>>,
    r2: Option<Vec<u16>>,
    suite: bool,
    modified: bool,
}

/// `FrenchStemmer.stem`.
pub(super) fn stem(term: &[u16]) -> Vec<u16> {
    if !is_stemmable(term) {
        return term.to_vec();
    }
    let mut word = lower_case_with_locale(term);
    treat_vowels(&mut word);
    let mut french = French {
        word,
        rv: None,
        r1: None,
        r2: None,
        suite: false,
        modified: false,
    };
    french.set_strings();
    french.step1();
    if (!french.modified || french.suite) && french.rv.is_some() {
        french.suite = french.step2a();
        if !french.suite {
            french.step2b();
        }
    }
    if french.modified || french.suite {
        french.step3();
    } else {
        french.step4();
    }
    french.step5();
    french.step6();
    french.word
}

fn is_stemmable(term: &[u16]) -> bool {
    let mut upper = None;
    for (at, &unit) in term.iter().enumerate() {
        if !is_letter(unit) {
            return false;
        }
        if is_upper_case(unit) {
            if upper.is_some() {
                return false;
            }
            upper = Some(at);
        }
    }
    upper.is_none_or(|at| at == 0)
}

fn is_vowel(unit: u16) -> bool {
    char::from_u32(u32::from(unit)).is_some_and(|character| {
        matches!(
            character,
            'a' | 'e'
                | 'i'
                | 'o'
                | 'u'
                | 'y'
                | 'â'
                | 'à'
                | 'ë'
                | 'é'
                | 'ê'
                | 'è'
                | 'ï'
                | 'î'
                | 'ô'
                | 'ü'
                | 'ù'
                | 'û'
        )
    })
}

fn is(unit: u16, character: char) -> bool {
    u32::from(unit) == u32::from(character)
}

fn ends(value: &[u16], suffix: &str) -> bool {
    let suffix: Vec<u16> = suffix.encode_utf16().collect();
    value.ends_with(&suffix)
}

fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// `treatVowels`.
fn treat_vowels(word: &mut [u16]) {
    let last = word.len().saturating_sub(1);
    for at in 0..word.len() {
        let unit = word[at];
        let mark = if at == 0 {
            word.len() > 1 && is(unit, 'y') && is_vowel(word[1])
        } else if at == last {
            (is(unit, 'u') && is(word[at - 1], 'q')) || (is(unit, 'y') && is_vowel(word[at - 1]))
        } else {
            let (before, after) = (word[at - 1], word[at + 1]);
            match char::from_u32(u32::from(unit)) {
                Some('u') => is(before, 'q') || (is_vowel(before) && is_vowel(after)),
                Some('i') => is_vowel(before) && is_vowel(after),
                Some('y') => is_vowel(before) || is_vowel(after),
                _ => false,
            }
        };
        if mark {
            word[at] = unit - 0x20;
        }
    }
}

/// `retrieveR`: after the first non-vowel that follows the first vowel.
fn retrieve_r(value: &[u16]) -> Option<Vec<u16>> {
    let vowel = value.iter().position(|&unit| is_vowel(unit))?;
    let consonant = vowel + value[vowel..].iter().position(|&unit| !is_vowel(unit))?;
    (consonant + 1 < value.len()).then(|| value[consonant + 1..].to_vec())
}

/// `retrieveRV`.
fn retrieve_rv(value: &[u16]) -> Option<Vec<u16>> {
    if value.len() <= 3 {
        return None;
    }
    if is_vowel(value[0]) && is_vowel(value[1]) {
        return Some(value[3..].to_vec());
    }
    let vowel = (1..value.len())
        .find(|&at| is_vowel(value[at]))
        .unwrap_or(0);
    (vowel + 1 < value.len()).then(|| value[vowel + 1..].to_vec())
}

impl French {
    fn set_strings(&mut self) {
        self.rv = retrieve_rv(&self.word);
        self.r1 = retrieve_r(&self.word);
        self.r2 = self.r1.as_deref().and_then(retrieve_r);
    }

    fn region(&self, region: Region) -> Option<Vec<u16>> {
        match region {
            Region::R0 => Some(self.word.clone()),
            Region::Rv => self.rv.clone(),
            Region::R1 => self.r1.clone(),
            Region::R2 => self.r2.clone(),
        }
    }

    fn cut(&mut self, units: usize) {
        self.word.truncate(self.word.len() - units);
    }

    /// Cuts `units` and appends `replacement`, then recomputes the regions.
    fn rewrite(&mut self, units: usize, replacement: &str) {
        self.cut(units);
        self.word.extend(replacement.encode_utf16());
        self.modified = true;
        self.set_strings();
    }

    fn step1(&mut self) {
        use Region::{R0, R1, R2, Rv};
        let suffixes = [
            "ances", "iqUes", "ismes", "ables", "istes", "ance", "iqUe", "isme", "able", "iste",
        ];
        self.delete_from(R2, &suffixes);
        self.replace_from(R2, &["logies", "logie"], "log");
        self.replace_from(R2, &["usions", "utions", "usion", "ution"], "u");
        self.replace_from(R2, &["ences", "ence"], "ent");
        let search = ["atrices", "ateurs", "ations", "atrice", "ateur", "ation"];
        self.delete_but_suffix_else_replace(R2, &search, ("ic", true), (R0, "iqU"));
        let ement = ["ements", "ement"];
        self.delete_but_suffix_else_replace(R2, &ement, ("eus", false), (R0, "eux"));
        for prefix in ["ativ", "iv", "abl", "iqU"] {
            self.delete_but_suffix(R2, &ement, prefix, false);
        }
        self.delete_if_vowel_before(R1, &["issements", "issement"], false, R0);
        self.delete_from(Rv, &ement);
        let ite = ["ités", "ité"];
        self.delete_but_suffix_else_replace(R2, &ite, ("abil", false), (R0, "abl"));
        self.delete_but_suffix_else_replace(R2, &ite, ("ic", false), (R0, "iqU"));
        self.delete_but_suffix(R2, &ite, "iv", true);
        let other = ["ifs", "ives", "if", "ive"];
        self.delete_but_suffix_else_replace(R2, &other, ("icat", false), (R0, "iqU"));
        self.delete_but_suffix_else_replace(R2, &other, ("at", true), (R2, "iqU"));
        self.replace_from(R0, &["eaux"], "eau");
        self.replace_from(R1, &["aux"], "al");
        self.delete_but_suffix_else_replace(R2, &["euses", "euse"], ("", true), (R1, "eux"));
        self.delete_from(R2, &["eux"]);
        if self.replace_from(Rv, &["amment"], "ant") {
            self.suite = true;
        }
        if self.replace_from(Rv, &["emment"], "ent") {
            self.suite = true;
        }
        if self.delete_if_vowel_before(Rv, &["ments", "ment"], true, Rv) {
            self.suite = true;
        }
    }

    fn step2a(&mut self) -> bool {
        let search = [
            "îmes", "îtes", "iraIent", "irait", "irais", "irai", "iras", "ira", "irent", "iriez",
            "irez", "irions", "irons", "iront", "issaIent", "issais", "issantes", "issante",
            "issants", "issant", "issait", "issais", "issions", "issons", "issiez", "issez",
            "issent", "isses", "isse", "ir", "is", "ît", "it", "ies", "ie", "i",
        ];
        self.delete_if_vowel_before(Region::Rv, &search, false, Region::Rv)
    }

    fn step2b(&mut self) {
        let suffixes = [
            "eraIent", "erais", "erait", "erai", "eras", "erions", "eriez", "erons", "eront",
            "erez", "èrent", "era", "ées", "iez", "ée", "és", "er", "ez", "é",
        ];
        self.delete_from(Region::Rv, &suffixes);
        let search = [
            "assions", "assiez", "assent", "asses", "asse", "aIent", "antes", "aIent", "Aient",
            "ante", "âmes", "âtes", "ants", "ant", "ait", "aît", "ais", "Ait", "Aît", "Ais", "ât",
            "as", "ai", "Ai", "a",
        ];
        self.delete_but_suffix(Region::Rv, &search, "e", true);
        self.delete_from(Region::R2, &["ions"]);
    }

    fn step3(&mut self) {
        let Some(&last) = self.word.last() else {
            return;
        };
        let replacement = if is(last, 'Y') {
            b'i'
        } else if is(last, 'ç') {
            b'c'
        } else {
            return;
        };
        let end = self.word.len() - 1;
        self.word[end] = u16::from(replacement);
        self.set_strings();
    }

    fn step4(&mut self) {
        let len = self.word.len();
        if len > 1 && is(self.word[len - 1], 's') {
            let before = self.word[len - 2];
            if !['a', 'i', 'o', 'u', 'è', 's']
                .iter()
                .any(|&c| is(before, c))
            {
                self.cut(1);
                self.set_strings();
            }
        }
        if !self.delete_if_preceded(Region::R2, "ion", Region::Rv, "s") {
            self.delete_if_preceded(Region::R2, "ion", Region::Rv, "t");
        }
        self.replace_from(Region::Rv, &["Ière", "ière", "Ier", "ier"], "i");
        self.delete_from(Region::Rv, &["e"]);
        self.delete_if_preceded(Region::Rv, "ë", Region::R0, "gu");
    }

    fn step5(&mut self) {
        if ["enn", "onn", "ett", "ell", "eill"]
            .iter()
            .any(|ending| ends(&self.word, ending))
        {
            self.cut(1);
            self.set_strings();
        }
    }

    /// `step6`: an `é` or `è` before only consonants at the end becomes `e`.
    fn step6(&mut self) {
        let mut seen_consonant = false;
        for at in (0..self.word.len()).rev() {
            let unit = self.word[at];
            if is_vowel(unit) {
                if (is(unit, 'é') || is(unit, 'è')) && seen_consonant {
                    self.word[at] = u16::from(b'e');
                }
                return;
            }
            seen_consonant = true;
        }
    }

    /// `deleteFromIfPrecededIn`, for its single-suffix uses.
    fn delete_if_preceded(
        &mut self,
        source: Region,
        search: &str,
        from: Region,
        prefix: &str,
    ) -> bool {
        let Some(source) = self.region(source) else {
            return false;
        };
        let preceded = self
            .region(from)
            .is_some_and(|from| ends(&from, &format!("{prefix}{search}")));
        if ends(&source, search) && preceded {
            self.cut(length(search));
            self.set_strings();
            return true;
        }
        false
    }

    /// `deleteFromIfTestVowelBeforeIn`.
    fn delete_if_vowel_before(
        &mut self,
        source: Region,
        search: &[&str],
        vowel: bool,
        from: Region,
    ) -> bool {
        let (Some(source), Some(from)) = (self.region(source), self.region(from)) else {
            return false;
        };
        for suffix in search {
            let units = length(suffix);
            if ends(&source, suffix)
                && units < from.len()
                && is_vowel(self.word[self.word.len() - units - 1]) == vowel
            {
                self.rewrite(units, "");
                return true;
            }
        }
        false
    }

    /// `deleteButSuffixFrom`.
    fn delete_but_suffix(&mut self, source: Region, search: &[&str], prefix: &str, without: bool) {
        let Some(source) = self.region(source) else {
            return;
        };
        for suffix in search {
            if ends(&source, &format!("{prefix}{suffix}")) {
                self.rewrite(length(prefix) + length(suffix), "");
                return;
            }
            if without && ends(&source, suffix) {
                self.rewrite(length(suffix), "");
                return;
            }
        }
    }

    /// `deleteButSuffixFromElseReplace`.
    fn delete_but_suffix_else_replace(
        &mut self,
        source: Region,
        search: &[&str],
        (prefix, without): (&str, bool),
        (from, replacement): (Region, &str),
    ) {
        let Some(source) = self.region(source) else {
            return;
        };
        let from = self.region(from);
        for suffix in search {
            let whole = format!("{prefix}{suffix}");
            if ends(&source, &whole) {
                self.rewrite(length(&whole), "");
                return;
            }
            if from.as_deref().is_some_and(|from| ends(from, &whole)) {
                self.rewrite(length(&whole), replacement);
                return;
            }
            if without && ends(&source, suffix) {
                self.rewrite(length(suffix), "");
                return;
            }
        }
    }

    /// `replaceFrom`.
    fn replace_from(&mut self, source: Region, search: &[&str], replacement: &str) -> bool {
        let Some(source) = self.region(source) else {
            return false;
        };
        match search.iter().find(|suffix| ends(&source, suffix)) {
            Some(suffix) => {
                self.rewrite(length(suffix), replacement);
                true
            }
            None => false,
        }
    }

    /// `deleteFrom`.
    fn delete_from(&mut self, source: Region, search: &[&str]) {
        let Some(source) = self.region(source) else {
            return;
        };
        if let Some(suffix) = search.iter().find(|suffix| ends(&source, suffix)) {
            self.rewrite(length(suffix), "");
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
    fn stems_lucene_examples() {
        assert_eq!(stemmed("habitable"), "habit");
        assert_eq!(stemmed("Formation"), "format");
        assert_eq!(stemmed("formAtion"), "formAtion");
    }
}
