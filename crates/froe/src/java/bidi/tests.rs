//! `java.text.Bidi` against the pinned JDK: every vector `BidiProbe.java`
//! recorded (`tests/fixtures/clean-room/wp10-bidi/`), through the
//! clean-room harness.
//!
//! Spec: `docs/clean-room/spec-java-bidi.md`. Written clean-room; no JDK
//! or prior-port source consulted.

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;

use super::data::{self, Class};
use super::{
    Bidi, DIRECTION_DEFAULT_LEFT_TO_RIGHT, DIRECTION_DEFAULT_RIGHT_TO_LEFT,
    DIRECTION_LEFT_TO_RIGHT, DIRECTION_RIGHT_TO_LEFT, check_reorder, reorder_visually,
};

use crate::clean_room;

use clean_room::{Case, Outcome, VectorFile};

fn hex_levels(bidi: &Bidi, length: usize) -> String {
    (0..length).fold(String::new(), |mut out, at| {
        let _ = write!(out, "{:02x}", bidi.level_at(at));
        out
    })
}

/// The probe's `describe(text, flags)`.
pub(super) fn describe(text: &[u16], flags: i32) -> Outcome {
    let bidi = Bidi::new(text, flags);
    let count = bidi.run_count();
    let run_levels: Vec<i32> = (0..count)
        .map(|run| i32::from(bidi.run_level(run)))
        .collect();
    if let Some((class, message)) = check_reorder(&run_levels) {
        return Outcome::threw(class, &message);
    }
    let runs: Vec<String> = (0..count)
        .map(|run| {
            format!(
                "{}-{}:{}",
                bidi.run_start(run),
                bidi.run_limit(run),
                bidi.run_level(run)
            )
        })
        .collect();
    let mut order: Vec<usize> = (0..count).collect();
    reorder_visually(&run_levels, &mut order);
    let order: Vec<String> = order.iter().map(ToString::to_string).collect();
    Outcome::returned(&format!(
        "b={} m={} t={},{} l={} r={} v={}",
        bidi.base_level(),
        u8::from(bidi.is_mixed()),
        u8::from(bidi.is_left_to_right()),
        u8::from(bidi.is_right_to_left()),
        hex_levels(&bidi, text.len()),
        runs.join(","),
        order.join(",")
    ))
}

fn flags_named(name: &str) -> i32 {
    match name {
        "dltr" => DIRECTION_DEFAULT_LEFT_TO_RIGHT,
        "drtl" => DIRECTION_DEFAULT_RIGHT_TO_LEFT,
        "ltr" => DIRECTION_LEFT_TO_RIGHT,
        "rtl" => DIRECTION_RIGHT_TO_LEFT,
        other => panic!("flags {other}"),
    }
}

/// The Rust answer to a text case (`…/FLAGS`) or a reorder case.
fn answer(case: &Case) -> Outcome {
    if case.identifier.starts_with("reorder/") || case.identifier.starts_with("hand-reorder/") {
        return reorder_answer(&case.input);
    }
    let flags = flags_named(case.identifier.rsplit('/').next().expect("an id"));
    describe(&case.input_utf16().expect("an escaped input"), flags)
}

/// `levels;start;count`: the probe's `reorderCase`.
fn reorder_answer(input: &str) -> Outcome {
    let fields: Vec<&str> = input.split(';').collect();
    let levels: Vec<i32> = fields[0]
        .split(',')
        .filter(|field| !field.is_empty())
        .map(|field| field.parse().expect("a level"))
        .collect();
    let start: usize = fields[1].parse().expect("a start");
    let count: usize = fields[2].parse().expect("a count");
    let window = &levels[start.min(levels.len())..(start + count).min(levels.len())];
    if let Some((class, message)) = check_reorder(window) {
        return Outcome::threw(class, &message);
    }
    let mut objects: Vec<usize> = (0..levels.len()).collect();
    reorder_visually(window, &mut objects[start..start + count]);
    let objects: Vec<String> = objects.iter().map(ToString::to_string).collect();
    Outcome::returned(&objects.join(","))
}

fn conforms(path: &str) {
    clean_room::load(path).compare(answer).assert_conforms();
}

#[test]
fn hand_picked_texts_resolve_as_the_image_does() {
    conforms("wp10-bidi/bidi-hand.tsv");
}

#[test]
fn every_pair_of_the_class_alphabet_resolves_as_the_image_does() {
    conforms("wp10-bidi/bidi-pairs.tsv.gz");
}

#[test]
fn every_triple_of_the_class_alphabet_resolves_as_the_image_does() {
    conforms("wp10-bidi/bidi-triples.tsv.gz");
}

#[test]
fn random_texts_resolve_as_the_image_does() {
    conforms("wp10-bidi/bidi-fuzz-seed-20261213.tsv.gz");
}

#[test]
fn pdf_shaped_texts_resolve_as_the_image_does() {
    conforms("wp10-bidi/bidi-pdfbox-seed-20261213.tsv.gz");
}

#[test]
fn deep_embeddings_brackets_and_paragraphs_resolve_as_the_image_does() {
    conforms("wp10-bidi/bidi-deep-seed-20261213.tsv.gz");
}

/// Every 19th text of the grid around an isolate a paragraph separator
/// leaves open (the full grid was run locally; see `provenance.md`).
#[test]
fn isolates_left_open_across_paragraphs_match_the_image() {
    conforms("wp10-bidi/bidi-fsigrid-step19.tsv.gz");
}

#[test]
fn reordering_matches_the_image() {
    conforms("wp10-bidi/bidi-reorder-seed-20261213.tsv.gz");
}

/// The probe's per-code-point signature contexts (`X` is the code point)
/// and the flags each runs under.
const CONTEXTS: [(&str, i32); 16] = [
    ("X", DIRECTION_DEFAULT_LEFT_TO_RIGHT),
    ("X", DIRECTION_DEFAULT_RIGHT_TO_LEFT),
    ("X1", DIRECTION_RIGHT_TO_LEFT),
    ("1X1", DIRECTION_RIGHT_TO_LEFT),
    ("\u{661}X\u{661}", DIRECTION_RIGHT_TO_LEFT),
    ("X1%", DIRECTION_LEFT_TO_RIGHT),
    ("\u{5D0}X", DIRECTION_LEFT_TO_RIGHT),
    ("1,X1", DIRECTION_RIGHT_TO_LEFT),
    ("\u{5D0}Xa", DIRECTION_DEFAULT_LEFT_TO_RIGHT),
    ("\u{5D0}X\u{5D0}", DIRECTION_LEFT_TO_RIGHT),
    ("Xa\u{5D0}", DIRECTION_LEFT_TO_RIGHT),
    ("\u{202B}aXa", DIRECTION_LEFT_TO_RIGHT),
    ("X\u{5D0}", DIRECTION_DEFAULT_LEFT_TO_RIGHT),
    ("Xa", DIRECTION_RIGHT_TO_LEFT),
    ("\u{2067}aXa", DIRECTION_LEFT_TO_RIGHT),
    ("\u{5D0}X\t\u{5D0}", DIRECTION_LEFT_TO_RIGHT),
];

/// The probe's `signature(point)` for a stand-in code point.
fn signature(point: u32) -> String {
    let mut self_units = Vec::new();
    crate::java::unicode::push_utf16(&mut self_units, point);
    let mut parts = Vec::new();
    for (context, flags) in CONTEXTS {
        let mut text: Vec<u16> = Vec::new();
        for character in context.chars() {
            if character == 'X' {
                text.extend_from_slice(&self_units);
            } else {
                let mut buffer = [0; 2];
                text.extend_from_slice(character.encode_utf16(&mut buffer));
            }
        }
        let bidi = Bidi::new(&text, flags);
        parts.push(format!(
            "{}:{}",
            bidi.base_level(),
            hex_levels(&bidi, text.len())
        ));
    }
    parts.join("/")
}

/// One representative code point of every class, BMP and supplementary.
fn representative(class: Class, supplementary: bool) -> Option<u32> {
    let range = if supplementary {
        0x1_0000..0x11_0000
    } else {
        0..0x1_0000
    };
    range
        .filter(|point| !(0xD800..0xE000).contains(point))
        .find(|&point| data::class(point) == class && data::opening_key(point).is_none())
}

#[test]
fn every_code_point_has_the_class_the_image_gives_it() {
    let vectors = clean_room::load("wp10-bidi/bidi-classes.tsv.gz");
    let mut signatures: HashMap<(Class, bool), String> = HashMap::new();
    let mut checked = 0u32;
    let comparison = vectors.compare(|case| {
        let (first, last) = case.input.split_once("..").expect("a range");
        let first = u32::from_str_radix(first, 16).expect("hex");
        let last = u32::from_str_radix(last, 16).expect("hex");
        for point in first..=last {
            checked += 1;
            let key = (data::class(point), point >= 0x1_0000);
            let signature = signatures
                .entry(key)
                .or_insert_with(|| signature(point))
                .clone();
            if Outcome::returned(&signature) != case.expected {
                return Outcome::returned(&format!("U+{point:04X}: {signature}"));
            }
        }
        case.expected.clone()
    });
    comparison.assert_conforms();
    assert_eq!(checked, 0x11_0000);
}

#[test]
fn the_signatures_tell_every_class_apart() {
    let mut seen: HashMap<String, Class> = HashMap::new();
    for class in Class::ALL {
        let point = representative(class, false).expect("every class has a BMP code point");
        if let Some(other) = seen.insert(signature(point), class) {
            panic!("{class:?} and {other:?} share a signature");
        }
    }
    // The sweep keys supplementary code points apart (a surrogate pair is
    // two units), so the classes they carry must differ there too: BN for
    // the noncharacters and E0000..E0FFF, R/AL for the RTL default blocks.
    let mut seen: HashMap<String, Class> = HashMap::new();
    let mut classes = 0;
    for class in Class::ALL {
        let Some(point) = representative(class, true) else {
            continue;
        };
        classes += 1;
        if let Some(other) = seen.insert(signature(point), class) {
            panic!("supplementary {class:?} and {other:?} share a signature");
        }
    }
    assert!(classes >= 9, "only {classes} classes outside the BMP");
}

/// Every code point of the blocks the UCD `@missing` defaults give a class
/// other than L (and the one on each side), plus every plane's
/// noncharacters, one by one against the image's own signature.
#[test]
fn the_ucd_default_blocks_have_the_images_classes() {
    let vectors = clean_room::load("wp10-bidi/bidi-defaults.tsv.gz");
    let mut noncharacters = 0;
    let comparison = vectors.compare(|case| {
        let point = u32::from_str_radix(&case.input, 16).expect("hex");
        if point & 0xFFFE == 0xFFFE || (0xFDD0..=0xFDEF).contains(&point) {
            assert_eq!(data::class(point), Class::BN, "U+{point:04X}");
            noncharacters += 1;
        }
        Outcome::returned(&signature(point))
    });
    comparison.assert_conforms();
    assert_eq!(noncharacters, 17 * 2 + 32);
}

#[test]
fn bracket_pairs_are_the_images() {
    let vectors: VectorFile = clean_room::load("wp10-bidi/bidi-brackets.tsv");
    let mut expected = BTreeSet::new();
    let mut count = None;
    for case in &vectors.cases {
        if case.identifier == "brackets/count" {
            count = Some(case.expected.clone());
            continue;
        }
        let (open, close) = case.input.split_once(',').expect("a pair");
        let open = u32::from_str_radix(open, 16).expect("hex");
        let close = u32::from_str_radix(close, 16).expect("hex");
        // An embedding or isolate initiator followed by its terminator also
        // changes the second character's level in the sweep's context;
        // only ON characters can be brackets.
        if data::class(open) == Class::ON {
            expected.insert((open, close));
        } else {
            assert!(
                matches!(
                    data::class(open),
                    Class::LRE | Class::RLE | Class::LRI | Class::RLI | Class::FSI
                ),
                "U+{open:04X}"
            );
        }
    }
    let mut actual = BTreeSet::new();
    for &(open, _) in data::bracket_pairs() {
        for close in open + 1..=open + 3 {
            if data::closing_key(close).is_some()
                && data::closing_key(close) == data::opening_key(open)
            {
                actual.insert((open, close));
            }
        }
    }
    let format = |pairs: Vec<&(u32, u32)>| {
        pairs
            .iter()
            .map(|(open, close)| format!("{open:04X}-{close:04X}"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    assert!(
        actual == expected,
        "only in the table: {}; only in the image: {}",
        format(actual.difference(&expected).collect()),
        format(expected.difference(&actual).collect())
    );
    assert_eq!(
        count,
        Some(Outcome::returned(&(vectors.cases.len() - 1).to_string()))
    );
}

/// The large local runs `docs/clean-room/process.md` asks for: set
/// `FROE_WP10_FUZZ` to `:`-separated vector files written by
/// `BidiProbe.java` with a large count (or its `ucd` mode).
#[test]
#[ignore = "needs locally generated vector files"]
fn large_local_runs_conform() {
    let paths = std::env::var("FROE_WP10_FUZZ").expect("FROE_WP10_FUZZ");
    for path in paths.split(':') {
        let bytes = std::fs::read(path).expect("read a vector file");
        let gzipped = std::path::Path::new(path)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("gz"));
        let bytes = if gzipped {
            clean_room::gzip::gunzip(&bytes).expect("gunzip")
        } else {
            bytes
        };
        let text = String::from_utf8(bytes).expect("ASCII");
        let vectors = VectorFile::parse(path, &text).expect("a vector file");
        let comparison = vectors.compare(answer);
        eprintln!("{path}: {} cases", comparison.compared);
        // Every divergence, one per line, for analysis.
        for divergence in &comparison.divergences {
            eprintln!(
                "DIVERGE {}\t{}\t{}\t{}",
                divergence.case.identifier,
                divergence.case.input,
                divergence.expected,
                divergence.actual
            );
        }
        comparison.assert_conforms();
    }
}

#[test]
fn fifty_thousand_unmatched_brackets_and_many_fsis_finish_promptly() {
    let mut brackets = vec![u16::from(b'('); 25_000];
    brackets.extend(std::iter::repeat_n(u16::from(b']'), 25_000));
    let bidi = Bidi::new(&brackets, DIRECTION_DEFAULT_LEFT_TO_RIGHT);
    assert_eq!(bidi.base_level(), 0);

    // Unclosed FSIs in a paragraph followed by another paragraph (`\nA`).
    let mut fsis = vec![0x2068_u16; 25_000];
    fsis.push(u16::from(b'\n'));
    fsis.push(u16::from(b'A'));
    let bidi = Bidi::new(&fsis, DIRECTION_DEFAULT_LEFT_TO_RIGHT);
    assert_eq!(bidi.base_level(), 0);

    // Single paragraph of 25,000 FSIs.
    let single_fsis = vec![0x2068_u16; 25_000];
    let bidi = Bidi::new(&single_fsis, DIRECTION_DEFAULT_LEFT_TO_RIGHT);
    assert_eq!(bidi.base_level(), 0);
}
