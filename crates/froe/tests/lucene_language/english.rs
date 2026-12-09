//! The English filters — Porter, `KStem`, minimal, possessive — replayed
//! against the image's output (`fixtures/lucene-language/english/`).

use super::support::replay_filter;

#[test]
fn porter_stem_matches_lucene_on_porter_and_snowball_vocabularies() {
    replay_filter("english/00-porterstem.tsv");
}

#[test]
fn kstem_matches_lucene_on_krovetz_examples_and_english_vocabulary() {
    replay_filter("english/01-kstem.tsv");
}

#[test]
fn english_minimal_stem_matches_lucene() {
    replay_filter("english/02-englishminimalstem.tsv");
}

#[test]
fn english_possessive_strips_curly_apostrophes_from_lucene_36() {
    replay_filter("english/03-englishpossessive.tsv");
    replay_filter("english/05-englishpossessive.tsv");
}

#[test]
fn english_possessive_strips_only_ascii_apostrophes_before_lucene_36() {
    replay_filter("english/04-englishpossessive.tsv");
}

#[test]
fn english_possessive_refuses_without_a_match_version() {
    replay_filter("english/06-englishpossessive.tsv");
}

#[test]
fn english_factories_refuse_unknown_parameters_and_bad_versions() {
    replay_filter("english/07-porterstem.tsv");
    replay_filter("english/09-englishminimalstem.tsv");
}

#[test]
fn english_factory_names_are_case_insensitive() {
    replay_filter("english/08-kstem.tsv");
}
