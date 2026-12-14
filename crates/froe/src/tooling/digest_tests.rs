use super::{compare_digests, escape, parse_digest};

#[test]
fn escaping_is_unambiguous_for_every_reserved_byte() {
    // The grammar reserves tab (property separator), \x1F (value
    // separator) and newline (record separator). A name or value
    // containing one must not be able to forge a boundary, and the
    // escape character must itself be escaped or the encoding is
    // ambiguous.
    assert_eq!(escape("plain"), "plain");
    assert_eq!(escape("a\tb"), "a\\tb");
    assert_eq!(escape("a\nb"), "a\\nb");
    assert_eq!(escape("a\rb"), "a\\rb");
    assert_eq!(escape("a\u{1F}b"), "a\\u001fb");
    assert_eq!(escape("a\\b"), "a\\\\b");

    // The forging case: a literal backslash-t must not decode as a tab,
    // which is exactly what escaping the backslash first prevents.
    assert_ne!(escape("a\\tb"), escape("a\tb"));
}

#[test]
fn parsing_keeps_a_node_with_no_properties() {
    // A node whose every property was dropped still has to appear, or
    // the difference would read as "unchanged" rather than "emptied".
    let parsed = parse_digest("/\n/content\tjcr:primaryType=Name:nt:folder\n");
    assert_eq!(parsed.get("/"), Some(&""));
    assert_eq!(
        parsed.get("/content"),
        Some(&"jcr:primaryType=Name:nt:folder")
    );
}

#[test]
fn comparing_reports_the_paths_that_differ_not_merely_that_they_do() {
    let baseline = "/\n/a\tp=String:1\n/b\tp=String:2\n";
    let current = "/\n/a\tp=String:9\n/c\tp=String:3\n";
    let difference = compare_digests(baseline, current);
    assert_eq!(difference.changed, vec!["/a".to_owned()]);
    assert_eq!(difference.removed, vec!["/b".to_owned()]);
    assert_eq!(difference.added, vec!["/c".to_owned()]);
    assert!(!difference.is_empty());

    assert!(compare_digests(baseline, baseline).is_empty());
}

#[test]
fn arity_alone_is_a_difference() {
    // The defect this tool exists to catch: a property that decodes at
    // the wrong arity is otherwise identical, so a digest that omitted
    // arity would call these two stores the same.
    let single = "/a\ttags=String:alpha\n";
    let multiple = "/a\ttags=String[]:alpha\n";
    assert_eq!(compare_digests(single, multiple).changed, vec!["/a"]);
}

#[test]
fn double_nan_lookup_probe_agrees_bitwise() {
    use crate::content::property::PropertyType;
    use crate::store::Repository;
    use crate::writer::record_writer::{ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite};
    use crate::writer::store_writer::WritableRepository;

    let path = std::env::temp_dir().join(format!("froe-digest-nan-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("create test repo");

    {
        let store = WritableRepository::open(&path).expect("open");
        let generation = store.writing_generation().expect("generation");
        let mut writer = store.record_writer(generation);
        let single_nan = writer.write_string("NaN").expect("nan");
        let multi_nan = writer.write_string("NaN").expect("nan multi");
        let multi_one = writer.write_string("1.0").expect("one multi");
        let content = writer
            .write_node(
                Some("nt:unstructured"),
                &[],
                &ChildNodesToWrite::Zero,
                &[
                    PropertyToWrite {
                        name: "single_nan".to_owned(),
                        property_type: PropertyType::Double,
                        values: PropertyValuesToWrite::Single(single_nan),
                    },
                    PropertyToWrite {
                        name: "multi_nan".to_owned(),
                        property_type: PropertyType::Double,
                        values: PropertyValuesToWrite::Multiple(vec![multi_nan, multi_one]),
                    },
                ],
            )
            .expect("content");
        let root = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::One {
                    name: "content".to_owned(),
                    node: content,
                },
                &[],
            )
            .expect("root");
        let head = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::One {
                    name: "root".to_owned(),
                    node: root,
                },
                &[],
            )
            .expect("super root");
        writer.finish().expect("finish");
        let previous = store.head();
        assert!(store.compare_and_set_head(previous, head));
        store.close().expect("close");
    }

    let repository = Repository::open(&path).expect("open repository");
    let mut rendered = Vec::new();
    let summary = super::digest_repository(&repository, &mut rendered).expect("digest");
    let _ = std::fs::remove_dir_all(&path);

    assert!(
        summary.is_clean(),
        "expected clean digest for Double(NaN), got lookup failures: {:?}",
        summary.reported_lookup_failures
    );
}

#[test]
fn exclude_subtree_matches_unescaped_node_names_with_backslashes() {
    use crate::store::Repository;
    use crate::writer::record_writer::ChildNodesToWrite;
    use crate::writer::store_writer::WritableRepository;

    let path = std::env::temp_dir().join(format!(
        "froe-digest-exclude-backslash-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("create test repo");

    {
        let store = WritableRepository::open(&path).expect("open");
        let generation = store.writing_generation().expect("generation");
        let mut writer = store.record_writer(generation);
        let secret = writer
            .write_node(Some("nt:unstructured"), &[], &ChildNodesToWrite::Zero, &[])
            .expect("secret");
        let excluded_node = writer
            .write_node(
                Some("nt:unstructured"),
                &[],
                &ChildNodesToWrite::One {
                    name: "secret".to_owned(),
                    node: secret,
                },
                &[],
            )
            .expect("foo\\bar");
        let kept = writer
            .write_node(Some("nt:unstructured"), &[], &ChildNodesToWrite::Zero, &[])
            .expect("kept");
        let root = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::Many(vec![
                    (r"foo\bar".to_owned(), excluded_node),
                    ("keep".to_owned(), kept),
                ]),
                &[],
            )
            .expect("root");
        let head = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::One {
                    name: "root".to_owned(),
                    node: root,
                },
                &[],
            )
            .expect("super root");
        writer.finish().expect("finish");
        let previous = store.head();
        assert!(store.compare_and_set_head(previous, head));
        store.close().expect("close");
    }

    let repository = Repository::open(&path).expect("open repository");
    let mut rendered = Vec::new();
    let summary = super::digest_repository_excluding(
        &repository,
        &[r"/foo\bar".to_owned()],
        &[],
        &mut rendered,
    )
    .expect("digest");
    let _ = std::fs::remove_dir_all(&path);

    assert!(summary.is_clean());
    let text = String::from_utf8(rendered).expect("utf-8 digest");
    assert!(text.starts_with("#excluded\t/foo\\\\bar\n"), "{text}");
    assert!(text.contains("\n/keep\t"), "{text}");
    assert!(!text.contains("\n/foo\\\\bar\t"), "{text}");
    assert!(!text.contains("secret"), "{text}");
}

#[test]
fn exclude_subtree_normalizes_prefixes_deduplicates_header_and_supports_root_exclusion() {
    use crate::store::Repository;
    use crate::writer::record_writer::ChildNodesToWrite;
    use crate::writer::store_writer::WritableRepository;

    let path = std::env::temp_dir().join(format!(
        "froe-digest-exclude-normalize-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("create test repo");

    {
        let store = WritableRepository::open(&path).expect("open");
        let generation = store.writing_generation().expect("generation");
        let mut writer = store.record_writer(generation);
        let index_child = writer
            .write_node(Some("nt:unstructured"), &[], &ChildNodesToWrite::Zero, &[])
            .expect("index child");
        let oak_index = writer
            .write_node(
                Some("nt:unstructured"),
                &[],
                &ChildNodesToWrite::One {
                    name: "counter".to_owned(),
                    node: index_child,
                },
                &[],
            )
            .expect("oak:index");
        let backslash = writer
            .write_node(Some("nt:unstructured"), &[], &ChildNodesToWrite::Zero, &[])
            .expect("foo\\bar");
        let kept = writer
            .write_node(Some("nt:unstructured"), &[], &ChildNodesToWrite::Zero, &[])
            .expect("keep");
        let root = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::Many(vec![
                    ("oak:index".to_owned(), oak_index),
                    (r"foo\bar".to_owned(), backslash),
                    ("keep".to_owned(), kept),
                ]),
                &[],
            )
            .expect("root");
        let head = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::One {
                    name: "root".to_owned(),
                    node: root,
                },
                &[],
            )
            .expect("super root");
        writer.finish().expect("finish");
        let previous = store.head();
        assert!(store.compare_and_set_head(previous, head));
        store.close().expect("close");
    }

    let repository = Repository::open(&path).expect("open repository");

    // Trailing slash, missing leading slash, and raw backslash name.
    let mut rendered = Vec::new();
    let summary = super::digest_repository_excluding(
        &repository,
        &[
            "/oak:index/".to_owned(),
            "oak:index".to_owned(),
            r"/foo\bar".to_owned(),
        ],
        &[],
        &mut rendered,
    )
    .expect("digest with normalized exclusions");
    assert!(summary.is_clean());
    let text = String::from_utf8(rendered).expect("utf-8 digest");
    assert!(
        text.starts_with("#excluded\t/foo\\\\bar\t/oak:index\n"),
        "normalized, sorted, deduplicated header expected: {text}"
    );
    assert!(text.contains("\n/keep\t"), "{text}");
    assert!(!text.contains("oak:index\t"), "{text}");
    assert!(!text.contains("counter"), "{text}");
    assert!(!text.contains("\n/foo\\\\bar\t"), "{text}");

    // Root exclusion skips the entire head content tree while keeping #super-root.
    let mut root_excluded = Vec::new();
    let root_summary =
        super::digest_repository_excluding(&repository, &["/".to_owned()], &[], &mut root_excluded)
            .expect("digest with root excluded");
    let _ = std::fs::remove_dir_all(&path);
    assert!(root_summary.is_clean());
    let root_text = String::from_utf8(root_excluded).expect("utf-8 digest");
    assert!(root_text.starts_with("#excluded\t/\n"), "{root_text}");
    assert!(root_text.contains("#super-root"), "{root_text}");
    assert!(!root_text.contains("\n/\n"), "{root_text}");
    assert!(!root_text.contains("\n/keep"), "{root_text}");
    assert!(!root_text.contains("oak:index\t"), "{root_text}");
}

fn build_repo_with_oversized_string_property(path: &std::path::Path) {
    use std::io::Read;

    use crate::content::property::PropertyType;
    use crate::content::value::MAX_STRING_MATERIALIZED_BYTES;
    use crate::writer::record_writer::{ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite};
    use crate::writer::store_writer::WritableRepository;

    let store = WritableRepository::open(path).expect("open");
    let generation = store.writing_generation().expect("generation");
    let mut writer = store.record_writer(generation);

    let oversized_len = MAX_STRING_MATERIALIZED_BYTES + 4096;
    let huge_string = writer
        .write_binary_stream(std::io::repeat(b'a').take(oversized_len))
        .expect("write oversized string value");
    let kept_value = writer.write_string("still-here").expect("kept value");
    let skipped_small = writer.write_string("ignored").expect("skipped small");

    let content = writer
        .write_node(
            Some("nt:unstructured"),
            &["mix:referenceable".to_owned()],
            &ChildNodesToWrite::Zero,
            &[
                PropertyToWrite {
                    name: ":huge_excluded".to_owned(),
                    property_type: PropertyType::String,
                    values: PropertyValuesToWrite::Single(huge_string),
                },
                PropertyToWrite {
                    name: ":count_123".to_owned(),
                    property_type: PropertyType::String,
                    values: PropertyValuesToWrite::Single(skipped_small),
                },
                PropertyToWrite {
                    name: "keep".to_owned(),
                    property_type: PropertyType::String,
                    values: PropertyValuesToWrite::Single(kept_value),
                },
            ],
        )
        .expect("content");
    let root = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: "content".to_owned(),
                node: content,
            },
            &[],
        )
        .expect("root");
    let head = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: "root".to_owned(),
                node: root,
            },
            &[],
        )
        .expect("super root");
    writer.finish().expect("finish");
    let previous = store.head();
    assert!(store.compare_and_set_head(previous, head));
    store.close().expect("close");
}

#[test]
fn exclude_property_skips_decoding_oversized_string_and_counts_excluded() {
    use crate::error::Error;
    use crate::store::Repository;

    let path = std::env::temp_dir().join(format!(
        "froe-digest-exclude-oversized-prop-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("create test repo");
    build_repo_with_oversized_string_property(&path);

    let repository = Repository::open(&path).expect("open repository");

    // Without exclusion, digesting fails when decoding the >64 MiB string property.
    let mut unexcluded = Vec::new();
    let err = super::digest_repository(&repository, &mut unexcluded)
        .expect_err("decoding >64 MiB string property must fail without exclusion");
    assert!(
        matches!(
            &err,
            Error::InvalidFormat { details } if details.contains("exceeds maximum materialized size")
        ),
        "unexpected error: {err:?}"
    );

    // Excluding `:huge` and `:count_` skips decoding them while rendering kept properties.
    let mut excluded_out = Vec::new();
    let summary = super::digest_repository_excluding(
        &repository,
        &[],
        &[":huge".to_owned(), ":count_".to_owned()],
        &mut excluded_out,
    )
    .expect("excluding oversized property must avoid decoding it");
    assert!(summary.is_clean(), "{summary:?}");
    assert_eq!(summary.excluded_properties, 2);
    assert_eq!(summary.properties, 3); // jcr:primaryType, jcr:mixinTypes, keep
    let text = String::from_utf8(excluded_out).expect("utf-8 digest");
    assert_eq!(
        text,
        "#excluded-properties\t:count_\t:huge\n\
         /\n\
         /content\tjcr:mixinTypes=Name[]:mix:referenceable\tjcr:primaryType=Name:nt:unstructured\tkeep=String:still-here\n\
         #super-root\n"
    );

    // Also verify excluding synthesized `jcr:` properties counts them accurately.
    let mut jcr_excluded_out = Vec::new();
    let jcr_summary = super::digest_repository_excluding(
        &repository,
        &[],
        &[":".to_owned(), "jcr:".to_owned()],
        &mut jcr_excluded_out,
    )
    .expect("excluding jcr: and : prefixes must succeed");
    let _ = std::fs::remove_dir_all(&path);
    assert!(jcr_summary.is_clean(), "{jcr_summary:?}");
    assert_eq!(jcr_summary.excluded_properties, 4);
    assert_eq!(jcr_summary.properties, 1); // keep
    let jcr_text = String::from_utf8(jcr_excluded_out).expect("utf-8 digest");
    assert_eq!(
        jcr_text,
        "#excluded-properties\t:\tjcr:\n\
         /\n\
         /content\tkeep=String:still-here\n\
         #super-root\n"
    );
}
