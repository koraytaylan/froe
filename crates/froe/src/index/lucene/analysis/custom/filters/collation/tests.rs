//! WP9 parity: the collator against the `wp9-collator` probe vectors
//! (`tests/fixtures/clean-room/wp9-collator/`) and the locale resolution
//! vectors of `lucene-custom-analysis/collation-locales.txt`.

use std::path::Path;

use super::collator::Collator;
use super::decomposition::Decomposition;
use super::locales::{collator_of, is_available, rules_of, tailoring_for, tailoring_of_available};
use super::table::NULL_ORDER;
use super::{IDENTICAL, PRIMARY};
use crate::clean_room::escape::{encode_hex, escape_utf16, unescape_utf16};
use crate::clean_room::{Case, Outcome, VectorFile, load};
use crate::index::lucene::analysis::custom::error::JavaException;

const DECOMPOSITIONS: [Decomposition; 3] = [
    Decomposition::None,
    Decomposition::Canonical,
    Decomposition::Full,
];

fn hex(bytes: &[u8]) -> String {
    encode_hex(bytes)
}

/// The probe's twelve keys: decomposition outer, strength inner.
fn keys(collator: &Collator, text: &[u16]) -> String {
    let mut out = Vec::with_capacity(12);
    for decomposition in DECOMPOSITIONS {
        for strength in PRIMARY..=IDENTICAL {
            let mut copy = collator.clone();
            copy.decomposition = decomposition;
            copy.strength = strength;
            out.push(hex(&copy.key_bytes(text)));
        }
    }
    out.join(" ")
}

fn threw(error: &JavaException) -> Outcome {
    let message = error.message_units().map(|units| escape_utf16(&units));
    match message {
        Some(message) => Outcome::Threw {
            class: error.class_name.clone(),
            message,
        },
        None => Outcome::threw_without_message(&error.class_name),
    }
}

fn input(case: &Case) -> Vec<u16> {
    case.input_utf16()
        .unwrap_or_else(|_| panic!("{}: input", case.identifier))
}

/// A rules corpus: `ID/build` (or a bare `ID`) builds the input's rules;
/// `ID/N` is the twelve keys of the input under the last build.
fn compare_rules(file: &VectorFile) {
    let mut current: Option<Collator> = None;
    file.compare(|case| {
        let identifier = case.identifier.as_str();
        if identifier.ends_with("/build") || !identifier.contains('/') {
            match Collator::from_rules(&input(case)) {
                Ok(collator) => {
                    current = Some(collator);
                    Outcome::returned("ok")
                }
                Err(error) => {
                    current = None;
                    threw(&error)
                }
            }
        } else {
            match current.as_ref() {
                Some(collator) => Outcome::returned(&keys(collator, &input(case))),
                None => Outcome::returned("(no collator: the build diverged)"),
            }
        }
    })
    .assert_conforms();
}

#[test]
fn hand_rules_match_the_probe() {
    compare_rules(&load("wp9-collator/collator-hand.tsv.gz"));
}

#[test]
fn prenormalisation_faults_match_the_probe() {
    compare_rules(&load("wp9-collator/collator-faults.tsv.gz"));
}

#[test]
fn parse_errors_display_units_as_the_probe() {
    compare_rules(&load("wp9-collator/collator-display.tsv.gz"));
}

#[test]
fn seeded_fuzz_matches_the_probe() {
    compare_rules(&load("wp9-collator/collator-fuzz-seed-20261213.tsv.gz"));
}

#[test]
fn supplementary_planes_alias_as_the_probe() {
    compare_rules(&load("wp9-collator/collator-planes.tsv.gz"));
}

#[test]
fn lone_surrogates_match_the_probe() {
    compare_rules(&load("wp9-collator/collator-surrogates.tsv.gz"));
}

#[test]
fn expanding_reset_grid_matches_the_probe() {
    compare_rules(&load("wp9-collator/collator-resets-stride-20.tsv.gz"));
}

/// The root collator's TERTIARY keys at NO and FULL decomposition.
fn compare_points(file: &VectorFile) {
    let root = collator_of(None).expect("the root collator");
    let mut full = root.clone();
    full.decomposition = Decomposition::Full;
    file.compare(|case| {
        let text = input(case);
        let no = hex(&root.key_bytes(&text));
        let full = hex(&full.key_bytes(&text));
        Outcome::returned(&format!("{no} {full}"))
    })
    .assert_conforms();
}

#[test]
fn per_code_point_root_keys_match_the_probe() {
    compare_points(&load("wp9-collator/collator-points.tsv.gz"));
}

/// `toString()` of a probe tag `language|script|country|variant`.
fn tag_key(tag: &str) -> String {
    let parts: Vec<&str> = tag.split('|').collect();
    let [language, script, country, variant] = parts[..] else {
        panic!("tag {tag}");
    };
    let mut out = language.to_owned();
    if !country.is_empty() || !variant.is_empty() || !script.is_empty() {
        out.push('_');
        out.push_str(country);
    }
    if !variant.is_empty() {
        out.push('_');
        out.push_str(variant);
    }
    if !script.is_empty() {
        out.push_str("_#");
        out.push_str(script);
    }
    out
}

/// A locale corpus: `l/TAG/defaults` is the strength and decomposition,
/// `l/TAG/N` and `t/TAG/N` the twelve keys under the locale's collator.
fn compare_locales(file: &VectorFile) {
    // `toString()` by tag, from the `defaults` rows (it can carry an
    // extension the tag lacks, as `ja_JP_JP_#u-ca-japanese` does).
    let mut keys_by_tag = std::collections::HashMap::new();
    file.compare(|case| {
        let mut parts = case.identifier.splitn(3, '/');
        let (_, tag, row) = (
            parts.next(),
            parts.next().expect("a tag"),
            parts.next().expect("a row"),
        );
        if row == "defaults" {
            let key = String::from_utf16(&input(case)).expect("a locale name");
            keys_by_tag.insert(tag.to_owned(), key);
        }
        let key = keys_by_tag
            .get(tag)
            .cloned()
            .unwrap_or_else(|| tag_key(tag));
        assert!(is_available(&key), "{key} is not available");
        let tailoring = tailoring_of_available(&key);
        let collator = collator_of(tailoring).expect("a locale collator");
        if row == "defaults" {
            let decomposition = match collator.decomposition {
                Decomposition::None => 0,
                Decomposition::Canonical => 1,
                Decomposition::Full => 2,
            };
            Outcome::returned(&format!("{} {decomposition}", collator.strength))
        } else {
            Outcome::returned(&keys(&collator, &input(case)))
        }
    })
    .assert_conforms();
}

#[test]
fn every_available_locale_matches_the_probe() {
    compare_locales(&load("wp9-collator/collator-locales.tsv.gz"));
}

#[test]
fn tailoring_sensitive_texts_match_the_probe() {
    compare_locales(&load("wp9-collator/collator-tailorings.tsv.gz"));
}

/// `String.hashCode`.
fn java_hash(units: &[u16]) -> i32 {
    units.iter().fold(0i32, |hash, &unit| {
        hash.wrapping_mul(31).wrapping_add(i32::from(unit))
    })
}

#[test]
fn locale_resolution_matches_the_image() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/lucene-custom-analysis/collation-locales.txt");
    let text = std::fs::read_to_string(&path).expect("collation-locales.txt");
    let mut checked = 0;
    let mut diverging = Vec::new();
    for line in text.lines().filter(|line| !line.starts_with('#')) {
        let fields: Vec<&str> = line.split('\t').collect();
        let [language, country, variant, length, hash] = fields[..] else {
            panic!("line {line:?}");
        };
        let field = |text: &str| {
            String::from_utf16(&unescape_utf16(text).expect("an escaped field"))
                .expect("well-formed")
        };
        let (language, country, variant) = (field(language), field(country), field(variant));
        let rules = rules_of(tailoring_for(&language, &country, &variant));
        let got = (rules.len().to_string(), java_hash(&rules).to_string());
        if got != (length.to_owned(), hash.to_owned()) {
            diverging.push(format!("{language:?} {country:?} {variant:?}: {got:?}"));
        }
        checked += 1;
    }
    assert_eq!(checked, 8680);
    assert!(
        diverging.is_empty(),
        "{} diverge: {:?}",
        diverging.len(),
        &diverging[..diverging.len().min(20)]
    );
}

#[test]
fn u11938_is_not_a_composed_character() {
    // WP1: U+11938 has a canonical decomposition (U+11935 U+11930), but
    // the pinned JDK's collator leaves it unmapped, unlike every other
    // decomposable code point.
    let root = collator_of(None).expect("the root collator");
    let text = [0xd806, 0xdd38];
    assert_eq!(
        root.table_elements(&text),
        vec![0x7fff_0000, 0xd806_0000, 0xdd38_0000],
    );
    assert!(!root.table_elements(&text).contains(&NULL_ORDER));
}

/// Prints the elements and keys of one case, for fitting:
/// `FROE_WP9_DEBUG='<escaped rules>\t<escaped text>'`, with `--nocapture`.
#[test]
fn debug_case_when_given() {
    let Ok(spec) = std::env::var("FROE_WP9_DEBUG") else {
        return;
    };
    let (rules, text) = spec.split_once('\t').expect("rules TAB text");
    let rules = unescape_utf16(rules).expect("rules");
    let text = unescape_utf16(text).expect("text");
    let collator = Collator::from_rules(&rules).expect("built");
    for decomposition in DECOMPOSITIONS {
        let mut copy = collator.clone();
        copy.decomposition = decomposition;
        let elements: Vec<String> = copy
            .table_elements(&text)
            .iter()
            .map(|e| format!("{e:x}"))
            .collect();
        eprintln!("{decomposition:?}: {}", elements.join(" "));
    }
    eprintln!("{}", keys(&collator, &text));
}

/// Runs a locally generated probe file (for the 10^6 fuzz run):
/// `FROE_WP9_VECTORS=/abs/path.tsv.gz[,...]`.
#[test]
fn local_vectors_match_when_given() {
    let Ok(paths) = std::env::var("FROE_WP9_VECTORS") else {
        return;
    };
    for path in paths.split(',') {
        // An absolute path replaces the fixture root it is joined to.
        let file = load(path);
        if file.cases.first().is_some_and(|case| {
            case.identifier.starts_with(['l', 't']) && case.identifier.contains('|')
        }) {
            compare_locales(&file);
        } else if file.cases.first().is_some_and(|case| {
            !case.identifier.contains('/') && u32::from_str_radix(&case.identifier, 16).is_ok()
        }) {
            compare_points(&file);
        } else {
            compare_rules(&file);
        }
    }
}
