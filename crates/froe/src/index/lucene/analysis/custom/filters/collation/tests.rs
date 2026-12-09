//! Checks of the collator's data against what the image recorded; the
//! filter itself runs in the `collation` vector family.

use std::path::PathBuf;

use super::locales::{full_rules, resolve, unescape};
use super::tables::build;
use super::{Collator, encode};

/// `String.hashCode` of UTF-16 units.
fn java_hash(units: &[u16]) -> i32 {
    units.iter().fold(0i32, |hash, &unit| {
        hash.wrapping_mul(31).wrapping_add(i32::from(unit))
    })
}

fn fixture(name: &str) -> String {
    let path: PathBuf = [
        env!("CARGO_MANIFEST_DIR"),
        "tests/fixtures/lucene-custom-analysis",
        name,
    ]
    .iter()
    .collect();
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

#[test]
fn locales_resolve_as_the_image_does() {
    let text = fixture("collation-locales.txt");
    let mut checked = 0;
    let mut failures = Vec::new();
    for line in text.lines().filter(|line| !line.starts_with('#')) {
        let fields: Vec<&str> = line.split('\t').collect();
        let [language, country, variant, length, hash] = fields[..] else {
            panic!("malformed line {line}");
        };
        let language = String::from_utf16_lossy(&unescape(language));
        let country = String::from_utf16_lossy(&unescape(country));
        let variant = String::from_utf16_lossy(&unescape(variant));
        let rules = full_rules(resolve(&language, &country, &variant));
        checked += 1;
        if rules.len().to_string() != length || java_hash(&rules).to_string() != hash {
            failures.push(format!("{language:?} {country:?} {variant:?}"));
        }
    }
    assert!(checked > 8000, "only {checked} triples");
    assert!(
        failures.is_empty(),
        "{} of {checked} differ: {:?}",
        failures.len(),
        &failures[..failures.len().min(20)]
    );
}

#[test]
fn every_bundle_parses() {
    let text = include_str!("../../data/jdk/collation-rules.txt");
    for line in text.lines().filter(|line| !line.starts_with('#')) {
        let (name, _) = line.split_once('\t').expect("bundle line");
        if let Err(error) = build(&full_rules(name)) {
            panic!("{name}: {error}");
        }
    }
}

#[test]
fn binary_encoding_matches_lucene() {
    // IndexableBinaryStringTools' own example sizes: (8n + 14) / 15 + 1 chars.
    for length in 0..40_usize {
        let bytes: Vec<u8> = (0..length).map(|at| (at * 37 + 11) as u8).collect();
        let expected = if length == 0 {
            0
        } else {
            (8 * length).div_ceil(15) + 1
        };
        assert_eq!(encode(&bytes).len(), expected, "length {length}");
    }
    assert_eq!(encode(&[0xff, 0xff]), vec![0x7fff, 0x4000, 0]);
}

#[test]
fn a_custom_collator_orders_keys() {
    let rules: Vec<u16> = "< a < b < c".encode_utf16().collect();
    let collator = Collator::from_rules(&rules).expect("rules");
    let key = |text: &str| {
        collator
            .key_bytes(&text.encode_utf16().collect::<Vec<_>>())
            .expect("key")
    };
    assert!(key("a") < key("b"));
    assert!(key("b") < key("c"));
}
