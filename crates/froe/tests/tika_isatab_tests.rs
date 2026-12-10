//! froe's ISA-Tab extraction against the image's Tika `ISArchiveParser`.
//!
//! The corpus (`tests/fixtures/tika/isatab.zip`) is `gen_mif_isatab.py`'s
//! output and its `.expected` texts are what Tika 1.28.5 wrote inside the
//! running apache/sling:14 image (`extract.jsp`).

mod tika_leaf;

use froe::tika::{ExtractionError, Metadata, Options};

#[test]
fn isatab_matches_the_images_tika() {
    tika_leaf::check_corpus("isatab", froe::tika::isatab::parse_isatab, 0, true);
}

#[test]
fn the_study_heading_reads_the_callers_metadata() {
    let charsets = froe::java_charset::JdkCharsets;
    let mut metadata = Metadata::new();
    metadata.set_name("Study Identifier", "S1");
    let options = Options {
        write_limit: Some(100),
        charsets: &charsets,
    };
    // 9 head newlines plus one for the extra metadata value.
    let text =
        froe::tika::isatab::parse_isatab(b"x", "application/x-isatab", &mut metadata, options);
    assert!(matches!(text, Err(ExtractionError::Failed { .. })));
    let options = Options {
        write_limit: Some(18),
        charsets: &charsets,
    };
    let mut metadata = Metadata::new();
    metadata.set_name("Study Identifier", "S1");
    let text =
        froe::tika::isatab::parse_isatab(b"x", "application/x-isatab", &mut metadata, options);
    assert_eq!(text, Ok(("\n".repeat(10) + "STUDY S1").into()));
}
