//! The `jdk.xml` limits and the `StAX` reader's differences against what
//! `XmlLimitsProbe.java` recorded in the pinned image, for Tika's SAX
//! parser (`c1/`) and its `StAX` reader (`c3/`).
//!
//! Spec: docs/clean-room/spec-jdk-xml.md §2, §3, §5. Probe corpus:
//! tests/fixtures/clean-room/wp13-jdk-xml/. Written clean-room; no JDK or
//! prior-port source consulted.
//!
//! froe exposes a fatal error's key, not its text, so a Java outcome is
//! compared as its limit's `JAXP000100nn` code, or as "some fatal error";
//! the events delivered before it (start tags, character and whitespace
//! units) are compared exactly.

use super::input::{Rewindable, SliceStream};
use super::limits::LimitValues;
use super::sax::{self, Attribute, ContentHandler, SaxError};
use super::state::Parser;
use crate::clean_room::{self, Case, VectorFile};
use crate::tika::Undecidable;
use crate::tika::sink::Step;

/// The lowered limits the `reduced` and `fuzz` runs set as system
/// properties; they take precedence over Tika's own 20 as well.
const LOWERED: LimitValues = LimitValues {
    sax_expansions: 40,
    stax_expansions: 40,
    total_entity_size: 600,
    parameter_entity_size: 150,
    replacement_nodes: 25,
};

/// Cases froe refuses, and why the image's answer is not the document's.
const REFUSED: &[(&str, Undecidable)] = &[
    // The StAX reader opens external DTDs and entities on the file system.
    ("c3/stax/external-dtd-with-subset", Undecidable::Deployment),
    ("c3/stax/external-dtd", Undecidable::Deployment),
    ("c3/stax/external-dtd-public", Undecidable::Deployment),
    ("c3/stax/existing-external-dtd", Undecidable::Deployment),
    ("c3/stax/external-entity", Undecidable::Deployment),
    (
        "c3/stax/external-entity-standalone",
        Undecidable::Deployment,
    ),
    ("c3/stax/existing-external-entity", Undecidable::Deployment),
    ("c3/stax/external-parameter-entity", Undecidable::Deployment),
    (
        "c3/stax/existing-external-parameter-entity",
        Undecidable::Deployment,
    ),
    // A UCS-2 odd last byte paired with a byte of the thread's recycled
    // buffer (the `pool` run shows the earlier parse deciding it).
    ("c1/ucs/odd-final-byte/20", Undecidable::JvmHistory),
    ("c1/ucs/odd-final-byte/41", Undecidable::JvmHistory),
    ("c1/ucs/odd-final-byte/a", Undecidable::JvmHistory),
];

#[derive(Default)]
struct Counter {
    starts: usize,
    chars: usize,
    space: usize,
}

impl ContentHandler for Counter {
    fn start_element(&mut self, _: &str, _: &str, _: &str, _: &[Attribute]) -> Step {
        self.starts += 1;
        Ok(())
    }

    fn end_element(&mut self, _: &str, _: &str, _: &str) -> Step {
        Ok(())
    }

    fn characters(&mut self, units: &[u16]) -> Step {
        self.chars += units.len();
        Ok(())
    }

    fn ignorable_whitespace(&mut self, units: &[u16]) -> Step {
        self.space += units.len();
        Ok(())
    }
}

/// The limit code a fatal error's key stands for.
fn code_of_key(key: &str) -> Option<&'static str> {
    Some(match key {
        "EntityExpansionLimit" => "JAXP00010001",
        "ElementAttributeLimit" => "JAXP00010002",
        "MaxEntitySizeLimit" => "JAXP00010003",
        "TotalEntitySizeLimit" => "JAXP00010004",
        "MaxXMLNameLimit" => "JAXP00010005",
        "EntityReplacementLimit" => "JAXP00010007",
        _ => return None,
    })
}

/// What froe did with `bytes`, in the compared form.
fn actual(bytes: &[u8], stax: bool, values: LimitValues) -> Result<String, Undecidable> {
    let mut counter = Counter::default();
    let mut stream = SliceStream::new(bytes);
    let result = {
        let mut parser = Parser::new(Rewindable::new(&mut stream), &mut counter);
        parser.stax = stax;
        parser.limits.values = values;
        sax::run(&mut parser)
    };
    let outcome = match result {
        Ok(()) => "OK".to_owned(),
        Err(SaxError::Parse(key)) => code_of_key(&key).unwrap_or("FATAL").to_owned(),
        Err(SaxError::Undecidable(cause, _)) => return Err(cause),
        Err(other) => format!("OTHER {other:?}"),
    };
    Ok(format!(
        "s={};c={};w={}|{outcome}",
        counter.starts, counter.chars, counter.space
    ))
}

/// The probe's result in the compared form.
fn expected(case: &Case) -> String {
    let clean_room::Outcome::Returned { result } = &case.expected else {
        panic!("{}: the probe threw", case.identifier);
    };
    let (digest, outcome) = result.split_once('|').expect("a digest and an outcome");
    let outcome = if outcome == "OK" {
        "OK".to_owned()
    } else {
        outcome
            .find("JAXP000100")
            .map_or_else(|| "FATAL".to_owned(), |at| outcome[at..at + 12].to_owned())
    };
    format!("{digest}|{outcome}")
}

fn check(file: &VectorFile, values: LimitValues) {
    let mut compared = 0;
    let mut failures = Vec::new();
    for case in &file.cases {
        let stax = match case.identifier.split('/').next() {
            Some("c1") => false,
            Some("c3") => true,
            _ => continue,
        };
        if case.identifier.ends_with("fresh-counts/second-of-two") {
            continue;
        }
        compared += 1;
        let bytes = case.input_bytes().expect("hex input");
        let refused = REFUSED
            .iter()
            .find(|(id, _)| *id == case.identifier)
            .map(|(_, cause)| *cause);
        match (actual(&bytes, stax, values), refused) {
            (Err(cause), Some(wanted)) if cause == wanted => {}
            (Ok(actual), None) if actual == expected(case) => {}
            (actual, _) => failures.push(format!(
                "{} (line {}): image {}, froe {actual:?}{}",
                case.identifier,
                case.line,
                expected(case),
                refused.map_or("", |_| " (a refusal was expected)"),
            )),
        }
    }
    assert!(compared > 0, "{}: no case compared", file.name);
    assert!(
        failures.is_empty(),
        "{}: {} of {compared} cases diverge:\n{}",
        file.name,
        failures.len(),
        failures
            .iter()
            .take(30)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// The limit values the image's factories report, against froe's.
#[test]
fn the_limit_values_are_the_images() {
    let file = clean_room::load("wp13-jdk-xml/values.tsv");
    let tika = LimitValues::default();
    let name = super::limits::MAX_NAME_LIMIT.to_string();
    let attributes = super::limits::ELEMENT_ATTRIBUTE_LIMIT.to_string();
    for (config, expansions) in [("c1", tika.sax_expansions), ("c3", tika.stax_expansions)] {
        for (property, value) in [
            ("jdk.xml.entityExpansionLimit", expansions.to_string()),
            ("jdk.xml.elementAttributeLimit", attributes.clone()),
            (
                "jdk.xml.totalEntitySizeLimit",
                tika.total_entity_size.to_string(),
            ),
            (
                "jdk.xml.maxParameterEntitySizeLimit",
                tika.parameter_entity_size.to_string(),
            ),
            (
                "jdk.xml.entityReplacementLimit",
                tika.replacement_nodes.to_string(),
            ),
            ("jdk.xml.maxXMLNameLimit", name.clone()),
            ("jdk.xml.maxGeneralEntitySizeLimit", "0".to_owned()),
            ("jdk.xml.maxElementDepth", "0".to_owned()),
        ] {
            let id = format!("values/{config}/{property}");
            let case = file
                .cases
                .iter()
                .find(|case| case.identifier == id)
                .unwrap_or_else(|| panic!("{id}"));
            assert_eq!(
                case.expected,
                clean_room::Outcome::Returned { result: value },
                "{id}"
            );
        }
    }
}

#[test]
fn hand_picked_documents_meet_the_limits_where_the_image_does() {
    check(
        &clean_room::load("wp13-jdk-xml/cases.tsv.gz"),
        LimitValues::default(),
    );
}

#[test]
fn lowered_limits_count_what_the_image_counts() {
    check(&clean_room::load("wp13-jdk-xml/reduced.tsv.gz"), LOWERED);
}

#[test]
fn random_entity_documents_meet_the_lowered_limits_where_the_image_does() {
    let file = clean_room::load("wp13-jdk-xml/fuzz-seed-20261210.tsv.gz");
    assert_eq!(file.seed(), Some(20_261_210));
    check(&file, LOWERED);
}

#[test]
fn counts_start_again_for_each_parse() {
    let file = clean_room::load("wp13-jdk-xml/reduced.tsv.gz");
    for config in ["c1", "c3"] {
        let id = format!("{config}/fresh-counts/second-of-two");
        let case = file
            .cases
            .iter()
            .find(|case| case.identifier == id)
            .expect("the two-parse case");
        let clean_room::Outcome::Returned { result } = &case.expected else {
            panic!("{id}: the probe threw");
        };
        let (first, second) = result.split_once("||").expect("two outcomes");
        assert_eq!(first, second, "{id}");
        let bytes = case.input_bytes().expect("hex input");
        let once = actual(&bytes, config == "c3", LOWERED);
        assert_eq!(once.as_deref(), Ok(first), "{id}");
    }
}

#[test]
fn an_odd_ucs2_byte_paired_with_an_earlier_parses_byte_is_refused() {
    let file = clean_room::load("wp13-jdk-xml/pool.tsv");
    let outcomes: Vec<&clean_room::Outcome> = file
        .cases
        .iter()
        .filter(|case| case.identifier.starts_with("pool/c1/"))
        .map(|case| &case.expected)
        .collect();
    assert!(
        outcomes.iter().any(|outcome| *outcome != outcomes[0]),
        "the earlier parse decides the outcome"
    );
    for case in &file.cases {
        if case.identifier.starts_with("pool/c1/") {
            let bytes = case.input_bytes().expect("hex input");
            assert_eq!(
                actual(&bytes, false, LimitValues::default()),
                Err(Undecidable::JvmHistory),
                "{}",
                case.identifier
            );
        }
    }
}

/// The full local parity corpus: `XmlLimitsProbe fuzz SEED COUNT` output
/// named by `FROE_WP13_PARITY_CORPUS` (a path relative to the clean-room
/// fixtures), run with `--ignored`.
#[test]
#[ignore = "needs a locally generated corpus"]
fn the_local_parity_corpus_matches_the_image() {
    let path = std::env::var("FROE_WP13_PARITY_CORPUS").expect("FROE_WP13_PARITY_CORPUS");
    check(&clean_room::load(&path), LOWERED);
}
