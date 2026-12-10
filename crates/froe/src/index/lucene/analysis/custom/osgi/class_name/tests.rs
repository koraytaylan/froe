//! The name checks against what `ClassNameProbe.java` recorded in the
//! pinned image: `Class.forName(name, false, loader)` with a loader that
//! answers `java.lang.Object` alone and names what it was asked.
//!
//! Spec: docs/clean-room/spec-jdk-classloading.md §2.1. Written
//! clean-room; no JDK (`HotSpot` included) or prior-port source consulted.

use super::{Checked, Element, check};
use crate::clean_room::{self, Case, Outcome};

const OBJECT: &str = "java.lang.Object";

/// What the probe's `forName` gives for the case's name.
fn for_name(case: &Case) -> Outcome {
    let name = case.input_utf16().expect("escaped input");
    let object: Vec<u16> = OBJECT.encode_utf16().collect();
    let asked = |what: &[u16]| {
        if what == object {
            None
        } else {
            let mut result: Vec<u16> = "loader:".encode_utf16().collect();
            result.extend_from_slice(what);
            Some(Outcome::returned_utf16(&result))
        }
    };
    let class = || {
        let mut result: Vec<u16> = "class:".encode_utf16().collect();
        result.extend_from_slice(&name);
        Outcome::returned_utf16(&result)
    };
    match check(&name) {
        Checked::Rejected(message) => Outcome::Threw {
            class: "java.lang.ClassNotFoundException".to_owned(),
            message: clean_room::escape::escape_utf16(&message),
        },
        Checked::Instance => asked(&name).unwrap_or_else(class),
        Checked::Array(_, Element::Primitive) => class(),
        Checked::Array(_, Element::Class(element)) => asked(&element).unwrap_or_else(class),
    }
}

#[test]
fn names_the_image_rejected_before_its_loader() {
    clean_room::load("wp14-jdk-classloading/names.tsv.gz")
        .compare(for_name)
        .assert_conforms();
}

#[test]
fn random_names_meet_the_checks_as_in_the_image() {
    let file = clean_room::load("wp14-jdk-classloading/fuzz-seed-20261210.tsv.gz");
    assert_eq!(file.seed(), Some(20_261_210));
    file.compare(for_name).assert_conforms();
}

#[test]
fn a_name_too_long_for_a_symbol_has_the_cut_message() {
    let name: Vec<u16> = std::iter::repeat_n(0x4E2D, 21_846).collect();
    let Checked::Rejected(message) = check(&name) else {
        panic!("65,538 bytes are too long");
    };
    let mut expected: Vec<u16> = "Class name exceeds maximum length of 65535: "
        .encode_utf16()
        .collect();
    expected.extend(std::iter::repeat_n(0x4E2D, 326));
    expected.push(0x00E4);
    assert_eq!(message, expected);
    let exact: Vec<u16> = std::iter::repeat_n(0x4E2D, 21_845).collect();
    assert_eq!(check(&exact), Checked::Instance);
}

/// The full local corpus: `ClassNameProbe fuzz SEED COUNT` output named by
/// `FROE_WP14_PARITY_CORPUS` (an absolute path; split a large corpus into
/// files of 100,000 cases, each with the header and its `# end:` trailer,
/// to stay under the harness's inflate limit), run with `--ignored`.
#[test]
#[ignore = "needs a locally generated corpus"]
fn the_local_parity_corpus_matches_the_image() {
    let path = std::env::var("FROE_WP14_PARITY_CORPUS").expect("FROE_WP14_PARITY_CORPUS");
    clean_room::load(&path).compare(for_name).assert_conforms();
}
