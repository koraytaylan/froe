//! The clean-room probe vectors of names, single-byte tables and the
//! Unicode family (`tests/fixtures/clean-room/wp4a-charsets/`,
//! `CharsetTablesProbe.java`).

#[allow(unreachable_pub, clippy::all, clippy::pedantic)]
#[path = "../../../tests/clean_room/mod.rs"]
pub(super) mod clean_room;

use clean_room::escape::escape_utf16;
use clean_room::{Case, Outcome};

use crate::java_charset::{Charset, CoderResult, NameError};

/// `names.tsv` is the data `names.rs` loads; the probe's other rows check
/// lookups.
fn names() -> clean_room::VectorFile {
    let text = include_str!("../data/names.tsv");
    clean_room::VectorFile::parse("names.tsv", text).expect("names.tsv parses")
}

#[test]
fn aliases_match_the_image() {
    names()
        .compare_prefix("charset/", |case| {
            let name = case.input_text().expect("a name");
            let charset = Charset::for_name(&name).expect("every charset resolves");
            assert_eq!(charset.name(), name);
            Outcome::returned(&charset.aliases().join(" "))
        })
        .assert_conforms();
    assert_eq!(Charset::available().len(), 173);
}

#[test]
fn every_replacement_is_u_fffd() {
    names()
        .compare_prefix("replacement/", |_| Outcome::returned("\u{FFFD}"))
        .assert_conforms();
}

#[test]
fn lookups_match_charset_for_name() {
    names()
        .compare_prefix("for-name/", |case| {
            let name = case.input_text().expect("a name");
            match Charset::for_name_or_error(&name) {
                Ok(charset) => Outcome::returned(charset.name()),
                Err(error) => Outcome::threw(error.class(), error.message()),
            }
        })
        .assert_conforms();
}

#[test]
fn reader_lookups_throw_unsupported_encoding() {
    names()
        .compare_prefix("reader-name/", |case| {
            let name = case.input_text().expect("a name");
            match Charset::for_name(&name) {
                Some(_) => Outcome::returned("ok"),
                None => Outcome::threw("java.io.UnsupportedEncodingException", &name),
            }
        })
        .assert_conforms();
    assert_eq!(
        NameError::of("1bad name"),
        NameError::Illegal("1bad name".into())
    );
}

/// The single-byte charsets the probe found are those the spec's
/// Appendix A lists as single-byte (SB, ASCII, LATIN1).
#[test]
fn single_byte_charsets_are_the_specified_ones() {
    let text = include_str!("../data/single-byte.tsv");
    let tables = clean_room::VectorFile::parse("single-byte.tsv", text).expect("parses");
    let mut count = 0;
    tables
        .compare_prefix("table/", |case| {
            count += 1;
            let name = case.input_text().expect("a name");
            assert!(Charset::for_name(&name).is_some(), "{name}");
            case.expected.clone()
        })
        .assert_conforms();
    assert_eq!(count, 104);
    for name in [
        "US-ASCII",
        "ISO-8859-1",
        "windows-1252",
        "IBM037",
        "x-MacRoman",
        "JIS_X0201",
    ] {
        assert!(
            super::super::table::index_of(name).is_some(),
            "{name} is single-byte"
        );
    }
    for name in ["UTF-8", "Shift_JIS", "x-IBM930", "x-ISCII91", "GB18030"] {
        assert!(super::super::table::index_of(name).is_none(), "{name}");
    }
}

/// `R:<new String> P:<newDecoder().decode>` as the probe writes it.
fn outcome(case: &Case, name: &str) -> Outcome {
    let bytes = case.input_bytes().expect("hex input");
    let charset = Charset::fixed(name);
    let replaced = charset.decode_complete(&bytes);
    let reported = match charset.new_reporting_decoder().decode_all(&bytes) {
        Ok(units) => escape_utf16(&units),
        Err(CoderResult::Malformed(length)) => format!("malformed:{length}"),
        Err(CoderResult::Unmappable(length)) => format!("unmappable:{length}"),
        Err(other) => format!("{other:?}"),
    };
    Outcome::returned(&format!("R:{} P:{reported}", escape_utf16(&replaced)))
}

/// The charset a case id names after `prefix`.
fn charset_of<'c>(case: &'c Case, prefix: &str) -> &'c str {
    let rest = &case.identifier[prefix.len()..];
    rest.split('/').next().expect("a charset")
}

#[test]
fn unicode_family_matches_the_image() {
    let vectors = clean_room::load("wp4a-charsets/unicode.tsv.gz");
    vectors
        .compare_prefix("unicode/", |case| {
            outcome(case, charset_of(case, "unicode/"))
        })
        .assert_conforms();
    vectors
        .compare_prefix("sweep/", |case| outcome(case, charset_of(case, "sweep/")))
        .assert_conforms();
}

#[test]
fn unicode_fuzz_matches_the_image() {
    let path = std::env::var("FROE_WP4A_FUZZ")
        .unwrap_or_else(|_| "wp4a-charsets/unicode-fuzz-seed-20261211.tsv.gz".into());
    clean_room::load(&path)
        .compare_prefix("fuzz/", |case| {
            let name = case.identifier.rsplit('/').next().expect("a charset");
            outcome(case, name)
        })
        .assert_conforms();
}
