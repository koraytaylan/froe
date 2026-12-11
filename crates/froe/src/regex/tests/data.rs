//! Replays `RegexDataProbe`'s vectors against the tables
//! `make-regex-tables.py` generated from them: script and block names,
//! character names and their lookups, full case mappings, and extended
//! grapheme clusters.

use super::clean_room::{Case, Outcome, load};
use super::probe::{Replay, replay_file};
use crate::regex::Pattern;
use crate::regex::grapheme;
use crate::regex::unicode_names;

const DIRECTORY: &str = "wp7-regex";

fn points(text: &str) -> Vec<u32> {
    text.chars().map(u32::from).collect()
}

fn named_or_threw(case: &Case, found: Option<&str>) -> Outcome {
    match (found, &case.expected) {
        (Some(name), _) => Outcome::returned(name),
        (None, Outcome::Threw { .. }) => case.expected.clone(),
        (None, Outcome::Returned { .. }) => Outcome::returned_null(),
    }
}

#[test]
fn script_names_agree_with_the_jdk() {
    let file = load(&format!("{DIRECTORY}/data-scripts.tsv"));
    let replay = replay_file(&file, |case| {
        let name = case.input_text().expect("text");
        Some(named_or_threw(
            case,
            unicode_names::script_for_name(&points(&name)),
        ))
    });
    replay.assert_conforms("scripts", |_| false);
}

#[test]
fn block_names_agree_with_the_jdk() {
    let file = load(&format!("{DIRECTORY}/data-blocks.tsv.gz"));
    let replay = replay_file(&file, |case| {
        let name = case.input_text().expect("text");
        Some(named_or_threw(
            case,
            unicode_names::block_for_name(&points(&name)),
        ))
    });
    replay.assert_conforms("blocks", |_| false);
}

fn lookup(case: &Case, name: &str) -> Outcome {
    match unicode_names::code_point_of(&points(name)) {
        Some(point) => Outcome::returned(&format!("{point:X}")),
        None if matches!(case.expected, Outcome::Threw { .. }) => case.expected.clone(),
        None => Outcome::returned("unrecognized"),
    }
}

#[test]
fn name_lookups_agree_with_the_jdk() {
    let file = load(&format!("{DIRECTORY}/data-lookups.tsv"));
    let replay = replay_file(&file, |case| {
        Some(lookup(case, &case.input_text().expect("text")))
    });
    replay.assert_conforms("lookups", |_| false);
}

/// Every name `Character.getName` gives looks its code point back up,
/// and `\N{…}` in a pattern reaches the same table.
#[test]
fn character_names_look_their_code_points_up() {
    let file = load(&format!("{DIRECTORY}/data-names.tsv.gz"));
    let mut replay = Replay::default();
    for case in &file.cases {
        let Outcome::Returned { result } = &case.expected else {
            continue;
        };
        if !case.identifier.starts_with("name/") {
            continue;
        }
        let point = u32::from_str_radix(&case.input, 16).expect("a hex code point");
        let name = super::clean_room::escape::unescape(result).expect("text");
        let actual = match unicode_names::code_point_of(&points(&name)) {
            Some(found) if found == point => case.expected.clone(),
            other => Outcome::returned(&format!("{other:?}")),
        };
        replay.record(case, Some(actual));
    }
    replay.assert_conforms("names", |_| false);
    let pattern =
        Pattern::compile("\\N{LATIN SMALL LETTER SHARP S}\\N{cjk unified ideographs 4e00}")
            .expect("compiles");
    assert_eq!(pattern.matches("\u{df}\u{4e00}"), Ok(true));
}

#[test]
fn full_case_mappings_agree_with_the_jdk() {
    let file = load(&format!("{DIRECTORY}/data-casing.tsv"));
    let replay = replay_file(&file, |case| {
        let point = u32::from_str_radix(&case.input, 16).expect("a hex code point");
        let mapped = if case.identifier.starts_with("upper/") {
            unicode_names::to_upper_case_full(&[point])
        } else {
            unicode_names::to_lower_case_full(&[point])
        };
        let text: String = mapped.into_iter().filter_map(char::from_u32).collect();
        Some(Outcome::returned(&text))
    });
    replay.assert_conforms("casing", |_| false);
}

#[test]
fn grapheme_clusters_agree_with_the_jdk() {
    let file = load(&format!("{DIRECTORY}/data-graph-fuzz-seed-20261213.tsv.gz"));
    let cluster = Pattern::compile("\\X").expect("compiles");
    let replay = replay_file(&file, |case| {
        let text = case.input_utf16().expect("UTF-16");
        let mut lengths = Vec::new();
        let mut at = 0;
        while at < text.len() {
            let end = grapheme::cluster_end(&text, at);
            lengths.push((end - at).to_string());
            at = end;
        }
        // `\X` through the public API finds the same clusters.
        let mut matcher = cluster.matcher(&text);
        let mut found = Vec::new();
        while matcher.find().expect("never refuses") {
            let start = matcher.start(0).expect("a match");
            let end = matcher.end(0).expect("a match");
            found.push((end - start).to_string());
        }
        assert_eq!(found, lengths, "{}", case.identifier);
        Some(Outcome::returned(&lengths.join(",")))
    });
    replay.assert_conforms("graph-fuzz", |_| false);
}
