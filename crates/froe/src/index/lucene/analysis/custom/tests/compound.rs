//! The compound-word filters and the word delimiter filter against the
//! image's vectors.
//!
//! The hyphenation grammar's system identifier expands against the Sling
//! process's `user.dir`, `/opt/sling`, in the port as in the image (where
//! `run.sh` runs the JVM), whatever directory the tests run in.

use super::assert_family;

#[test]
fn word_delimiter_matches_the_image() {
    assert_family("word-delimiter");
}

#[test]
fn dictionary_compound_matches_the_image() {
    assert_family("compound-dictionary");
}

#[test]
fn hyphenation_compound_matches_the_image() {
    assert_family("compound-hyphenation");
}

#[test]
fn hyphenation_grammars_match_the_image() {
    assert_family("compound-grammars");
}

#[test]
fn grammar_versions_and_encodings_match_the_image() {
    assert_family("compound-xml");
}

#[test]
fn grammar_structure_matches_the_image() {
    assert_family("compound-xml-structure");
}

#[test]
fn malformed_grammars_fail_as_in_the_image() {
    assert_family("compound-malformed");
}
