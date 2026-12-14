//! The Nordic light stemmers: `fi/FinnishLightStemmer`,
//! `no/NorwegianLightStemmer`, `no/NorwegianMinimalStemmer` and
//! `sv/SwedishLightStemmer`.

use super::buffer::{ends_with, ends_with_any, fold, unit, unit_char};

/// Which written Norwegian the Norwegian stemmers serve — the factories'
/// `variant` of `nb`, `nn` or `no` (both).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NorwegianVariant {
    /// Bokmål endings apply.
    pub(crate) bokmaal: bool,
    /// Nynorsk endings apply.
    pub(crate) nynorsk: bool,
}

impl NorwegianVariant {
    /// `NorwegianLightStemmer.BOKMAAL`, the factories' default.
    pub(crate) const BOKMAAL: Self = Self {
        bokmaal: true,
        nynorsk: false,
    };

    /// The factories' reading of `variant`: absent or `nb`, `nn`, `no`;
    /// anything else is refused with Lucene's message.
    pub(crate) fn parse(variant: Option<&str>) -> Result<Self, String> {
        match variant {
            None | Some("nb") => Ok(Self::BOKMAAL),
            Some("nn") => Ok(Self {
                bokmaal: false,
                nynorsk: true,
            }),
            Some("no") => Ok(Self {
                bokmaal: true,
                nynorsk: true,
            }),
            Some(other) => Err(format!("invalid variant: {other}")),
        }
    }
}

/// `NorwegianLightStemmer.stem`.
pub(super) fn norwegian_light(s: &[u16], mut len: usize, variant: NorwegianVariant) -> usize {
    let NorwegianVariant { bokmaal, nynorsk } = variant;
    let ends = |len: usize, suffix: &str| ends_with(s, len, suffix);
    if len > 4 && s[len - 1] == unit('s') {
        len -= 1;
    }
    if len > 7
        && ((bokmaal && (ends(len, "heter") || ends(len, "heten")))
            || (nynorsk && ends(len, "heita")))
    {
        return len - 5;
    }
    if len > 8 && nynorsk && ends_with_any(s, len, &["heiter", "leiken", "leikar"]) {
        return len - 6;
    }
    if len > 5 && (ends(len, "dom") || (ends(len, "het") && bokmaal)) {
        return len - 3;
    }
    if len > 6 && nynorsk && ends_with_any(s, len, &["heit", "semd", "leik"]) {
        return len - 4;
    }
    if len > 7 && ends_with_any(s, len, &["elser", "elsen"]) {
        return len - 5;
    }
    if len > 6
        && ((ends(len, "ende") && bokmaal)
            || (ends(len, "ande") && nynorsk)
            || ends(len, "else")
            || (ends(len, "este") && bokmaal)
            || (ends(len, "aste") && nynorsk)
            || (ends(len, "eren") && bokmaal)
            || (ends(len, "aren") && nynorsk))
    {
        return len - 4;
    }
    if len > 5
        && ((ends(len, "ere") && bokmaal)
            || (ends(len, "are") && nynorsk)
            || (ends(len, "est") && bokmaal)
            || (ends(len, "ast") && nynorsk)
            || ends(len, "ene")
            || (ends(len, "ane") && nynorsk))
    {
        return len - 3;
    }
    if len > 4
        && (ends(len, "er")
            || ends(len, "en")
            || ends(len, "et")
            || (ends(len, "ar") && nynorsk)
            || (ends(len, "st") && bokmaal)
            || ends(len, "te"))
    {
        return len - 2;
    }
    if len > 3 && matches!(unit_char(s[len - 1]), 'a' | 'e' | 'n') {
        return len - 1;
    }
    len
}

/// `NorwegianMinimalStemmer.stem`.
pub(super) fn norwegian_minimal(s: &[u16], mut len: usize, variant: NorwegianVariant) -> usize {
    if len > 4 && s[len - 1] == unit('s') {
        len -= 1;
    }
    if len > 5 && (ends_with(s, len, "ene") || (ends_with(s, len, "ane") && variant.nynorsk)) {
        return len - 3;
    }
    if len > 4
        && (ends_with_any(s, len, &["er", "en", "et"])
            || (ends_with(s, len, "ar") && variant.nynorsk))
    {
        return len - 2;
    }
    if len > 3 && matches!(unit_char(s[len - 1]), 'a' | 'e') {
        return len - 1;
    }
    len
}

/// `SwedishLightStemmer.stem`.
pub(super) fn swedish(s: &[u16], mut len: usize) -> usize {
    if len > 4 && s[len - 1] == unit('s') {
        len -= 1;
    }
    if len > 7 && ends_with_any(s, len, &["elser", "heten"]) {
        return len - 5;
    }
    if len > 6
        && ends_with_any(
            s,
            len,
            &["arne", "erna", "ande", "else", "aste", "orna", "aren"],
        )
    {
        return len - 4;
    }
    if len > 5 && ends_with_any(s, len, &["are", "ast", "het"]) {
        return len - 3;
    }
    if len > 4 && ends_with_any(s, len, &["ar", "er", "or", "en", "at", "te", "et"]) {
        return len - 2;
    }
    if len > 3 && matches!(unit_char(s[len - 1]), 't' | 'a' | 'e' | 'n') {
        return len - 1;
    }
    len
}

/// `FinnishLightStemmer.stem`.
pub(super) fn finnish(s: &mut [u16], len: usize) -> usize {
    if len < 4 {
        return len;
    }
    fold(s, len, |character| match character {
        'ä' | 'å' => Some('a'),
        'ö' => Some('o'),
        _ => None,
    });
    let mut len = finnish_step1(s, len);
    len = finnish_step2(s, len);
    len = finnish_step3(s, len);
    len = finnish_norm1(s, len);
    finnish_norm2(s, len)
}

fn finnish_step1(s: &[u16], mut len: usize) -> usize {
    // Java recurses on `-kin` and `-ko`; the loop is the same.
    while len > 8 {
        if ends_with(s, len, "kin") {
            len -= 3;
        } else if ends_with(s, len, "ko") {
            len -= 2;
        } else {
            break;
        }
    }
    if len > 11 {
        if ends_with(s, len, "dellinen") {
            return len - 8;
        }
        if ends_with(s, len, "dellisuus") {
            return len - 9;
        }
    }
    len
}

fn finnish_step2(s: &[u16], len: usize) -> usize {
    if len > 5 {
        if ends_with_any(s, len, &["lla", "tse", "sti"]) {
            return len - 3;
        }
        if ends_with(s, len, "ni") {
            return len - 2;
        }
        if ends_with(s, len, "aa") {
            return len - 1;
        }
    }
    len
}

fn is_finnish_vowel(unit: u16) -> bool {
    matches!(unit_char(unit), 'a' | 'e' | 'i' | 'o' | 'u' | 'y')
}

fn finnish_step3(s: &mut [u16], len: usize) -> usize {
    if len > 8 {
        if ends_with(s, len, "nnen") {
            s[len - 4] = unit('s');
            return len - 3;
        }
        if ends_with(s, len, "ntena") {
            s[len - 5] = unit('s');
            return len - 4;
        }
        if ends_with(s, len, "tten") {
            return len - 4;
        }
        if ends_with(s, len, "eiden") {
            return len - 5;
        }
    }
    if len > 6
        && let Some(len) = finnish_step3_long(s, len)
    {
        return len;
    }
    finnish_step3_short(s, len)
}

/// Step 3's rules for words longer than six.
fn finnish_step3_long(s: &mut [u16], len: usize) -> Option<usize> {
    if ends_with_any(s, len, &["neen", "niin", "seen", "teen", "inen"]) {
        return Some(len - 4);
    }
    if s[len - 3] == unit('h') && is_finnish_vowel(s[len - 2]) && s[len - 1] == unit('n') {
        return Some(len - 3);
    }
    if ends_with(s, len, "den") {
        s[len - 3] = unit('s');
        return Some(len - 2);
    }
    if ends_with(s, len, "ksen") {
        s[len - 4] = unit('s');
        return Some(len - 3);
    }
    if ends_with_any(s, len, &["ssa", "sta", "lla", "lta", "tta", "ksi", "lle"]) {
        return Some(len - 3);
    }
    None
}

/// Step 3's rules for words longer than five, then four.
fn finnish_step3_short(s: &[u16], len: usize) -> usize {
    if len > 5 {
        if ends_with_any(s, len, &["na", "ne"]) {
            return len - 2;
        }
        if ends_with(s, len, "nei") {
            return len - 3;
        }
    }
    if len > 4 {
        if ends_with_any(s, len, &["ja", "ta"]) {
            return len - 2;
        }
        if s[len - 1] == unit('a') {
            return len - 1;
        }
        if s[len - 1] == unit('n') && is_finnish_vowel(s[len - 2]) {
            return len - 2;
        }
        if s[len - 1] == unit('n') {
            return len - 1;
        }
    }
    len
}

fn finnish_norm1(s: &mut [u16], len: usize) -> usize {
    if len > 5 && ends_with(s, len, "hde") {
        s[len - 3] = unit('k');
        s[len - 2] = unit('s');
        s[len - 1] = unit('i');
    }
    if len > 4 && ends_with_any(s, len, &["ei", "at"]) {
        return len - 2;
    }
    if len > 3 && matches!(unit_char(s[len - 1]), 't' | 's' | 'j' | 'e' | 'a' | 'i') {
        return len - 1;
    }
    len
}

fn finnish_norm2(s: &mut [u16], mut len: usize) -> usize {
    if len > 8 && matches!(unit_char(s[len - 1]), 'e' | 'o' | 'u') {
        len -= 1;
    }
    if len > 4 {
        if s[len - 1] == unit('i') {
            len -= 1;
        }
        if len > 4 {
            let mut previous = s[0];
            let mut write = 1;
            for read in 1..len {
                let unit = s[read];
                if unit == previous && matches!(unit_char(previous), 'k' | 'p' | 't') {
                    continue;
                }
                s[write] = unit;
                write += 1;
                previous = unit;
            }
            len = write;
        }
    }
    len
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::super::buffer::units;
    use super::finnish;

    #[test]
    fn finnish_norm2_100k_chars_completes_linearly() {
        let mut buffer = units(&"k".repeat(100_000));
        let len = buffer.len();
        let started = Instant::now();
        let out_len = finnish(&mut buffer, len);
        let elapsed = started.elapsed();
        assert_eq!(String::from_utf16_lossy(&buffer[..out_len]), "k");
        assert!(elapsed.as_secs_f64() < 1.0, "took {elapsed:?}");
    }
}
