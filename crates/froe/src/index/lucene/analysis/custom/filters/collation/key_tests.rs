//! WP9 R23b parity: `Collator::key` against the key-layout probe
//! (`tests/fixtures/clean-room/wp9-collator-keys/`): ignorables before the
//! first primary, contractions, expansions, unmapped characters, the end
//! marker and the French modifier, at every strength x decomposition.
//! Written clean-room; no JDK or prior-port source consulted.

use super::super::decomposition::Decomposition;
use super::super::rules::{IDENTICAL, PRIMARY};
use super::Collator;
use crate::clean_room::escape::{encode_hex, escape_utf16};
use crate::clean_room::{Case, Outcome, VectorFile, load};

/// The probe's twelve keys: decomposition outer, strength inner.
fn keys(collator: &Collator, text: &[u16]) -> String {
    let mut out = Vec::with_capacity(12);
    for decomposition in [
        Decomposition::None,
        Decomposition::Canonical,
        Decomposition::Full,
    ] {
        for strength in PRIMARY..=IDENTICAL {
            let mut copy = collator.clone();
            copy.decomposition = decomposition;
            copy.strength = strength;
            out.push(encode_hex(&copy.key_bytes(text)));
        }
    }
    out.join(" ")
}

fn input(case: &Case) -> Vec<u16> {
    case.input_utf16()
        .unwrap_or_else(|_| panic!("{}: input", case.identifier))
}

/// `ID/build` builds the input's rules; `ID/N` is the twelve keys of the
/// input under the last build.
fn compare(file: &VectorFile) {
    let mut current: Option<Collator> = None;
    file.compare(|case| {
        if case.identifier.ends_with("/build") {
            match Collator::from_rules(&input(case)) {
                Ok(collator) => {
                    current = Some(collator);
                    Outcome::returned("ok")
                }
                Err(error) => {
                    current = None;
                    let message = error.message_units().map(|units| escape_utf16(&units));
                    match message {
                        Some(message) => Outcome::Threw {
                            class: error.class_name.clone(),
                            message,
                        },
                        None => Outcome::threw_without_message(&error.class_name),
                    }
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
fn key_layout_grid_matches_the_probe() {
    compare(&load("wp9-collator-keys/collator-key-grid.tsv.gz"));
}

#[test]
fn key_layout_fuzz_matches_the_probe() {
    compare(&load(
        "wp9-collator-keys/collator-key-fuzz-seed-20261211.tsv.gz",
    ));
}

/// Runs locally generated key-probe files (the 10^5 fuzz run):
/// `FROE_WP9_KEY_VECTORS=/abs/path.tsv.gz[,...]`.
#[test]
fn local_key_vectors_match_when_given() {
    let Ok(paths) = std::env::var("FROE_WP9_KEY_VECTORS") else {
        return;
    };
    for path in paths.split(',') {
        compare(&load(path));
    }
}
