//! `String.toLowerCase(Locale)` against the pinned JDK: every vector
//! `CasingProbe.java` recorded (`tests/fixtures/clean-room/wp8-break-casing/`).
//!
//! Spec: `docs/clean-room/spec-java-string-character.md` §3. Written
//! clean-room; no JDK or prior-port source consulted.

use super::to_lower_case;

use crate::java::clean_room;

use clean_room::{Case, Outcome};

fn lowered(case: &Case) -> Outcome {
    let text = case.input_utf16().expect("an escaped input");
    Outcome::returned_utf16(&to_lower_case(&text))
}

fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// `f` when the last sigma of `text` lower-cases to the final form, `s`
/// otherwise (counted from the end, as U+0130 lengthens what precedes).
fn final_sigma(text: &[u16]) -> char {
    let at = text
        .iter()
        .rposition(|&unit| unit == 0x03A3)
        .expect("a sigma");
    let lowered = to_lower_case(text);
    if lowered[lowered.len() - (text.len() - at)] == 0x03C2 {
        'f'
    } else {
        's'
    }
}

/// A `context/FIRST-LAST` run: for each code point `c` in it, the sigma of
/// `c Σ`, `Α Σ c` and `Α c Σ`; every locale agrees (no `!`).
fn context(case: &Case) -> Outcome {
    let (first, last) = case.input.split_once('-').expect("FIRST-LAST");
    let first = u32::from_str_radix(first, 16).expect("hex");
    let last = u32::from_str_radix(last, 16).expect("hex");
    let answer_for = |point: u32| {
        let mut c = Vec::new();
        crate::java::unicode::push_utf16(&mut c, point);
        let before: Vec<u16> = c.iter().copied().chain(utf16("Σ")).collect();
        let after: Vec<u16> = utf16("ΑΣ").into_iter().chain(c.iter().copied()).collect();
        let between: Vec<u16> = utf16("Α")
            .into_iter()
            .chain(c.iter().copied())
            .chain(utf16("Σ"))
            .collect();
        [
            final_sigma(&before),
            final_sigma(&after),
            final_sigma(&between),
        ]
        .iter()
        .collect::<String>()
    };
    let value = answer_for(first);
    for point in first + 1..=last {
        let other = answer_for(point);
        if other != value {
            return Outcome::returned(&format!("U+{point:04X} answers {other}"));
        }
    }
    Outcome::returned(&value)
}

#[test]
fn hand_picked_strings_lower_case_as_the_image_does() {
    clean_room::load("wp8-break-casing/casing-hand.tsv")
        .compare(lowered)
        .assert_conforms();
}

#[test]
fn every_code_point_beside_a_sigma_lower_cases_as_the_image_does() {
    clean_room::load("wp8-break-casing/casing-context.tsv.gz")
        .compare(context)
        .assert_conforms();
}

#[test]
fn random_strings_lower_case_as_the_image_does() {
    clean_room::load("wp8-break-casing/casing-fuzz-seed-20261212.tsv.gz")
        .compare(lowered)
        .assert_conforms();
}
