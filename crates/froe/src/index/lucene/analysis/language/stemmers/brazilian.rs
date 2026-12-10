//! `br/BrazilianStemmer`: the Brazilian Portuguese stemmer of
//! `BrazilianStemFilter`, working on Java strings.
//!
//! The term is lower-cased (`pt_BR`), stripped of its accents, and
//! trimmed of one leading and one trailing punctuation mark into "CT";
//! regions R1, R2 and RV are computed **once** from that CT and never
//! updated as suffixes come off. Three of Java's slips are behaviour and
//! are kept: the `-logias` rule computes its replacement and throws it
//! away (yet reports a change), the verb rule for `-ira` in step 2 removes
//! `-ava` (so changes nothing, yet reports a change), and `-areis` and
//! `-iu` are listed twice.

use super::buffer::{unit, unit_char};
use super::jdk_text::{is_letter, lower_case_with_locale};

/// Which region a step-1 suffix must also end.
#[derive(Clone, Copy)]
enum Region {
    R1,
    R2,
    Rv,
}

/// How a step-1 rule rewrites CT.
#[derive(Clone, Copy)]
enum Action {
    Remove,
    Replace(&'static str),
    /// `-logias`: nothing, though the step still counts as done.
    Nothing,
}

/// Step 1, in Java's order: (suffix, region, action). The `-ira`/`-iras`
/// rules additionally need the suffix preceded by `e` in CT.
const STEP1: [(&str, Region, Action); 41] = [
    ("uciones", Region::R2, Action::Replace("u")),
    ("imentos", Region::R2, Action::Remove),
    ("amentos", Region::R2, Action::Remove),
    ("adores", Region::R2, Action::Remove),
    ("adoras", Region::R2, Action::Remove),
    ("logias", Region::R2, Action::Nothing),
    ("encias", Region::R2, Action::Replace("ente")),
    ("amente", Region::R1, Action::Remove),
    ("idades", Region::R2, Action::Remove),
    ("acoes", Region::R2, Action::Remove),
    ("imento", Region::R2, Action::Remove),
    ("amento", Region::R2, Action::Remove),
    ("adora", Region::R2, Action::Remove),
    ("ismos", Region::R2, Action::Remove),
    ("istas", Region::R2, Action::Remove),
    ("logia", Region::R2, Action::Replace("log")),
    ("ucion", Region::R2, Action::Replace("u")),
    ("encia", Region::R2, Action::Replace("ente")),
    ("mente", Region::R2, Action::Remove),
    ("idade", Region::R2, Action::Remove),
    ("acao", Region::R2, Action::Remove),
    ("ezas", Region::R2, Action::Remove),
    ("icos", Region::R2, Action::Remove),
    ("icas", Region::R2, Action::Remove),
    ("ismo", Region::R2, Action::Remove),
    ("avel", Region::R2, Action::Remove),
    ("ivel", Region::R2, Action::Remove),
    ("ista", Region::R2, Action::Remove),
    ("osos", Region::R2, Action::Remove),
    ("osas", Region::R2, Action::Remove),
    ("ador", Region::R2, Action::Remove),
    ("ivas", Region::R2, Action::Remove),
    ("ivos", Region::R2, Action::Remove),
    ("iras", Region::Rv, Action::Replace("ir")),
    ("eza", Region::R2, Action::Remove),
    ("ico", Region::R2, Action::Remove),
    ("ica", Region::R2, Action::Remove),
    ("oso", Region::R2, Action::Remove),
    ("osa", Region::R2, Action::Remove),
    ("iva", Region::R2, Action::Remove),
    ("ivo", Region::R2, Action::Remove),
];

/// Step 2, in Java's order: (suffix RV must end with, suffix removed from
/// CT). Only the `-ira` slip has two different strings.
const STEP2: [(&str, &str); 100] = [
    ("issemos", "issemos"),
    ("essemos", "essemos"),
    ("assemos", "assemos"),
    ("ariamos", "ariamos"),
    ("eriamos", "eriamos"),
    ("iriamos", "iriamos"),
    ("iremos", "iremos"),
    ("eremos", "eremos"),
    ("aremos", "aremos"),
    ("avamos", "avamos"),
    ("iramos", "iramos"),
    ("eramos", "eramos"),
    ("aramos", "aramos"),
    ("asseis", "asseis"),
    ("esseis", "esseis"),
    ("isseis", "isseis"),
    ("arieis", "arieis"),
    ("erieis", "erieis"),
    ("irieis", "irieis"),
    ("irmos", "irmos"),
    ("iamos", "iamos"),
    ("armos", "armos"),
    ("ermos", "ermos"),
    ("areis", "areis"),
    ("ereis", "ereis"),
    ("ireis", "ireis"),
    ("asses", "asses"),
    ("esses", "esses"),
    ("isses", "isses"),
    ("astes", "astes"),
    ("assem", "assem"),
    ("essem", "essem"),
    ("issem", "issem"),
    ("ardes", "ardes"),
    ("erdes", "erdes"),
    ("irdes", "irdes"),
    ("ariam", "ariam"),
    ("eriam", "eriam"),
    ("iriam", "iriam"),
    ("arias", "arias"),
    ("erias", "erias"),
    ("irias", "irias"),
    ("estes", "estes"),
    ("istes", "istes"),
    ("areis", "areis"),
    ("aveis", "aveis"),
    ("aria", "aria"),
    ("eria", "eria"),
    ("iria", "iria"),
    ("asse", "asse"),
    ("esse", "esse"),
    ("isse", "isse"),
    ("aste", "aste"),
    ("este", "este"),
    ("iste", "iste"),
    ("arei", "arei"),
    ("erei", "erei"),
    ("irei", "irei"),
    ("aram", "aram"),
    ("eram", "eram"),
    ("iram", "iram"),
    ("avam", "avam"),
    ("arem", "arem"),
    ("erem", "erem"),
    ("irem", "irem"),
    ("ando", "ando"),
    ("endo", "endo"),
    ("indo", "indo"),
    ("arao", "arao"),
    ("erao", "erao"),
    ("irao", "irao"),
    ("adas", "adas"),
    ("idas", "idas"),
    ("aras", "aras"),
    ("eras", "eras"),
    ("iras", "iras"),
    ("avas", "avas"),
    ("ares", "ares"),
    ("eres", "eres"),
    ("ires", "ires"),
    ("ados", "ados"),
    ("idos", "idos"),
    ("amos", "amos"),
    ("emos", "emos"),
    ("imos", "imos"),
    ("iras", "iras"),
    ("ieis", "ieis"),
    ("ada", "ada"),
    ("ida", "ida"),
    ("ara", "ara"),
    ("era", "era"),
    ("ira", "ava"),
    ("iam", "iam"),
    ("ado", "ado"),
    ("ido", "ido"),
    ("ias", "ias"),
    ("ais", "ais"),
    ("eis", "eis"),
    ("ira", "ira"),
    ("ear", "ear"),
];

/// Step 2's two-letter endings, after the table above.
const STEP2_SHORT: [&str; 14] = [
    "ia", "ei", "am", "em", "ar", "er", "ir", "as", "es", "is", "eu", "iu", "iu", "ou",
];

/// The stemmer's state for one term: CT and its three regions.
struct Brazilian {
    ct: Vec<u16>,
    r1: Option<Vec<u16>>,
    r2: Option<Vec<u16>>,
    rv: Option<Vec<u16>>,
}

/// `BrazilianStemmer.stem`: `None` where Java returns `null` (a CT
/// shorter than three or longer than twenty-nine units), which leaves the
/// term alone.
pub(super) fn stem(term: &[u16]) -> Option<Vec<u16>> {
    let ct = create_ct(term);
    if ct.len() >= 30 || ct.len() <= 2 {
        return None;
    }
    if !ct.iter().all(|&unit| is_letter(unit)) {
        return Some(ct);
    }
    let r1 = region_after_vowel_consonant(Some(&ct));
    let r2 = region_after_vowel_consonant(r1.as_deref());
    let rv = rv(&ct);
    let mut stemming = Brazilian { ct, r1, r2, rv };
    let altered = stemming.step1() || stemming.step2();
    if altered {
        stemming.step3();
    } else {
        stemming.step4();
    }
    stemming.step5();
    Some(stemming.ct)
}

fn is_vowel(unit: u16) -> bool {
    matches!(u8::try_from(unit), Ok(b'a' | b'e' | b'i' | b'o' | b'u'))
}

/// `suffix(value, suffix)`, with Java's `null` as `None`.
fn has_suffix(value: Option<&[u16]>, suffix: &str) -> bool {
    value.is_some_and(|value| {
        let suffix: Vec<u16> = suffix.encode_utf16().collect();
        value.ends_with(&suffix)
    })
}

/// `removeSuffix`.
fn remove_suffix(value: &mut Vec<u16>, suffix: &str) {
    if has_suffix(Some(value), suffix) {
        value.truncate(value.len() - suffix.encode_utf16().count());
    }
}

/// `suffixPreceded(value, suffix, preceded)`.
fn suffix_preceded(value: Option<&[u16]>, suffix: &str, preceded: &str) -> bool {
    value.is_some_and(|value| {
        if !has_suffix(Some(value), suffix) {
            return false;
        }
        let rest = &value[..value.len() - suffix.encode_utf16().count()];
        has_suffix(Some(rest), preceded)
    })
}

/// `changeTerm` and the punctuation trimming of `createCT`.
fn create_ct(term: &[u16]) -> Vec<u16> {
    let mut ct: Vec<u16> = lower_case_with_locale(term)
        .into_iter()
        .map(|original| {
            let folded = match unit_char(original) {
                'á' | 'â' | 'ã' => 'a',
                'é' | 'ê' => 'e',
                'í' => 'i',
                'ó' | 'ô' | 'õ' => 'o',
                'ú' | 'ü' => 'u',
                'ç' => 'c',
                'ñ' => 'n',
                _ => return original,
            };
            unit(folded)
        })
        .collect();
    if ct.len() < 2 {
        return ct;
    }
    if matches!(
        unit_char(ct[0]),
        '"' | '\'' | '-' | ',' | ';' | '.' | '?' | '!'
    ) {
        ct.remove(0);
    }
    if ct.len() < 2 {
        return ct;
    }
    if matches!(
        unit_char(ct[ct.len() - 1]),
        '-' | ',' | ';' | '.' | '?' | '!' | '\'' | '"'
    ) {
        ct.pop();
    }
    ct
}

/// `getR1`: the region after the first non-vowel that follows a vowel,
/// looking at all but the last unit.
fn region_after_vowel_consonant(value: Option<&[u16]>) -> Option<Vec<u16>> {
    let value = value?;
    let last = value.len().checked_sub(1)?;
    let vowel = (0..last).find(|&at| is_vowel(value[at]))?;
    let consonant = (vowel..last).find(|&at| !is_vowel(value[at]))?;
    Some(value[consonant + 1..].to_vec())
}

/// `getRV`.
fn rv(value: &[u16]) -> Option<Vec<u16>> {
    let last = value.len() - 1;
    if last > 0
        && !is_vowel(value[1])
        && let Some(vowel) = (2..last).find(|&at| is_vowel(value[at]))
    {
        return Some(value[vowel + 1..].to_vec());
    }
    if last > 1
        && is_vowel(value[0])
        && is_vowel(value[1])
        && let Some(consonant) = (2..last).find(|&at| !is_vowel(value[at]))
    {
        return Some(value[consonant + 1..].to_vec());
    }
    (last > 2).then(|| value[3..].to_vec())
}

impl Brazilian {
    fn region(&self, region: Region) -> Option<&[u16]> {
        match region {
            Region::R1 => self.r1.as_deref(),
            Region::R2 => self.r2.as_deref(),
            Region::Rv => self.rv.as_deref(),
        }
    }

    fn step1(&mut self) -> bool {
        for (suffix, region, action) in STEP1 {
            if !has_suffix(Some(&self.ct), suffix) || !has_suffix(self.region(region), suffix) {
                continue;
            }
            if matches!(region, Region::Rv) && !suffix_preceded(Some(&self.ct), suffix, "e") {
                continue;
            }
            match action {
                Action::Remove => remove_suffix(&mut self.ct, suffix),
                Action::Replace(replacement) => {
                    remove_suffix(&mut self.ct, suffix);
                    self.ct.extend(replacement.encode_utf16());
                }
                Action::Nothing => {}
            }
            return true;
        }
        // The `-ira` rule of the three-letter group, after `-ivo`.
        if has_suffix(Some(&self.ct), "ira")
            && has_suffix(self.rv.as_deref(), "ira")
            && suffix_preceded(Some(&self.ct), "ira", "e")
        {
            remove_suffix(&mut self.ct, "ira");
            self.ct.extend("ir".encode_utf16());
            return true;
        }
        false
    }

    fn step2(&mut self) -> bool {
        let Some(rv) = self.rv.as_deref() else {
            return false;
        };
        for (ending, removed) in STEP2 {
            if has_suffix(Some(rv), ending) {
                remove_suffix(&mut self.ct, removed);
                return true;
            }
        }
        for ending in STEP2_SHORT {
            if has_suffix(Some(rv), ending) {
                remove_suffix(&mut self.ct, ending);
                return true;
            }
        }
        false
    }

    fn step3(&mut self) {
        if has_suffix(self.rv.as_deref(), "i") && suffix_preceded(self.rv.as_deref(), "i", "c") {
            remove_suffix(&mut self.ct, "i");
        }
    }

    fn step4(&mut self) {
        for ending in ["os", "a", "i", "o"] {
            if has_suffix(self.rv.as_deref(), ending) {
                remove_suffix(&mut self.ct, ending);
                return;
            }
        }
    }

    fn step5(&mut self) {
        if !has_suffix(self.rv.as_deref(), "e") {
            return;
        }
        remove_suffix(&mut self.ct, "e");
        if suffix_preceded(self.rv.as_deref(), "e", "gu") {
            remove_suffix(&mut self.ct, "u");
        } else if suffix_preceded(self.rv.as_deref(), "e", "ci") {
            remove_suffix(&mut self.ct, "i");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::stem;

    fn stemmed(word: &str) -> Option<String> {
        let units: Vec<u16> = word.encode_utf16().collect();
        stem(&units).map(|ct| String::from_utf16_lossy(&ct))
    }

    #[test]
    fn short_and_long_terms_are_not_indexable() {
        assert_eq!(stemmed("ab"), None);
        assert_eq!(stemmed(&"a".repeat(30)), None);
    }

    #[test]
    fn non_letters_return_the_changed_term() {
        assert_eq!(stemmed("Ação1"), Some("acao1".to_owned()));
    }
}
