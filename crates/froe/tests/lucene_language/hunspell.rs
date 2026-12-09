//! The 4.7.2 Hunspell stem filter replayed against the image's output
//! (`fixtures/lucene-language/hunspell/`): Lucene's own test dictionaries,
//! hand-made ones for each directive and refusal, pairs written in
//! multi-byte charsets, and forty seeded synthetic affix/dictionary pairs.

use super::support::replay_filter;

/// Every vector file of the group whose name starts with `prefix`.
fn vectors(prefix: &str) -> Vec<String> {
    let names: Vec<String> = super::inflate::fixture_names("hunspell")
        .into_iter()
        .filter(|name| {
            std::path::Path::new(name)
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("tsv"))
                && name.starts_with(prefix)
                && name != "charset-vectors.tsv"
        })
        .collect();
    assert!(!names.is_empty(), "no vectors start with {prefix}");
    names
}

fn replay_all(prefix: &str) {
    for name in vectors(prefix) {
        replay_filter(&format!("hunspell/{name}"));
    }
}

#[test]
fn hunspell_matches_lucene_on_its_own_test_dictionaries() {
    replay_all("lucene-");
}

#[test]
fn hunspell_matches_lucene_on_each_directive_and_refusal() {
    replay_all("h-");
}

#[test]
fn hunspell_factory_parameters_and_resources_behave_as_lucene() {
    for prefix in [
        "lenient",
        "cap",
        "multi",
        "nodic",
        "spacedic",
        "missing",
        "no",
        "unknownparam",
        "v30",
    ] {
        replay_all(prefix);
    }
}

#[test]
fn hunspell_reads_every_charset_family_as_the_jvm_does() {
    replay_all("cs-");
}

/// `x-JISAutoDetect` dictionaries whose first non-ASCII byte comes just
/// before, or well before, the end of a reader's 8,192-byte read: the
/// image chooses `Shift_JIS` or `EUC-JP` from what that read holds.
#[test]
fn hunspell_detects_jis_encodings_from_the_read_that_holds_them() {
    replay_all("jis-");
}

#[test]
fn hunspell_matches_lucene_on_synthetic_dictionaries() {
    replay_all("s");
}
