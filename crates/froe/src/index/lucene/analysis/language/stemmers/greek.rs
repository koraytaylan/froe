//! `el/GreekStemmer`: Ntais' stemmer — twenty-two rules over a lower-case,
//! unaccented word (the Greek lower-case filter's output), with the
//! "long list" of rule 21 tried only when no short rule changed the
//! length.
//!
//! Two of Java's conditions are not what their indentation suggests, and
//! are kept as written: in rule 0 only `-σκαγιου` requires a length over
//! six, and in rule 8 the length tests bind to the first suffix of each
//! alternative only (`len > 7 && a || b || c`). Several rules "add back"
//! a suffix by growing the length again over units they cut but never
//! overwrote; the buffer contract of [`super::buffer`] keeps those units.

use super::buffer::{ends_with, ends_with_any, unit, unit_char};
use super::greek_tables::{
    EXC4, EXC6, EXC7, EXC8A, EXC8B, EXC9, EXC9_ENDINGS, EXC12A, EXC12B, EXC13, EXC14,
    EXC14_ENDINGS, EXC15A, EXC15A_ENDINGS, EXC15B, EXC16, EXC17, EXC18, EXC19, RULE21,
};

/// `GreekStemmer.stem`.
pub(super) fn stem(s: &mut [u16], len: usize) -> usize {
    if len < 4 {
        return len;
    }
    let original = len;
    let rules: [fn(&mut [u16], usize) -> usize; 21] = [
        rule0, rule1, rule2, rule3, rule4, rule5, rule6, rule7, rule8, rule9, rule10, rule11,
        rule12, rule13, rule14, rule15, rule16, rule17, rule18, rule19, rule20,
    ];
    let mut len = rules.iter().fold(len, |len, rule| rule(s, len));
    if len == original {
        len = rule21(s, len);
    }
    rule22(s, len)
}

/// `CharArraySet.contains(s, 0, len)` over a case-sensitive word list.
fn is_one_of(s: &[u16], len: usize, words: &[&str]) -> bool {
    words
        .iter()
        .any(|word| s[..len].iter().copied().eq(word.encode_utf16()))
}

fn ends_with_vowel(s: &[u16], len: usize) -> bool {
    len > 0
        && matches!(
            unit_char(s[len - 1]),
            'α' | 'ε' | 'η' | 'ι' | 'ο' | 'υ' | 'ω'
        )
}

fn ends_with_vowel_no_y(s: &[u16], len: usize) -> bool {
    len > 0 && matches!(unit_char(s[len - 1]), 'α' | 'ε' | 'η' | 'ι' | 'ο' | 'ω')
}

/// Writes `tail` over the units just before `len`.
fn write_tail(s: &mut [u16], len: usize, tail: &str) {
    let tail: Vec<u16> = tail.encode_utf16().collect();
    s[len - tail.len()..len].copy_from_slice(&tail);
}

fn rule0(s: &mut [u16], len: usize) -> usize {
    let ends = |suffixes: &[&str]| ends_with_any(s, len, suffixes);
    if len > 9 && ends(&["καθεστωτοσ", "καθεστωτων"]) {
        return len - 4;
    }
    if len > 8 && ends(&["γεγονοτοσ", "γεγονοτων"]) {
        return len - 4;
    }
    if len > 8 && ends(&["καθεστωτα"]) {
        return len - 3;
    }
    if len > 7 && ends(&["τατογιου", "τατογιων"]) {
        return len - 4;
    }
    if len > 7 && ends(&["γεγονοτα"]) {
        return len - 3;
    }
    if len > 7 && ends(&["καθεστωσ"]) {
        return len - 2;
    }
    if (len > 6 && ends(&["σκαγιου"]))
        || ends(&[
            "σκαγιων",
            "ολογιου",
            "ολογιων",
            "κρεατοσ",
            "κρεατων",
            "περατοσ",
            "περατων",
            "τερατοσ",
            "τερατων",
        ])
    {
        return len - 4;
    }
    if len > 6 && ends(&["τατογια"]) {
        return len - 3;
    }
    if len > 6 && ends(&["γεγονοσ"]) {
        return len - 2;
    }
    rule0_short(s, len)
}

fn rule0_short(s: &[u16], len: usize) -> usize {
    let ends = |suffixes: &[&str]| ends_with_any(s, len, suffixes);
    if len > 5 && ends(&["φαγιου", "φαγιων", "σογιου", "σογιων"]) {
        return len - 4;
    }
    if len > 5 && ends(&["σκαγια", "ολογια", "κρεατα", "περατα", "τερατα"])
    {
        return len - 3;
    }
    if len > 4 && ends(&["φαγια", "σογια", "φωτοσ", "φωτων"]) {
        return len - 3;
    }
    if len > 4 && ends(&["κρεασ", "περασ", "τερασ"]) {
        return len - 2;
    }
    if len > 3 && ends(&["φωτα"]) {
        return len - 2;
    }
    if len > 2 && ends(&["φωσ"]) {
        return len - 1;
    }
    len
}

fn rule1(s: &mut [u16], mut len: usize) -> usize {
    if len > 4 && ends_with_any(s, len, &["αδεσ", "αδων"]) {
        len -= 4;
        if !ends_with_any(
            s,
            len,
            &[
                "οκ",
                "μαμ",
                "μαν",
                "μπαμπ",
                "πατερ",
                "γιαγι",
                "νταντ",
                "κυρ",
                "θει",
                "πεθερ",
            ],
        ) {
            len += 2;
        }
    }
    len
}

fn rule2(s: &mut [u16], mut len: usize) -> usize {
    if len > 4 && ends_with_any(s, len, &["εδεσ", "εδων"]) {
        len -= 4;
        if ends_with_any(
            s,
            len,
            &["οπ", "ιπ", "εμπ", "υπ", "γηπ", "δαπ", "κρασπ", "μιλ"],
        ) {
            len += 2;
        }
    }
    len
}

fn rule3(s: &mut [u16], mut len: usize) -> usize {
    if len > 5 && ends_with_any(s, len, &["ουδεσ", "ουδων"]) {
        len -= 5;
        if ends_with_any(
            s,
            len,
            &[
                "αρκ",
                "καλιακ",
                "πεταλ",
                "λιχ",
                "πλεξ",
                "σκ",
                "σ",
                "φλ",
                "φρ",
                "βελ",
                "λουλ",
                "χν",
                "σπ",
                "τραγ",
                "φε",
            ],
        ) {
            len += 3;
        }
    }
    len
}

fn rule4(s: &mut [u16], mut len: usize) -> usize {
    if len > 3 && ends_with_any(s, len, &["εωσ", "εων"]) {
        len -= 3;
        if is_one_of(s, len, &EXC4) {
            len += 1;
        }
    }
    len
}

fn rule5(s: &mut [u16], mut len: usize) -> usize {
    if len > 2 && ends_with(s, len, "ια") {
        len -= 2;
        if ends_with_vowel(s, len) {
            len += 1;
        }
    } else if len > 3 && ends_with_any(s, len, &["ιου", "ιων"]) {
        len -= 3;
        if ends_with_vowel(s, len) {
            len += 1;
        }
    }
    len
}

fn rule6(s: &mut [u16], len: usize) -> usize {
    let cut = if len > 3 && ends_with_any(s, len, &["ικα", "ικο"]) {
        len - 3
    } else if len > 4 && ends_with_any(s, len, &["ικου", "ικων"]) {
        len - 4
    } else {
        return len;
    };
    if ends_with_vowel(s, cut) || is_one_of(s, cut, &EXC6) {
        cut + 2
    } else {
        cut
    }
}

fn rule7(s: &mut [u16], mut len: usize) -> usize {
    if len == 5 && ends_with(s, len, "αγαμε") {
        return len - 1;
    }
    if len > 7 && ends_with(s, len, "ηθηκαμε") {
        len -= 7;
    } else if len > 6 && ends_with(s, len, "ουσαμε") {
        len -= 6;
    } else if len > 5 && ends_with_any(s, len, &["αγαμε", "ησαμε", "ηκαμε"]) {
        len -= 5;
    }
    if len > 3 && ends_with(s, len, "αμε") {
        len -= 3;
        if is_one_of(s, len, &EXC7) {
            len += 2;
        }
    }
    len
}

fn rule8(s: &mut [u16], mut len: usize) -> usize {
    let ends = |len: usize, suffix: &str| ends_with(s, len, suffix);
    let cut = if len > 8 && ends(len, "ιουντανε") {
        Some(8)
    } else if (len > 7 && ends(len, "ιοντανε")) || ends(len, "ουντανε") || ends(len, "ηθηκανε")
    {
        Some(7)
    } else if (len > 6 && ends(len, "ιοτανε")) || ends(len, "οντανε") || ends(len, "ουσανε")
    {
        Some(6)
    } else if (len > 5 && ends(len, "αγανε"))
        || ends(len, "ησανε")
        || ends(len, "οτανε")
        || ends(len, "ηκανε")
    {
        Some(5)
    } else {
        None
    };
    if let Some(cut) = cut {
        len -= cut;
        if is_one_of(s, len, &EXC8A) {
            len += 4;
            write_tail(s, len, "αγαν");
        }
    }
    if len > 3 && ends_with(s, len, "ανε") {
        len -= 3;
        if ends_with_vowel_no_y(s, len) || is_one_of(s, len, &EXC8B) {
            len += 2;
        }
    }
    len
}

fn rule9(s: &mut [u16], mut len: usize) -> usize {
    if len > 5 && ends_with(s, len, "ησετε") {
        len -= 5;
    }
    if len > 3 && ends_with(s, len, "ετε") {
        len -= 3;
        if is_one_of(s, len, &EXC9)
            || ends_with_vowel_no_y(s, len)
            || ends_with_any(s, len, &EXC9_ENDINGS)
        {
            len += 2;
        }
    }
    len
}

fn rule10(s: &mut [u16], mut len: usize) -> usize {
    if len > 5 && ends_with_any(s, len, &["οντασ", "ωντασ"]) {
        len -= 5;
        if len == 3 && ends_with(s, len, "αρχ") {
            len += 3;
            s[len - 3] = unit('ο');
        }
        if ends_with(s, len, "κρε") {
            len += 3;
            s[len - 3] = unit('ω');
        }
    }
    len
}

fn rule11(s: &mut [u16], mut len: usize) -> usize {
    if len > 6 && ends_with(s, len, "ομαστε") {
        len -= 6;
        if len == 2 && ends_with(s, len, "ον") {
            len += 5;
        }
    } else if len > 7 && ends_with(s, len, "ιομαστε") {
        len -= 7;
        if len == 2 && ends_with(s, len, "ον") {
            len += 5;
            write_tail(s, len, "ομαστ");
        }
    }
    len
}

fn rule12(s: &mut [u16], mut len: usize) -> usize {
    if len > 5 && ends_with(s, len, "ιεστε") {
        len -= 5;
        if is_one_of(s, len, &EXC12A) {
            len += 4;
        }
    }
    if len > 4 && ends_with(s, len, "εστε") {
        len -= 4;
        if is_one_of(s, len, &EXC12B) {
            len += 3;
        }
    }
    len
}

fn rule13(s: &mut [u16], mut len: usize) -> usize {
    if len > 6 && ends_with(s, len, "ηθηκεσ") {
        len -= 6;
    } else if len > 5 && ends_with_any(s, len, &["ηθηκα", "ηθηκε"]) {
        len -= 5;
    }
    let cut = if len > 4 && ends_with(s, len, "ηκεσ") {
        len - 4
    } else if len > 3 && ends_with_any(s, len, &["ηκα", "ηκε"]) {
        len - 3
    } else {
        return len;
    };
    if is_one_of(s, cut, &EXC13)
        || ends_with_any(s, cut, &["σκωλ", "σκουλ", "ναρθ", "σφ", "οθ", "πιθ"])
    {
        cut + 2
    } else {
        cut
    }
}

fn rule14(s: &mut [u16], len: usize) -> usize {
    let cut = if len > 5 && ends_with(s, len, "ουσεσ") {
        len - 5
    } else if len > 4 && ends_with_any(s, len, &["ουσα", "ουσε"]) {
        len - 4
    } else {
        return len;
    };
    if is_one_of(s, cut, &EXC14) || ends_with_vowel(s, cut) || ends_with_any(s, cut, &EXC14_ENDINGS)
    {
        cut + 3
    } else {
        cut
    }
}

fn rule15(s: &mut [u16], len: usize) -> usize {
    let cut = if len > 4 && ends_with(s, len, "αγεσ") {
        len - 4
    } else if len > 3 && ends_with_any(s, len, &["αγα", "αγε"]) {
        len - 3
    } else {
        return len;
    };
    let restores = is_one_of(s, cut, &EXC15A) || ends_with_any(s, cut, &EXC15A_ENDINGS);
    let vetoes = is_one_of(s, cut, &EXC15B) || ends_with(s, cut, "κολλ");
    if restores && !vetoes { cut + 2 } else { cut }
}

fn rule16(s: &mut [u16], len: usize) -> usize {
    let cut = if len > 4 && ends_with(s, len, "ησου") {
        len - 4
    } else if len > 3 && ends_with_any(s, len, &["ησε", "ησα"]) {
        len - 3
    } else {
        return len;
    };
    if is_one_of(s, cut, &EXC16) {
        cut + 2
    } else {
        cut
    }
}

fn rule17(s: &mut [u16], mut len: usize) -> usize {
    if len > 4 && ends_with(s, len, "ηστε") {
        len -= 4;
        if is_one_of(s, len, &EXC17) {
            len += 3;
        }
    }
    len
}

/// Rules 18 and 19: an ending cut, and `-ουν` or `-ουμ` written back for
/// the listed stems.
fn rule_oun(
    s: &mut [u16],
    len: usize,
    long: [&str; 2],
    short: &str,
    back: (&[&str], &str),
) -> usize {
    let cut = if len > 6 && ends_with_any(s, len, &long) {
        len - 6
    } else if len > 4 && ends_with(s, len, short) {
        len - 4
    } else {
        return len;
    };
    let (exceptions, tail) = back;
    if is_one_of(s, cut, exceptions) {
        write_tail(s, cut + 3, tail);
        cut + 3
    } else {
        cut
    }
}

fn rule18(s: &mut [u16], len: usize) -> usize {
    rule_oun(s, len, ["ησουνε", "ηθουνε"], "ουνε", (&EXC18, "ουν"))
}

fn rule19(s: &mut [u16], len: usize) -> usize {
    rule_oun(s, len, ["ησουμε", "ηθουμε"], "ουμε", (&EXC19, "ουμ"))
}

fn rule20(s: &mut [u16], len: usize) -> usize {
    if len > 5 && ends_with_any(s, len, &["ματων", "ματοσ"]) {
        len - 3
    } else if len > 4 && ends_with(s, len, "ματα") {
        len - 2
    } else {
        len
    }
}

fn rule21(s: &mut [u16], len: usize) -> usize {
    for (minimum, suffixes) in RULE21 {
        if len > minimum && ends_with_any(s, len, suffixes) {
            // Each group's suffixes are as long as its minimum.
            return len - minimum;
        }
    }
    if len > 1 && ends_with_vowel(s, len) {
        return len - 1;
    }
    len
}

fn rule22(s: &mut [u16], len: usize) -> usize {
    if ends_with_any(s, len, &["εστερ", "εστατ"]) {
        return len - 5;
    }
    if ends_with_any(s, len, &["οτερ", "οτατ", "υτερ", "υτατ", "ωτερ", "ωτατ"])
    {
        return len - 4;
    }
    len
}
