//! `String.toLowerCase(Locale)` and `String.equalsIgnoreCase` against the
//! pinned JDK: every vector `CasingProbe.java`
//! (`tests/fixtures/clean-room/wp8-break-casing/`) and
//! `EqualsIgnoreCaseProbe.java`
//! (`tests/fixtures/clean-room/q13-equals-ignore-case/`) recorded.
//!
//! Spec: `docs/clean-room/spec-java-string-character.md` §3. Written
//! clean-room; no JDK or prior-port source consulted.

use super::{equals_ignore_case, equals_ignore_case_utf16, to_lower_case};

use crate::clean_room;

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

/// UTF-16 units of a `lower-case-sigma.vectors.txt` field: `\uXXXX`
/// escapes and plain ASCII.
fn unescape_units(field: &str) -> Vec<u16> {
    let mut units = Vec::new();
    let mut rest = field;
    while !rest.is_empty() {
        if let Some(hex) = rest.strip_prefix("\\u") {
            units.push(u16::from_str_radix(&hex[..4], 16).expect("four hex digits"));
            rest = &hex[4..];
        } else {
            let unit = rest.as_bytes()[0];
            assert!(unit.is_ascii(), "plain ASCII or an escape");
            units.push(u16::from(unit));
            rest = &rest[1..];
        }
    }
    units
}

/// `tests/fixtures/lucene-custom-analysis/lower-case-sigma.vectors.txt`:
/// for each capital-sigma context, the image's `toLowerCase` under `nl_NL`
/// and `fr_FR`, and the offsets its word instance reports as boundaries.
#[test]
fn the_lucene_sigma_vectors_lower_case_as_the_image_does() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/lucene-custom-analysis/lower-case-sigma.vectors.txt"
    );
    let vectors = std::fs::read_to_string(path).expect("the sigma vectors");
    let mut checked = 0;
    for (index, line) in vectors.lines().enumerate() {
        let fields: Vec<&str> = line.split('\t').collect();
        let [input, dutch, french, boundaries] = fields[..] else {
            panic!("line {}: four fields", index + 1);
        };
        let text = unescape_units(input);
        let lowered = to_lower_case(&text);
        assert_eq!(lowered, unescape_units(dutch), "line {} (nl_NL)", index + 1);
        assert_eq!(
            lowered,
            unescape_units(french),
            "line {} (fr_FR)",
            index + 1
        );
        let words = crate::java::BreakIterator::root_words(&text);
        let found: Vec<String> = (0..=text.len())
            .filter(|&offset| words.is_boundary(offset))
            .map(|offset| offset.to_string())
            .collect();
        assert_eq!(
            found.join(","),
            boundaries,
            "line {} (boundaries)",
            index + 1
        );
        checked += 1;
    }
    assert_eq!(checked, 4931);
}

/// Both entry points on an `equalsIgnoreCase` vector (`LEFT|RIGHT`): the
/// unit one always, the text one too when neither side has an unpaired
/// surrogate, and they must agree.
fn equal_ignoring_case(case: &Case) -> Outcome {
    let units = case.input_utf16().expect("an escaped input");
    let bar = units
        .iter()
        .position(|&unit| unit == u16::from(b'|'))
        .expect("LEFT|RIGHT");
    let (left, right) = (&units[..bar], &units[bar + 1..]);
    let answer = equals_ignore_case_utf16(left, right);
    if let (Ok(left), Ok(right)) = (String::from_utf16(left), String::from_utf16(right)) {
        assert_eq!(
            equals_ignore_case(&left, &right),
            answer,
            "line {}: the text entry point disagrees",
            case.line
        );
    }
    Outcome::returned(if answer { "true" } else { "false" })
}

#[test]
fn hand_picked_pairs_compare_ignoring_case_as_the_image_does() {
    clean_room::load("q13-equals-ignore-case/equals-ignore-case-hand.tsv")
        .compare(equal_ignoring_case)
        .assert_conforms();
}

#[test]
fn every_case_class_pair_compares_ignoring_case_as_the_image_does() {
    clean_room::load("q13-equals-ignore-case/equals-ignore-case-classes.tsv.gz")
        .compare(equal_ignoring_case)
        .assert_conforms();
}

#[test]
fn random_pairs_compare_ignoring_case_as_the_image_does() {
    clean_room::load("q13-equals-ignore-case/equals-ignore-case-fuzz-seed-20261211.tsv.gz")
        .compare(equal_ignoring_case)
        .assert_conforms();
}
