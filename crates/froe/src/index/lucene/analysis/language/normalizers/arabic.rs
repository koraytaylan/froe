//! The Arabic-script normalizers: `ArabicNormalizer`, `PersianNormalizer`,
//! `SoraniNormalizer`, and the `PersianCharFilter` the Persian analyzer
//! reads its text through.
//!
//! All three normalizers walk the term one UTF-16 unit at a time, map some
//! units and delete others in place; a deletion re-examines the unit that
//! slides into its place.

use super::categories::{Category, category};

/// `ALEF`.
const ALEF: u16 = 0x0627;
/// `YEH`.
const YEH: u16 = 0x064a;
/// `HEH`.
const HEH: u16 = 0x0647;
/// `TATWEEL` and the harakat `FATHATAN` through `SUKUN`, which the Arabic
/// and Sorani normalizers delete.
const DIACRITICS: [u16; 9] = [
    0x0640, 0x064b, 0x064c, 0x064d, 0x064e, 0x064f, 0x0650, 0x0651, 0x0652,
];

/// `ArabicNormalizer.normalize`: alef variants to bare alef, dotless yeh to
/// yeh, teh marbuta to heh, tatweel and harakat deleted.
pub(crate) fn normalize_arabic(term: &mut Vec<u16>) {
    let mut write = 0;
    for read in 0..term.len() {
        let mapped = match term[read] {
            0x0622..=0x0623 | 0x0625 => ALEF,
            0x0649 => YEH,
            0x0629 => HEH,
            unit if DIACRITICS.contains(&unit) => continue,
            unit => unit,
        };
        term[write] = mapped;
        write += 1;
    }
    term.truncate(write);
}

/// `PersianNormalizer.normalize`: Farsi yeh and yeh barree to yeh, keheh
/// to kaf, heh yeh and heh goal to heh, hamza above deleted.
pub(crate) fn normalize_persian(term: &mut Vec<u16>) {
    let mut write = 0;
    for read in 0..term.len() {
        let mapped = match term[read] {
            0x06cc | 0x06d2 => YEH,
            0x06a9 => 0x0643,
            0x06c0 | 0x06c1 => HEH,
            0x0654 => continue,
            unit => unit,
        };
        term[write] = mapped;
        write += 1;
    }
    term.truncate(write);
}

/// `SoraniNormalizer` constants.
const FARSI_YEH: u16 = 0x06cc;
/// `KEHEH`.
const KEHEH: u16 = 0x06a9;
/// `AE`.
const AE: u16 = 0x06d5;
/// `ZWNJ`.
const ZWNJ: u16 = 0x200c;
/// `RREH`.
const RREH: u16 = 0x0695;

/// `SoraniNormalizer.normalize`.
///
/// The default branch deletes any unit `Character.getType(char)` calls
/// `FORMAT` — a `char`, so a surrogate is never one.
pub(crate) fn normalize_sorani(term: &mut Vec<u16>) {
    let length = term.len();
    let mut write = 0;
    for read in 0..length {
        let mapped = match term[read] {
            0x064a | 0x0649 => FARSI_YEH,
            0x0643 => KEHEH,
            ZWNJ => {
                if write > 0 && term[write - 1] == HEH {
                    term[write - 1] = AE;
                }
                continue;
            }
            HEH if read == length - 1 => AE,
            0x0629 => AE,
            HEH | 0x06be => HEH,
            0x0631 if write == 0 => RREH,
            0x0631 => 0x0631,
            0x0692 => RREH,
            unit if DIACRITICS.contains(&unit)
                || category(u32::from(unit)) == Some(Category::Cf) =>
            {
                continue;
            }
            unit => unit,
        };
        term[write] = mapped;
        write += 1;
    }
    term.truncate(write);
}

/// `PersianCharFilter`: every ZWNJ (U+200C) becomes a space. The length
/// never changes, so `correct(offset)` is the identity and offsets through
/// the filter are the input's own.
pub(crate) fn persian_char_filter(text: &[u16]) -> Vec<u16> {
    text.iter()
        .map(|&unit| if unit == ZWNJ { u16::from(b' ') } else { unit })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{normalize_arabic, normalize_persian, normalize_sorani, persian_char_filter};

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    /// The judge's escapes: a backslash before `\`, `t`, `n`, `r`, or `u`
    /// and four hex digits for one UTF-16 unit.
    fn unescape(text: &str) -> Vec<u16> {
        let escaped: Vec<u16> = text.encode_utf16().collect();
        let mut built = Vec::new();
        let mut at = 0;
        while at < escaped.len() {
            if escaped[at] != u16::from(b'\\') {
                built.push(escaped[at]);
                at += 1;
                continue;
            }
            let code = escaped[at + 1];
            at += 2;
            built.push(match u8::try_from(code).expect("an ASCII escape") {
                b't' => u16::from(b'\t'),
                b'n' => u16::from(b'\n'),
                b'r' => u16::from(b'\r'),
                b'u' => {
                    let digits = String::from_utf16(&escaped[at..at + 4]).expect("hex digits");
                    at += 4;
                    u16::from_str_radix(&digits, 16).expect("hex")
                }
                _ => code,
            });
        }
        built
    }

    fn unhex(text: &str) -> Vec<u16> {
        (0..text.len() / 4)
            .map(|at| u16::from_str_radix(&text[at * 4..at * 4 + 4], 16).expect("hex"))
            .collect()
    }

    /// `normalizers/persian-charfilter.tsv`: the text `PersianCharFilter`
    /// produced from each input, and `correctOffset` at both ends — always
    /// the identity, which is what froe's offsets assume.
    #[test]
    fn persian_char_filter_matches_lucene() {
        let vectors = crate::index::lucene::analysis::language::fixtures::fixture_text(
            "normalizers/persian-charfilter.tsv",
        );
        let mut input = Vec::new();
        let mut cases = 0;
        for line in vectors.lines().skip(1) {
            let fields: Vec<&str> = line.split('\t').collect();
            match fields[0] {
                "in" => input = unescape(&fields[1..].join("\t")),
                "token" => {
                    let filtered = unhex(fields[1]);
                    assert_eq!(persian_char_filter(&input), filtered);
                    assert_eq!(fields[4], "0");
                    assert_eq!(fields[5], filtered.len().to_string());
                    cases += 1;
                }
                _ => {}
            }
        }
        assert!(cases > 300, "only {cases} cases");
    }

    #[test]
    fn arabic_deletes_harakat_and_rereads_the_next_unit() {
        let mut term = units("\u{0623}\u{064e}\u{064e}\u{0629}");
        normalize_arabic(&mut term);
        assert_eq!(term, units("\u{0627}\u{0647}"));
    }

    #[test]
    fn sorani_turns_heh_before_zwnj_into_ae() {
        let mut term = units("\u{0647}\u{200c}\u{0631}");
        normalize_sorani(&mut term);
        assert_eq!(term, units("\u{06d5}\u{0631}"));
    }

    #[test]
    fn persian_char_filter_keeps_the_length() {
        assert_eq!(persian_char_filter(&units("a\u{200c}b")), units("a b"));
    }

    #[test]
    fn normalizes_100k_char_arabic_tokens_in_linear_time() {
        let mut arabic = units(&"\u{0640}".repeat(100_000));
        normalize_arabic(&mut arabic);
        assert_eq!(arabic, [] as [u16; 0]);

        let mut persian = units(&"\u{0654}".repeat(100_000));
        normalize_persian(&mut persian);
        assert_eq!(persian, [] as [u16; 0]);

        let mut sorani = units(&"\u{200c}".repeat(100_000));
        normalize_sorani(&mut sorani);
        assert_eq!(sorani, [] as [u16; 0]);
    }
}
