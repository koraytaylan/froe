use std::fmt::Write as _;

use super::{DC_NS, MAX_META_BYTES, MetaBudget, MetaState, RDF_NS, Target, add_abstract};
use crate::java_charset::JdkCharsets;
use crate::tika::test_fixtures::stored_zip;
use crate::tika::{ExtractionError, Metadata, Options, Undecidable};

#[test]
fn deeply_nested_elements_in_meta_xml_halt_with_heap_undecidable() {
    let mut meta = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-meta xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:meta="urn:oasis:names:tc:opendocument:xmlns:meta:1.0">
<office:meta>"#,
    );
    for i in 0..120 {
        let _ = write!(meta, "<meta:keyword k=\"{i}\">");
    }
    meta.push_str("deep");
    for _ in 0..120 {
        meta.push_str("</meta:keyword>");
    }
    meta.push_str("</office:meta></office:document-meta>");

    let content = stored_zip(&[
        ("mimetype", b"application/vnd.oasis.opendocument.text"),
        ("meta.xml", meta.as_bytes()),
    ]);
    let mut metadata = Metadata::new();
    let options = Options {
        write_limit: None,
        charsets: &JdkCharsets,
    };
    let err = crate::tika::odf::parse_odf(
        &content,
        "application/vnd.oasis.opendocument.text",
        &mut metadata,
        options,
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            ExtractionError::Undecidable {
                cause: Undecidable::Heap,
                ..
            }
        ),
        "unexpected error: {err:?}"
    );
}

#[test]
fn many_keywords_and_user_defined_append_in_linear_time() {
    let mut meta = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-meta xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:meta="urn:oasis:names:tc:opendocument:xmlns:meta:1.0">
<office:meta>"#,
    );
    for i in 0..10_000 {
        let _ = write!(meta, "<meta:keyword>kw{i}</meta:keyword>");
    }
    for i in 0..10_000 {
        let _ = write!(
            meta,
            "<meta:user-defined meta:name=\"tag\">u{i}</meta:user-defined>"
        );
    }
    meta.push_str("</office:meta></office:document-meta>");

    let content = stored_zip(&[
        ("mimetype", b"application/vnd.oasis.opendocument.text"),
        ("meta.xml", meta.as_bytes()),
    ]);
    let mut metadata = Metadata::new();
    let options = Options {
        write_limit: None,
        charsets: &JdkCharsets,
    };
    crate::tika::odf::parse_odf(
        &content,
        "application/vnd.oasis.opendocument.text",
        &mut metadata,
        options,
    )
    .expect("10k keywords and 10k user-defined should succeed in linear time");

    let dc_subject = metadata.get("dc:subject").expect("dc:subject");
    let keywords = metadata.get("Keywords").expect("Keywords");
    assert_eq!(dc_subject, keywords);
    assert!(dc_subject.starts_with("kw0, kw1, "));
    assert!(dc_subject.ends_with(", kw9998, kw9999"));

    let custom = metadata.get("custom:tag").expect("custom:tag");
    assert!(custom.starts_with("u0, u1, "));
    assert!(custom.ends_with(", u9998, u9999"));
}

#[test]
fn metadata_over_max_meta_bytes_halts_with_heap_undecidable() {
    let mut meta = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-meta xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:meta="urn:oasis:names:tc:opendocument:xmlns:meta:1.0">
<office:meta>"#,
    );
    let chunk = "a".repeat(1_024);
    for _ in 0..9_000 {
        let _ = write!(meta, "<meta:keyword>{chunk}</meta:keyword>");
    }
    meta.push_str("</office:meta></office:document-meta>");

    let content = stored_zip(&[
        ("mimetype", b"application/vnd.oasis.opendocument.text"),
        ("meta.xml", meta.as_bytes()),
    ]);
    let mut metadata = Metadata::new();
    let options = Options {
        write_limit: None,
        charsets: &JdkCharsets,
    };
    let err = crate::tika::odf::parse_odf(
        &content,
        "application/vnd.oasis.opendocument.text",
        &mut metadata,
        options,
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            ExtractionError::Undecidable {
                cause: Undecidable::Heap,
                ..
            }
        ),
        "unexpected error: {err:?}"
    );
}

#[test]
fn many_dc_creators_and_abstract_values_deduplicate_in_linear_time() {
    let mut meta = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-meta xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:dc="http://purl.org/dc/elements/1.1/">
<office:meta>"#,
    );
    let count = 50_000_usize;
    for i in 0..count {
        let _ = write!(meta, "<dc:creator>a{i}</dc:creator>");
    }
    for i in 0..count {
        let _ = write!(meta, "<dc:creator>a{i}</dc:creator>");
    }
    meta.push_str("</office:meta></office:document-meta>");

    let content = stored_zip(&[
        ("mimetype", b"application/vnd.oasis.opendocument.text"),
        ("meta.xml", meta.as_bytes()),
    ]);
    let mut metadata = Metadata::new();
    let options = Options {
        write_limit: None,
        charsets: &JdkCharsets,
    };
    crate::tika::odf::parse_odf(
        &content,
        "application/vnd.oasis.opendocument.text",
        &mut metadata,
        options,
    )
    .expect("100k dc:creator values should deduplicate in linear time");

    let primary = metadata.values("dc:creator");
    assert_eq!(primary.len(), count);
    for secondary in ["meta:author", "creator", "Author"] {
        assert_eq!(metadata.values(secondary), primary, "{secondary}");
    }

    let mut abstract_meta = Metadata::new();
    let mut budget = MetaBudget::default();
    for i in 0..count {
        add_abstract(
            &mut abstract_meta,
            Target::Name("nbPage"),
            &format!("p{i}"),
            &mut budget,
        )
        .expect("unique add_abstract");
    }
    for i in 0..count {
        add_abstract(
            &mut abstract_meta,
            Target::Name("nbPage"),
            &format!("p{i}"),
            &mut budget,
        )
        .expect("duplicate add_abstract");
    }
    assert_eq!(abstract_meta.values("nbPage").len(), count);
}

#[test]
fn bag_taint_releases_budget_and_handles_ten_thousand_empty_elements() {
    let mut meta = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-meta xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:dc="http://purl.org/dc/elements/1.1/">
<office:meta><dc:title>Bag"#,
    );
    meta.push_str(&"x".repeat(100_000));
    meta.push_str("</dc:title>");
    for _ in 0..10_000 {
        meta.push_str("<dc:title/>");
    }
    meta.push_str("<dc:title>suppressed</dc:title></office:meta></office:document-meta>");

    let content = stored_zip(&[
        ("mimetype", b"application/vnd.oasis.opendocument.text"),
        ("meta.xml", meta.as_bytes()),
    ]);
    let mut metadata = Metadata::new();
    let options = Options {
        write_limit: None,
        charsets: &JdkCharsets,
    };
    crate::tika::odf::parse_odf(
        &content,
        "application/vnd.oasis.opendocument.text",
        &mut metadata,
        options,
    )
    .expect("Bag title followed by 10k empty dc:title elements should complete in O(M + B)");
    assert_eq!(metadata.get("dc:title"), None);

    // Verify MetaBudget releases buffered bytes and does not charge discarded bagless chars.
    let mut state = MetaState::new();
    let mut direct_meta = Metadata::new();
    let big_bag: Vec<u16> = format!("Bag{}", "y".repeat(3_000_000))
        .encode_utf16()
        .collect();
    state
        .start(&mut direct_meta, DC_NS, "title", &[])
        .expect("start Bag");
    state.characters(&big_bag).expect("chars Bag");
    assert!(state.budget.buffered > 0);
    state
        .end(&mut direct_meta, DC_NS, "title")
        .expect("end Bag");
    assert_eq!(
        state.budget.buffered, 0,
        "MetaBudget::buffered must be released after Bag title"
    );
    assert_eq!(state.budget.written, 0);

    for _ in 0..10_000 {
        state
            .start(&mut direct_meta, DC_NS, "title", &[])
            .expect("start empty");
        state
            .end(&mut direct_meta, DC_NS, "title")
            .expect("end empty");
    }
    // Sending another >3M UTF-16 units (> 6 MiB, which would exceed MAX_META_BYTES if leaked)
    // succeeds with zero buffered bytes and remains suppressed.
    let more_text: Vec<u16> = "z".repeat(3_000_000).encode_utf16().collect();
    assert!(more_text.len() * 4 > MAX_META_BYTES);
    state
        .start(&mut direct_meta, DC_NS, "title", &[])
        .expect("start suppressed");
    state.characters(&more_text).expect("chars suppressed");
    assert_eq!(state.budget.buffered, 0);
    state
        .end(&mut direct_meta, DC_NS, "title")
        .expect("end suppressed");
    assert_eq!(direct_meta.get("dc:title"), None);

    // An actual rdf:Bag/rdf:li inside dc:title still emits metadata.
    let item: Vec<u16> = "kept".encode_utf16().collect();
    state
        .start(&mut direct_meta, DC_NS, "title", &[])
        .expect("start title");
    state
        .start(&mut direct_meta, RDF_NS, "Bag", &[])
        .expect("start Bag");
    state
        .start(&mut direct_meta, RDF_NS, "li", &[])
        .expect("start li");
    state.characters(&item).expect("chars item");
    state.end(&mut direct_meta, RDF_NS, "li").expect("end li");
    state.end(&mut direct_meta, RDF_NS, "Bag").expect("end Bag");
    state
        .end(&mut direct_meta, DC_NS, "title")
        .expect("end title");
    assert_eq!(direct_meta.get("dc:title"), Some("kept"));
}
