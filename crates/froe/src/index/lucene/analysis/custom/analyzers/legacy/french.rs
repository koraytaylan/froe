//! `FrenchStemmer` (Lucene 4.7.2 `analysis/fr/FrenchStemmer.java`,
//! deprecated): the pre-3.1 French stemmer, on UTF-16 units as Java's
//! `StringBuilder` holds them.

use super::super::super::error::AnalysisResult;
use super::super::super::jdk_character::{is_letter, is_upper_case};
use super::lower_case::java_lower_case;

/// The regions a step reads, as the stemmer's fields name them.
#[derive(Clone, Copy)]
enum Region {
    /// `R0`, the whole buffer.
    Whole,
    /// `RV`.
    Rv,
    /// `R1`.
    R1,
    /// `R2`.
    R2,
}

/// `text` as UTF-16.
fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// `String.endsWith` over units.
fn ends_with(source: &[u16], suffix: &[u16]) -> bool {
    source.len() >= suffix.len() && source[source.len() - suffix.len()..] == *suffix
}

/// `prefix + suffix` as UTF-16.
fn joined(prefix: &str, suffix: &str) -> Vec<u16> {
    units(&format!("{prefix}{suffix}"))
}

/// `FrenchStemmer.isVowel`.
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

/// Whether `unit` is the ASCII `character`.
fn is(unit: u16, character: u8) -> bool {
    unit == u16::from(character)
}

/// `FrenchStemmer.isStemmable`: letters only, upper case at most at the
/// start.
fn is_stemmable(term: &[u16]) -> bool {
    let mut upper = false;
    let mut first = None;
    for (index, &unit) in term.iter().enumerate() {
        if !is_letter(u32::from(unit)) {
            return false;
        }
        if is_upper_case(u32::from(unit)) {
            if upper {
                return false;
            }
            first = Some(index);
            upper = true;
        }
    }
    first.is_none_or(|index| index == 0)
}

/// `FrenchStemmer.retrieveR`: what follows the first consonant after the
/// first vowel, if anything does.
fn retrieve_r(buffer: &[u16]) -> Option<Vec<u16>> {
    let vowel = buffer.iter().position(|&unit| is_vowel(unit))?;
    let consonant = buffer[vowel..]
        .iter()
        .position(|&unit| !is_vowel(unit))
        .map(|offset| vowel + offset)?;
    (consonant + 1 < buffer.len()).then(|| buffer[consonant + 1..].to_vec())
}

/// `FrenchStemmer.retrieveRV`.
fn retrieve_rv(buffer: &[u16]) -> Option<Vec<u16>> {
    let length = buffer.len();
    if length <= 3 {
        return None;
    }
    if is_vowel(buffer[0]) && is_vowel(buffer[1]) {
        return Some(buffer[3..].to_vec());
    }
    let position = buffer[1..]
        .iter()
        .position(|&unit| is_vowel(unit))
        .map_or(0, |offset| offset + 1);
    (position + 1 < length).then(|| buffer[position + 1..].to_vec())
}

/// `FrenchStemmer.treatVowels`: marks the `u`, `i` and `y` that act as
/// consonants by upper-casing them, in place and left to right.
fn treat_vowels(buffer: &mut [u16]) {
    let length = buffer.len();
    for index in 0..length {
        let unit = buffer[index];
        if index == 0 {
            if length > 1 && is(unit, b'y') && is_vowel(buffer[1]) {
                buffer[0] = u16::from(b'Y');
            }
        } else if index == length - 1 {
            if is(unit, b'u') && is(buffer[index - 1], b'q') {
                buffer[index] = u16::from(b'U');
            }
            if is(unit, b'y') && is_vowel(buffer[index - 1]) {
                buffer[index] = u16::from(b'Y');
            }
        } else {
            let before = buffer[index - 1];
            let after = buffer[index + 1];
            if is(unit, b'u') && (is(before, b'q') || (is_vowel(before) && is_vowel(after))) {
                buffer[index] = u16::from(b'U');
            }
            if is(unit, b'i') && is_vowel(before) && is_vowel(after) {
                buffer[index] = u16::from(b'I');
            }
            if is(unit, b'y') && (is_vowel(before) || is_vowel(after)) {
                buffer[index] = u16::from(b'Y');
            }
        }
    }
}

/// `FrenchStemmer`'s state over one term.
#[derive(Default)]
pub(crate) struct FrenchStemmer {
    buffer: Vec<u16>,
    r0: Vec<u16>,
    rv: Option<Vec<u16>>,
    r1: Option<Vec<u16>>,
    r2: Option<Vec<u16>>,
    suite: bool,
    modified: bool,
}

impl FrenchStemmer {
    /// `FrenchStemmer.stem(term)`.
    pub(crate) fn stem(&mut self, term: &[u16]) -> AnalysisResult<Vec<u16>> {
        if !is_stemmable(term) {
            return Ok(term.to_vec());
        }
        self.buffer = java_lower_case(term)?;
        self.modified = false;
        self.suite = false;
        treat_vowels(&mut self.buffer);
        self.set_strings();
        self.step1();
        if (!self.modified || self.suite) && self.rv.is_some() {
            self.suite = self.step2a();
            if !self.suite {
                self.step2b();
            }
        }
        if self.modified || self.suite {
            self.step3();
        } else {
            self.step4();
        }
        self.step5();
        self.step6();
        Ok(self.buffer.clone())
    }

    /// `setStrings()`: the regions of the current buffer.
    fn set_strings(&mut self) {
        self.r0 = self.buffer.clone();
        self.rv = retrieve_rv(&self.buffer);
        self.r1 = retrieve_r(&self.buffer);
        self.r2 = self.r1.as_deref().and_then(retrieve_r);
    }

    /// The region's current value, as a Java argument captures it.
    fn region(&self, region: Region) -> Option<Vec<u16>> {
        match region {
            Region::Whole => Some(self.r0.clone()),
            Region::Rv => self.rv.clone(),
            Region::R1 => self.r1.clone(),
            Region::R2 => self.r2.clone(),
        }
    }

    /// Drops the last `count` units and recomputes the regions.
    fn cut(&mut self, count: usize) {
        self.buffer.truncate(self.buffer.len() - count);
        self.modified = true;
        self.set_strings();
    }

    /// Replaces the last `count` units by `replacement`.
    fn replace_end(&mut self, count: usize, replacement: &str) {
        self.buffer.truncate(self.buffer.len() - count);
        self.buffer.extend(replacement.encode_utf16());
        self.modified = true;
        self.set_strings();
    }

    /// `step1()`: the standard suffixes.
    fn step1(&mut self) {
        use Region::{R1, R2, Rv, Whole};
        const SUFFIXES: [&str; 10] = [
            "ances", "iqUes", "ismes", "ables", "istes", "ance", "iqUe", "isme", "able", "iste",
        ];
        const EMENT: [&str; 2] = ["ements", "ement"];
        const ITE: [&str; 2] = ["ités", "ité"];
        const AUTRE: [&str; 4] = ["ifs", "ives", "if", "ive"];
        self.delete_from(R2, &SUFFIXES);
        self.replace_from(R2, &["logies", "logie"], "log");
        self.replace_from(R2, &["usions", "utions", "usion", "ution"], "u");
        self.replace_from(R2, &["ences", "ence"], "ent");
        let search = ["atrices", "ateurs", "ations", "atrice", "ateur", "ation"];
        self.delete_but_suffix_else_replace(R2, &search, "ic", true, Some(Whole), "iqU");
        self.delete_but_suffix_else_replace(R2, &EMENT, "eus", false, Some(Whole), "eux");
        for prefix in ["ativ", "iv", "abl", "iqU"] {
            self.delete_but_suffix_from(R2, &EMENT, prefix, false);
        }
        self.delete_if_vowel_before(Some(R1), &["issements", "issement"], false, Some(Whole));
        self.delete_from(Rv, &EMENT);
        self.delete_but_suffix_else_replace(R2, &ITE, "abil", false, Some(Whole), "abl");
        self.delete_but_suffix_else_replace(R2, &ITE, "ic", false, Some(Whole), "iqU");
        self.delete_but_suffix_from(R2, &ITE, "iv", true);
        self.delete_but_suffix_else_replace(R2, &AUTRE, "icat", false, Some(Whole), "iqU");
        self.delete_but_suffix_else_replace(R2, &AUTRE, "at", true, Some(R2), "iqU");
        self.replace_from(Whole, &["eaux"], "eau");
        self.replace_from(R1, &["aux"], "al");
        self.delete_but_suffix_else_replace(R2, &["euses", "euse"], "", true, Some(R1), "eux");
        self.delete_from(R2, &["eux"]);
        if self.replace_from(Rv, &["amment"], "ant") {
            self.suite = true;
        }
        if self.replace_from(Rv, &["emment"], "ent") {
            self.suite = true;
        }
        if self.delete_if_vowel_before(Some(Rv), &["ments", "ment"], true, Some(Rv)) {
            self.suite = true;
        }
    }

    /// `step2a()`: the verb suffixes beginning with `i`.
    fn step2a(&mut self) -> bool {
        const SEARCH: [&str; 36] = [
            "îmes", "îtes", "iraIent", "irait", "irais", "irai", "iras", "ira", "irent", "iriez",
            "irez", "irions", "irons", "iront", "issaIent", "issais", "issantes", "issante",
            "issants", "issant", "issait", "issais", "issions", "issons", "issiez", "issez",
            "issent", "isses", "isse", "ir", "is", "ît", "it", "ies", "ie", "i",
        ];
        self.delete_if_vowel_before(Some(Region::Rv), &SEARCH, false, Some(Region::Rv))
    }

    /// `step2b()`: the other verb suffixes.
    fn step2b(&mut self) {
        const SUFFIXES: [&str; 19] = [
            "eraIent", "erais", "erait", "erai", "eras", "erions", "eriez", "erons", "eront",
            "erez", "èrent", "era", "ées", "iez", "ée", "és", "er", "ez", "é",
        ];
        const SEARCH: [&str; 25] = [
            "assions", "assiez", "assent", "asses", "asse", "aIent", "antes", "aIent", "Aient",
            "ante", "âmes", "âtes", "ants", "ant", "ait", "aît", "ais", "Ait", "Aît", "Ais", "ât",
            "as", "ai", "Ai", "a",
        ];
        self.delete_from(Region::Rv, &SUFFIXES);
        self.delete_but_suffix_from(Region::Rv, &SEARCH, "e", true);
        self.delete_from(Region::R2, &["ions"]);
    }

    /// `step3()`: a final `Y` or `ç`.
    fn step3(&mut self) {
        let Some(&last) = self.buffer.last() else {
            return;
        };
        let replacement = if is(last, b'Y') {
            u16::from(b'i')
        } else if last == 0x00e7 {
            u16::from(b'c')
        } else {
            return;
        };
        let end = self.buffer.len() - 1;
        self.buffer[end] = replacement;
        self.set_strings();
    }

    /// `step4()`: the residual suffixes.
    fn step4(&mut self) {
        let length = self.buffer.len();
        if length > 1 && is(self.buffer[length - 1], b's') {
            let before = self.buffer[length - 2];
            if !"aiouès".encode_utf16().any(|unit| unit == before) {
                self.buffer.truncate(length - 1);
                self.set_strings();
            }
        }
        if !self.delete_if_preceded(Region::R2, &["ion"], Region::Rv, "s") {
            self.delete_if_preceded(Region::R2, &["ion"], Region::Rv, "t");
        }
        self.replace_from(Region::Rv, &["Ière", "ière", "Ier", "ier"], "i");
        self.delete_from(Region::Rv, &["e"]);
        self.delete_if_preceded(Region::Rv, &["ë"], Region::Whole, "gu");
    }

    /// `step5()`: undoubles `enn`, `onn`, `ett`, `ell` and `eill`.
    fn step5(&mut self) {
        let doubled = ["enn", "onn", "ett", "ell", "eill"]
            .iter()
            .any(|ending| ends_with(&self.r0, &units(ending)));
        if doubled {
            self.buffer.pop();
            self.set_strings();
        }
    }

    /// `step6()`: un-accents an `é` or `è` before the final consonants.
    fn step6(&mut self) {
        let mut seen_vowel = false;
        let mut seen_consonant = false;
        let mut position = None;
        for (index, &unit) in self.r0.iter().enumerate().rev() {
            if is_vowel(unit) {
                if !seen_vowel && (unit == 0x00e9 || unit == 0x00e8) {
                    position = Some(index);
                    break;
                }
                seen_vowel = true;
            } else if seen_vowel {
                break;
            } else {
                seen_consonant = true;
            }
        }
        if let Some(index) = position
            && seen_consonant
            && !seen_vowel
        {
            self.buffer[index] = u16::from(b'e');
        }
    }

    /// `deleteFromIfPrecededIn`.
    fn delete_if_preceded(
        &mut self,
        source: Region,
        search: &[&str],
        from: Region,
        prefix: &str,
    ) -> bool {
        let (Some(source), from) = (self.region(source), self.region(from)) else {
            return false;
        };
        for suffix in search {
            let suffix_units = units(suffix);
            if ends_with(&source, &suffix_units)
                && from
                    .as_deref()
                    .is_some_and(|from| ends_with(from, &joined(prefix, suffix)))
            {
                self.buffer.truncate(self.buffer.len() - suffix_units.len());
                self.set_strings();
                return true;
            }
        }
        false
    }

    /// `deleteFromIfTestVowelBeforeIn`.
    fn delete_if_vowel_before(
        &mut self,
        source: Option<Region>,
        search: &[&str],
        vowel: bool,
        from: Option<Region>,
    ) -> bool {
        let source = source.and_then(|region| self.region(region));
        let from = from.and_then(|region| self.region(region));
        let (Some(source), Some(from)) = (source, from) else {
            return false;
        };
        for suffix in search {
            let suffix_units = units(suffix);
            if ends_with(&source, &suffix_units) && suffix_units.len() < from.len() {
                let before = self.buffer[self.buffer.len() - (suffix_units.len() + 1)];
                if is_vowel(before) == vowel {
                    self.cut(suffix_units.len());
                    return true;
                }
            }
        }
        false
    }

    /// `deleteButSuffixFrom`.
    fn delete_but_suffix_from(
        &mut self,
        source: Region,
        search: &[&str],
        prefix: &str,
        without: bool,
    ) {
        let Some(source) = self.region(source) else {
            return;
        };
        for suffix in search {
            let whole = joined(prefix, suffix);
            if ends_with(&source, &whole) {
                self.cut(whole.len());
                return;
            }
            let suffix_units = units(suffix);
            if without && ends_with(&source, &suffix_units) {
                self.cut(suffix_units.len());
                return;
            }
        }
    }

    /// `deleteButSuffixFromElseReplace`.
    fn delete_but_suffix_else_replace(
        &mut self,
        source: Region,
        search: &[&str],
        prefix: &str,
        without: bool,
        from: Option<Region>,
        replacement: &str,
    ) {
        let Some(source) = self.region(source) else {
            return;
        };
        let from = from.and_then(|region| self.region(region));
        for suffix in search {
            let whole = joined(prefix, suffix);
            if ends_with(&source, &whole) {
                self.cut(whole.len());
                return;
            }
            if from.as_deref().is_some_and(|from| ends_with(from, &whole)) {
                self.replace_end(whole.len(), replacement);
                return;
            }
            let suffix_units = units(suffix);
            if without && ends_with(&source, &suffix_units) {
                self.cut(suffix_units.len());
                return;
            }
        }
    }

    /// `replaceFrom`.
    fn replace_from(&mut self, source: Region, search: &[&str], replacement: &str) -> bool {
        let Some(source) = self.region(source) else {
            return false;
        };
        for suffix in search {
            let suffix_units = units(suffix);
            if ends_with(&source, &suffix_units) {
                self.replace_end(suffix_units.len(), replacement);
                return true;
            }
        }
        false
    }

    /// `deleteFrom`.
    fn delete_from(&mut self, source: Region, search: &[&str]) {
        let Some(source) = self.region(source) else {
            return;
        };
        for suffix in search {
            let suffix_units = units(suffix);
            if ends_with(&source, &suffix_units) {
                self.cut(suffix_units.len());
                return;
            }
        }
    }
}
