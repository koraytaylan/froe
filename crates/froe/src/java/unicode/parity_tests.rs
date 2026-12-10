//! The Unicode foundation against the pinned JDK: every vector the WP1
//! probes recorded (`tests/fixtures/clean-room/wp1-unicode/`), through the
//! clean-room harness.
//!
//! Spec: `docs/clean-room/spec-java-string-character.md` §2 and §8 S1,
//! `docs/clean-room/spec-java-normalizer.md` §6 N1 and N3. Written
//! clean-room; no JDK or prior-port source consulted.
//!
//! The probes write only the rows where a mapping is not the identity, so
//! each of those tests also checks that every code point the file does not
//! list is left alone.

use std::collections::HashSet;

use super::character::{self, Stored};
use super::normalizer::{Form, normalize_code_points, normalize_utf16};

#[allow(
    unreachable_pub,
    clippy::pedantic,
    reason = "the shared test-binary harness, compiled into the unit tests"
)]
#[path = "../../../tests/clean_room/mod.rs"]
pub(crate) mod clean_room;

use clean_room::{Case, Outcome};

const LAST: u32 = 0x10_FFFF;

fn hex(text: &str) -> u32 {
    u32::from_str_radix(text, 16).expect("a hex code point")
}

fn hex_text(point: u32) -> String {
    format!("{point:04X}")
}

/// The `(property, first)` of a `PROPERTY/FIRST` case id.
fn property_of(case: &Case) -> &str {
    case.identifier.split_once('/').expect("PROPERTY/POINT").0
}

/// The Rust answer for one code point, in the probe's result spelling.
fn answer(property: &str, point: u32) -> Option<String> {
    let flag = |value: bool| Some(value.to_string());
    let mapping = |mapped: u32| (mapped != point).then(|| hex_text(mapped));
    match property {
        "getType" => Some(character::general_category(point).to_string()),
        "getDirectionality" => Some(character::directionality(point).to_string()),
        "script" => character::script(point).map(str::to_owned),
        "block" => character::block(point).map(str::to_owned),
        "isLowerCase" => flag(character::is_lower_case(point)),
        "isUpperCase" => flag(character::is_upper_case(point)),
        "isTitleCase" => flag(character::is_title_case(point)),
        "isAlphabetic" => flag(character::is_alphabetic(point)),
        "isIdeographic" => flag(character::is_ideographic(point)),
        "isMirrored" => flag(character::is_mirrored(point)),
        "isWhitespace" => flag(character::is_whitespace(point)),
        "isSpaceChar" => flag(character::is_space_char(point)),
        "isJavaIdentifierStart" => flag(character::is_java_identifier_start(point)),
        "isJavaIdentifierPart" => flag(character::is_java_identifier_part(point)),
        "isUnicodeIdentifierStart" => flag(character::is_unicode_identifier_start(point)),
        "isUnicodeIdentifierPart" => flag(character::is_unicode_identifier_part(point)),
        "isIdentifierIgnorable" => flag(character::is_identifier_ignorable(point)),
        "isEmoji" => flag(character::has(point, Stored::Emoji)),
        "isEmojiPresentation" => flag(character::has(point, Stored::EmojiPresentation)),
        "isEmojiModifier" => flag(character::has(point, Stored::EmojiModifier)),
        "isEmojiModifierBase" => flag(character::has(point, Stored::EmojiModifierBase)),
        "isEmojiComponent" => flag(character::has(point, Stored::EmojiComponent)),
        "isExtendedPictographic" => flag(character::has(point, Stored::ExtendedPictographic)),
        "isDefined" => flag(character::is_defined(point)),
        "isLetter" => flag(character::is_letter(point)),
        "isDigit" => flag(character::is_digit(point)),
        "isLetterOrDigit" => flag(character::is_letter_or_digit(point)),
        "isISOControl" => flag(character::is_iso_control(point)),
        "toLowerCase" => mapping(character::to_lower_case(point)),
        "toUpperCase" => mapping(character::to_upper_case(point)),
        "toTitleCase" => mapping(character::to_title_case(point)),
        "digit36" => character::digit(point, 36).map(|value| hex_text(u32::from(value))),
        other => panic!("unknown property {other}"),
    }
}

fn outcome(answer: Option<String>) -> Outcome {
    answer.map_or_else(Outcome::returned_null, |text| Outcome::returned(&text))
}

/// A run row `FIRST..LAST` answers the run's value when every code point
/// in it agrees, and names the first that does not otherwise.
fn table_case(case: &Case) -> Outcome {
    let property = property_of(case);
    let Some((first, last)) = case.input.split_once("..") else {
        return outcome(answer(property, hex(&case.input)));
    };
    let (first, last) = (hex(first), hex(last));
    let value = answer(property, first);
    for point in first + 1..=last {
        let other = answer(property, point);
        if other != value {
            return Outcome::returned(&format!("U+{point:04X} answers {other:?}"));
        }
    }
    outcome(value)
}

#[test]
fn character_table_matches_java_on_every_code_point() {
    let vectors = clean_room::load("wp1-unicode/character-table.tsv.gz");
    vectors.compare(table_case).assert_conforms();

    // The mapping rows list only changes: everything else is the identity.
    for property in ["toLowerCase", "toUpperCase", "toTitleCase", "digit36"] {
        let listed: HashSet<u32> = vectors
            .cases
            .iter()
            .filter(|case| property_of(case) == property)
            .map(|case| hex(&case.input))
            .collect();
        assert!(!listed.is_empty(), "{property}");
        for point in (0..=LAST).filter(|point| !listed.contains(point)) {
            assert_eq!(answer(property, point), None, "{property} U+{point:04X}");
        }
    }
}

/// No simple case mapping moves a code point between the BMP and the
/// supplementary planes (spec §2), which per-unit case folding relies on
/// (`CharArraySet`).
#[test]
fn case_mappings_keep_the_plane() {
    for point in 0..=LAST {
        for mapped in [
            character::to_lower_case(point),
            character::to_upper_case(point),
            character::to_title_case(point),
        ] {
            assert_eq!(mapped >= 0x1_0000, point >= 0x1_0000, "U+{point:04X}");
        }
    }
}

/// An `int` from the checks file, as the `u32` Java's bits make it.
fn int_point(text: &str) -> u32 {
    text.parse::<i32>().expect("an int") as u32
}

fn invalid_code_point(point: u32) -> Outcome {
    Outcome::threw(
        "java.lang.IllegalArgumentException",
        &format!("Not a valid Unicode code point: 0x{point:X}"),
    )
}

fn checks_case(case: &Case) -> Outcome {
    let identifier = case.identifier.as_str();
    match identifier {
        "digit-radix-follows-digit36" | "char-overloads-agree" => {
            // Both are properties of the API's shape that the Rust side
            // has by construction: one `digit` over a digit-36 table, and
            // no separate `char` overloads.
            return Outcome::returned("0");
        }
        _ => {}
    }
    if let Some(rest) = identifier.strip_prefix("digit/") {
        let (point, radix) = rest.split_once('/').expect("digit/POINT/RADIX");
        let radix: i32 = radix.parse().expect("a radix");
        let value = u32::try_from(radix)
            .ok()
            .and_then(|radix| character::digit(hex(point), radix));
        return Outcome::returned_display(value.map_or(-1, i32::from));
    }
    let rest = identifier
        .strip_prefix("outside/")
        .expect("outside/METHOD/INT");
    let (method, point) = rest.split_once('/').expect("outside/METHOD/INT");
    let point = int_point(point);
    match method {
        "getType" => Outcome::returned_display(character::general_category(point)),
        "getDirectionality" => Outcome::returned_display(character::directionality(point)),
        "isLetter" => Outcome::returned_display(character::is_letter(point)),
        "isWhitespace" => Outcome::returned_display(character::is_whitespace(point)),
        "isLowerCase" => Outcome::returned_display(character::is_lower_case(point)),
        "isMirrored" => Outcome::returned_display(character::is_mirrored(point)),
        "toLowerCase" => Outcome::returned_display(character::to_lower_case(point) as i32),
        "toUpperCase" => Outcome::returned_display(character::to_upper_case(point) as i32),
        "digit" => Outcome::returned_display(character::digit(point, 36).map_or(-1, i32::from)),
        "script" => {
            character::script(point).map_or_else(|| invalid_code_point(point), Outcome::returned)
        }
        "block" => match character::block(point) {
            Some(name) => Outcome::returned(name),
            None if point > LAST => invalid_code_point(point),
            None => Outcome::returned_null(),
        },
        other => panic!("unknown check {other}"),
    }
}

#[test]
fn character_checks_match_java() {
    clean_room::load("wp1-unicode/character-checks.tsv")
        .compare(checks_case)
        .assert_conforms();
}

fn form_of(name: &str) -> Form {
    match name {
        "NFC" => Form::Nfc,
        "NFD" => Form::Nfd,
        "NFKC" => Form::Nfkc,
        "NFKD" => Form::Nfkd,
        other => panic!("unknown form {other}"),
    }
}

/// `Character.toChars` of a code point (a surrogate is its lone unit).
fn units_of(point: u32) -> Vec<u16> {
    super::to_utf16(&[point])
}

#[test]
fn every_code_point_normalizes_as_java_does() {
    let vectors = clean_room::load("wp1-unicode/normalizer-points.tsv.gz");
    vectors
        .compare(|case| {
            let form = form_of(property_of(case));
            Outcome::returned_utf16(&normalize_utf16(&units_of(hex(&case.input)), form))
        })
        .assert_conforms();
    for form_name in ["NFC", "NFD", "NFKC", "NFKD"] {
        let form = form_of(form_name);
        let listed: HashSet<u32> = vectors
            .cases
            .iter()
            .filter(|case| property_of(case) == form_name)
            .map(|case| hex(&case.input))
            .collect();
        for point in (0..=LAST).filter(|point| !listed.contains(point)) {
            assert_eq!(
                normalize_code_points(&[point], form),
                [point],
                "{form_name} U+{point:04X} should be unchanged"
            );
        }
    }
}

/// Whether NFD of the two texts joined is not the two NFDs joined.
fn splits(first: &[u32], second: &[u32]) -> bool {
    let joined: Vec<u32> = first.iter().chain(second).copied().collect();
    let mut parts = normalize_code_points(first, Form::Nfd);
    parts.extend(normalize_code_points(second, Form::Nfd));
    normalize_code_points(&joined, Form::Nfd) != parts
}

#[test]
fn combining_classes_order_marks_as_java_does() {
    let vectors = clean_room::load("wp1-unicode/normalizer-order.tsv.gz");
    let references: Vec<u32> = vectors.metadata["references"].split(',').map(hex).collect();
    let screened = |point: u32| splits(&[point], &[0x0334]) || splits(&[0x0345], &[point]);
    vectors
        .compare(|case| {
            let point = hex(&case.input);
            let before = references
                .iter()
                .filter(|&&reference| splits(&[point], &[reference]))
                .count();
            let after = references
                .iter()
                .filter(|&&reference| splits(&[reference], &[point]))
                .count();
            Outcome::returned(&format!("{before},{after}"))
        })
        .assert_conforms();
    let listed: HashSet<u32> = vectors.cases.iter().map(|case| hex(&case.input)).collect();
    for point in (0..=LAST).filter(|point| !(0xD800..=0xDFFF).contains(point)) {
        assert_eq!(screened(point), listed.contains(&point), "U+{point:04X}");
    }
}

fn normalize_case(case: &Case) -> Outcome {
    let form = form_of(case.identifier.rsplit('/').next().expect("ID/FORM"));
    let input = case.input_utf16().expect("escaped UTF-16");
    Outcome::returned_utf16(&normalize_utf16(&input, form))
}

#[test]
fn hand_picked_strings_normalize_as_java_does() {
    clean_room::load("wp1-unicode/normalizer-checks.tsv")
        .compare(normalize_case)
        .assert_conforms();
}

#[test]
fn seeded_fuzz_strings_normalize_as_java_does() {
    let vectors = clean_room::load("wp1-unicode/normalizer-fuzz-seed-20261211.tsv.gz");
    assert_eq!(vectors.seed(), Some(20_261_211));
    vectors.compare(normalize_case).assert_conforms();
}

/// N2: Unicode's own conformance file, `NormalizationTest.txt` 15.0, from
/// the path in `FROE_UCD_NORMALIZATION_TEST` (not committed: 2.6 MB).
/// Checks the UAX #15 invariants for every line: c2 = NFC(c1..c3),
/// c3 = NFD(c1..c3), c4 = NFC(c4..c5) = NFKC(c1..c5), c5 = NFD(c4..c5) =
/// NFKD(c1..c5).
#[test]
#[ignore = "needs NormalizationTest.txt 15.0; run locally"]
fn unicode_conformance_file_passes() {
    let path = std::env::var("FROE_UCD_NORMALIZATION_TEST")
        .expect("FROE_UCD_NORMALIZATION_TEST names NormalizationTest.txt");
    let text = std::fs::read_to_string(path).expect("read NormalizationTest.txt");
    let mut lines = 0;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or_default();
        if line.is_empty() || line.starts_with('@') {
            continue;
        }
        let columns: Vec<Vec<u32>> = line
            .split(';')
            .take(5)
            .map(|column| {
                column
                    .split(' ')
                    .filter(|part| !part.is_empty())
                    .map(hex)
                    .collect()
            })
            .collect();
        for (form, sources, expected) in [
            (Form::Nfc, &[0, 1, 2][..], 1),
            (Form::Nfc, &[3, 4][..], 3),
            (Form::Nfd, &[0, 1, 2][..], 2),
            (Form::Nfd, &[3, 4][..], 4),
            (Form::Nfkc, &[0, 1, 2, 3, 4][..], 3),
            (Form::Nfkd, &[0, 1, 2, 3, 4][..], 4),
        ] {
            for &source in sources {
                assert_eq!(
                    normalize_code_points(&columns[source], form),
                    columns[expected],
                    "{form:?} of column {} in {line}",
                    source + 1
                );
            }
        }
        lines += 1;
    }
    assert!(lines > 19_000, "{lines} test lines");
}

/// The full seeded parity corpus (process.md §4.5), recorded into an
/// uncommitted file named by `FROE_WP1_FUZZ` (an absolute path to the
/// probe's `fuzz SEED COUNT` output, `.tsv.gz` or `.tsv`).
#[test]
#[ignore = "needs the uncommitted full fuzz corpus; run locally"]
fn full_fuzz_corpus_normalizes_as_java_does() {
    let path = std::env::var("FROE_WP1_FUZZ").expect("FROE_WP1_FUZZ names the corpus");
    let bytes = std::fs::read(&path).expect("read the corpus");
    let compressed = std::path::Path::new(&path)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("gz"));
    let bytes = if compressed {
        clean_room::gzip::gunzip(&bytes).expect("gunzip the corpus")
    } else {
        bytes
    };
    let text = String::from_utf8(bytes).expect("ASCII vectors");
    let vectors = clean_room::VectorFile::parse(&path, &text).expect("a vector file");
    vectors.compare(normalize_case).assert_conforms();
    println!("{} cases, seed {:?}", vectors.cases.len(), vectors.seed());
}
