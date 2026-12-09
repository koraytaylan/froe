//! A binary below a synchronous Lucene definition (`write-index-lifecycle.md`
//! §6.6): the pinned image's Tika answers froe reproduces, and the parses it
//! refuses by name.

use crate::writer::content_edit::fixture::Node;
use crate::writer::content_edit::problem::{EditError, EditProblem};

use super::lifecycle_lucene_tests::synchronous_lucene;
use super::lifecycle_tests::{commit, failure, node, repository};

/// A file node below `/content` with `jcr:mimeType` and a `jcr:data` read
/// from a scratch file holding `content`.
fn add_file(name: &str, mime: &str, content: &[u8]) -> Vec<String> {
    // Unique per call: tests running in parallel reuse node names.
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let file = std::env::temp_dir().join(format!(
        "froe-sync-binary-{}-{}-{name}.bin",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::write(&file, content).unwrap();
    vec![
        format!(
            r#"{{"op":"add-node","path":"/content/{name}","primaryType":"nt:unstructured","properties":{{"jcr:mimeType":{{"type":"String","value":"{mime}"}}}}}}"#
        ),
        format!(
            r#"{{"op":"set","path":"/content/{name}","property":"jcr:data","value":{{"type":"Binary","value":{{"file":"{}"}}}}}}"#,
            file.display()
        ),
    ]
}

fn try_files(files: &[(&str, &str, &[u8])]) -> String {
    let (mut store, head) = repository(
        vec![("lucene", synchronous_lucene())],
        Node::typed("nt:unstructured"),
    );
    let lines: Vec<String> = files
        .iter()
        .flat_map(|(name, mime, content)| add_file(name, mime, content))
        .collect();
    let borrowed: Vec<&str> = lines.iter().map(String::as_str).collect();
    let result = commit(&mut store, head, &borrowed);
    if let Ok((head, _)) = &result {
        assert!(
            node(&store, *head, "/oak:index/lucene")
                .child_node(":data")
                .unwrap()
                .is_some()
        );
    }
    failure(result)
}

#[test]
fn binaries_the_images_tika_answers_without_parsing_are_rebuilt() {
    assert_eq!(
        try_files(&[
            ("plain", "text/plain", b"hello"),
            ("picture", "image/png", b"\x89PNG"),
            ("archive", "application/gzip", b"xyz"),
            ("empty", "application/pdf", b""),
            ("unknown", "application/x-froe-unknown", b"x"),
        ]),
        "accepted"
    );
}

/// A synchronous definition indexing `jcr:data`, analyzed by `analyzer`
/// when one is given.
pub(super) fn binary_lucene(analyzer: Option<Node>) -> Node {
    let definition = Node::typed("oak:QueryIndexDefinition")
        .string("type", "lucene")
        .child(
            "indexRules",
            Node::typed("nt:unstructured").child(
                "nt:unstructured",
                Node::typed("nt:unstructured").child(
                    "properties",
                    Node::typed("nt:unstructured")
                        .child(
                            "data",
                            Node::typed("nt:unstructured").string("name", "jcr:data"),
                        )
                        .child(
                            "title",
                            Node::typed("nt:unstructured")
                                .string("name", "jcr:title")
                                .boolean("analyzed", true),
                        ),
                ),
            ),
        );
    match analyzer {
        Some(default) => definition.child(
            "analyzers",
            Node::typed("nt:unstructured").child("default", default),
        ),
        None => definition,
    }
}

/// The paths whose `:fulltext` holds `term` in the persisted index.
fn fulltext_paths(files: &[(&str, &str, &[u8])], term: &str) -> Vec<String> {
    let (mut store, head) = repository(
        vec![("lucene", binary_lucene(None))],
        Node::typed("nt:unstructured"),
    );
    let lines: Vec<String> = files
        .iter()
        .flat_map(|(name, mime, content)| add_file(name, mime, content))
        .collect();
    let borrowed: Vec<&str> = lines.iter().map(String::as_str).collect();
    let (head, _) = commit(&mut store, head, &borrowed).unwrap();
    let definition = node(&store, head, "/oak:index/lucene");
    let read =
        crate::index::definition::IndexDefinition::read(&definition, "/oak:index/lucene").unwrap();
    let mut paths = crate::index::lucene::term_lookup::stored_paths_for_term(
        &store,
        &definition,
        &read,
        ":fulltext",
        term,
        10,
    )
    .unwrap();
    paths.sort();
    paths
}

#[test]
fn binaries_other_parsers_read_are_extracted_as_the_image_extracts_them() {
    let files: &[(&str, &str, &[u8])] = &[
        ("rich", "application/rtf", br"{\rtf1\ansi hello zebra\par}"),
        ("markup", "application/xml", b"<a>zebra crossing</a>"),
        ("plain", "text/plain", b"<meta charset=\"UTF-8\"> zebra"),
        ("broken", "application/pdf", b"%PDF-1.4"),
    ];
    assert_eq!(
        fulltext_paths(files, "zebra"),
        ["/content/markup", "/content/plain", "/content/rich"]
    );
    assert_eq!(
        fulltext_paths(files, "textextractionerror"),
        ["/content/broken"]
    );
}

/// The paths `field` holds `term` for, after titling `/content/a`.
fn titled_paths(analyzer: Option<Node>, title: &str, field: &str, term: &str) -> Vec<String> {
    let (mut store, head) = repository(
        vec![("lucene", binary_lucene(analyzer))],
        Node::typed("nt:unstructured"),
    );
    let line = format!(
        r#"{{"op":"add-node","path":"/content/a","primaryType":"nt:unstructured","properties":{{"jcr:title":{{"type":"String","value":"{title}"}}}}}}"#
    );
    let (head, _) = commit(&mut store, head, &[&line]).unwrap();
    let definition = node(&store, head, "/oak:index/lucene");
    let read =
        crate::index::definition::IndexDefinition::read(&definition, "/oak:index/lucene").unwrap();
    crate::index::lucene::term_lookup::stored_paths_for_term(
        &store,
        &definition,
        &read,
        field,
        term,
        10,
    )
    .unwrap()
}

#[test]
fn a_custom_default_analyzer_replaces_oaks_own() {
    let whitespace = Node::typed("nt:unstructured")
        .child(
            "tokenizer",
            Node::typed("nt:unstructured").string("name", "Whitespace"),
        )
        .child(
            "filters",
            Node::typed("nt:unstructured").child("LowerCase", Node::typed("nt:unstructured")),
        );
    let field = "full:jcr:title";
    assert_eq!(
        titled_paths(
            Some(whitespace.clone()),
            "Hello-World Foo",
            field,
            "hello-world"
        ),
        ["/content/a"]
    );
    assert!(titled_paths(Some(whitespace), "Hello-World Foo", field, "world").is_empty());
    // Oak's own analyzer splits on the hyphen.
    assert_eq!(
        titled_paths(None, "Hello-World Foo", field, "world"),
        ["/content/a"]
    );
    // A language analyzer by class: English stems.
    let english = Node::typed("nt:unstructured")
        .string("class", "org.apache.lucene.analysis.en.EnglishAnalyzer");
    assert_eq!(
        titled_paths(Some(english), "running zebras", field, "zebra"),
        ["/content/a"]
    );
}

#[test]
fn an_analyzer_oak_cannot_build_fails_the_commit_as_oak_does() {
    let (mut store, head) = repository(
        vec![(
            "lucene",
            binary_lucene(Some(Node::typed("nt:unstructured").child(
                "tokenizer",
                Node::typed("nt:unstructured").string("name", "NoSuchTokenizer"),
            ))),
        )],
        Node::typed("nt:unstructured"),
    );
    let line = r#"{"op":"add-node","path":"/content/a","primaryType":"nt:unstructured"}"#;
    let outcome = failure(commit(&mut store, head, &[line]));
    assert!(outcome.contains("IllegalArgumentException"), "{outcome}");
}

#[test]
fn a_payload_froes_postings_writer_cannot_store_is_refused_by_name() {
    let analyzer = Node::typed("nt:unstructured")
        .child(
            "tokenizer",
            Node::typed("nt:unstructured").string("name", "Whitespace"),
        )
        .child(
            "filters",
            Node::typed("nt:unstructured").child(
                "DelimitedPayload",
                Node::typed("nt:unstructured").string("encoder", "float"),
            ),
        );
    let (mut store, head) = repository(
        vec![("lucene", binary_lucene(Some(analyzer)))],
        Node::typed("nt:unstructured"),
    );
    let line = r#"{"op":"add-node","path":"/content/a","primaryType":"nt:unstructured","properties":{"jcr:title":{"type":"String","value":"zebra|1.5"}}}"#;
    let Err(EditError::Refused {
        problem: EditProblem::Refused { rule, details, .. },
        ..
    }) = commit(&mut store, head, &[line])
    else {
        panic!("a payload is refused");
    };
    assert_eq!(rule, "R-analysis-gap");
    assert!(details.contains("payload"), "{details}");
}

/// Oak's editor opens no writer for a change its path filter only
/// traverses or excludes, so `:data` and `:status` stay as they were.
#[test]
fn a_change_outside_the_included_paths_leaves_the_index_alone() {
    let definition = binary_lucene(None).multiple(
        "includedPaths",
        crate::content::PropertyType::String,
        &["/content/in"],
    );
    let (mut store, head) = repository(
        vec![("lucene", definition)],
        Node::typed("nt:unstructured")
            .child("in", Node::typed("nt:unstructured"))
            .child("out", Node::typed("nt:unstructured")),
    );
    let add = |path: &str| {
        format!(r#"{{"op":"add-node","path":"{path}","primaryType":"nt:unstructured"}}"#)
    };
    let (head, _) = commit(&mut store, head, &[&add("/content/in/a")]).unwrap();
    let records = |store: &_, head| {
        let definition = node(store, head, "/oak:index/lucene");
        [":data", ":status"].map(|name| {
            definition
                .child_node(name)
                .unwrap()
                .expect("written")
                .record_identifier()
        })
    };
    let before = records(&store, head);
    let (head, _) = commit(
        &mut store,
        head,
        &[&add("/content/out/b"), &add("/content/elsewhere")],
    )
    .unwrap();
    assert_eq!(records(&store, head), before);
    let status = |store: &_, head| {
        let status = node(store, head, "/oak:index/lucene")
            .child_node(":status")
            .unwrap()
            .expect("written");
        ["uid", "reindexCompletionTimestamp"].map(|name| {
            format!(
                "{:?}",
                status
                    .property(name)
                    .unwrap()
                    .map(|property| property.values)
            )
        })
    };
    let first = status(&store, head);
    let (head, _) = commit(&mut store, head, &[&add("/content/in/c")]).unwrap();
    assert_ne!(records(&store, head), before);
    // An incremental commit keeps the `uid` and the reindex completion
    // time `configureUniqueId` and the reindex wrote.
    assert_eq!(status(&store, head), first);
}
