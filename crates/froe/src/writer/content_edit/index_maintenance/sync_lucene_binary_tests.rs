//! A binary below a synchronous Lucene definition (`write-index-lifecycle.md`
//! §6.6): the pinned image's Tika answers froe reproduces, and the parses it
//! refuses by name.

use crate::writer::content_edit::fixture::Node;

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
        vec![("lucene", binary_lucene(None))],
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
    assert_eq!(
        titled_paths(Some(whitespace), "Hello-World Foo", field, "world"),
        Vec::<String>::new()
    );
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

/// **R-tika-undecidable**: an AFM file whose `StartCharMetrics` count
/// sizes an array the image's JVM allocates or not by its heap.
#[test]
fn a_parse_the_consumer_heap_decides_is_refused() {
    let metrics = b"StartFontMetrics 4.1\nStartCharMetrics 16777213\nEndFontMetrics\n";
    let outcome = try_files(&[("metrics", "application/x-font-adobe-metric", metrics)]);
    assert!(outcome.starts_with("R-tika-undecidable"), "{outcome}");
}

/// **R-tika-config**: a definition with its own `tika/config.xml`, whose
/// parser classes resolve against the deployment's bundle wiring.
#[test]
fn a_definition_with_its_own_tika_configuration_is_refused() {
    let definition = binary_lucene(None).child(
        "tika",
        Node::typed("nt:unstructured").child("config.xml", Node::typed("nt:unstructured")),
    );
    let (mut store, head) =
        repository(vec![("lucene", definition)], Node::typed("nt:unstructured"));
    let lines = add_file("plain", "text/plain", b"hello");
    let borrowed: Vec<&str> = lines.iter().map(String::as_str).collect();
    let outcome = failure(commit(&mut store, head, &borrowed));
    assert!(outcome.starts_with("R-tika-config"), "{outcome}");
}

/// **R-analysis-undecidable**: an n-gram tokenizer whose buffer is past
/// what froe vouches the consumer JVM's heap allocates.
#[test]
fn an_analyzer_the_consumer_heap_decides_is_refused() {
    let (mut store, head) = repository(
        vec![(
            "lucene",
            binary_lucene(Some(
                Node::typed("nt:unstructured").child(
                    "tokenizer",
                    Node::typed("nt:unstructured")
                        .string("name", "NGram")
                        .string("minGramSize", "1")
                        .string("maxGramSize", "16777216"),
                ),
            )),
        )],
        Node::typed("nt:unstructured"),
    );
    let line = r#"{"op":"add-node","path":"/content/a","primaryType":"nt:unstructured","properties":{"jcr:title":{"type":"String","value":"grams"}}}"#;
    let outcome = failure(commit(&mut store, head, &[line]));
    assert!(outcome.starts_with("R-analysis-undecidable"), "{outcome}");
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

/// A token payload is written to the postings as Lucene writes it
/// (`lucene_writer_gap_tests.rs` compares the bytes), and a value the
/// float encoder cannot parse throws `NumberFormatException` — an
/// `IllegalArgumentException`, which Oak's editor logs, leaving the
/// document deleted in the segment and the commit standing.
#[test]
fn a_payload_is_indexed_and_an_unparsable_one_leaves_the_node_unindexed() {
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
    let field = "full:jcr:title";
    assert_eq!(
        titled_paths(Some(analyzer.clone()), "zebra|1.5", field, "zebra"),
        ["/content/a"]
    );
    assert_eq!(
        titled_paths(Some(analyzer), "zebra|x", field, "zebra"),
        Vec::<String>::new()
    );
}

/// An update whose document throws leaves the node's earlier document live
/// in Oak's index — `updateDocument` numbers the failing document, keeps it
/// deleted and never applies its delete term — and the commit stands with
/// nothing counted (checked in the image: the earlier document's term still
/// has one hit, `numDocs` 1).
#[test]
fn an_update_whose_document_throws_leaves_the_earlier_document_live() {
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
    let added = r#"{"op":"add-node","path":"/content/a","primaryType":"nt:unstructured","properties":{"jcr:title":{"type":"String","value":"zebra|1.5"}}}"#;
    let (head, _) = commit(&mut store, head, &[added]).unwrap();
    let changed = r#"{"op":"set","path":"/content/a","property":"jcr:title","value":{"type":"String","value":"okapi|x"}}"#;
    let (head, _) = commit(&mut store, head, &[changed]).unwrap();
    let definition = node(&store, head, "/oak:index/lucene");
    let read =
        crate::index::definition::IndexDefinition::read(&definition, "/oak:index/lucene").unwrap();
    let paths = |term: &str| {
        crate::index::lucene::term_lookup::stored_paths_for_term(
            &store,
            &definition,
            &read,
            "full:jcr:title",
            term,
            10,
        )
        .unwrap()
    };
    assert_eq!(paths("zebra"), ["/content/a"]);
    assert_eq!(paths("okapi"), Vec::<String>::new());
    let data = definition.child_node(":data").unwrap().expect("written");
    let files: Vec<String> = data
        .child_node_entries()
        .unwrap()
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    // The failing document's segment, with its deletion, beside the first.
    assert!(files.iter().any(|name| name == "_1_1.del"), "{files:?}");
    assert!(files.iter().any(|name| name == "segments_2"), "{files:?}");
    let indexed = definition
        .child_node(":status")
        .unwrap()
        .expect("written")
        .property("indexedNodes")
        .unwrap()
        .map(|property| property.values);
    assert_eq!(
        indexed,
        Some(crate::content::node::PropertyValues::Single(
            crate::content::PropertyValue::Long(0)
        ))
    );
}

/// Oak's editor opens no writer for a change its path filter only
/// traverses or excludes, nor for an included node no rule makes a document
/// of, so `:data` and `:status` stay as they were.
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
    let titled = |path: &str| {
        format!(
            r#"{{"op":"add-node","path":"{path}","primaryType":"nt:unstructured","properties":{{"jcr:title":{{"type":"String","value":"t"}}}}}}"#
        )
    };
    let (head, _) = commit(&mut store, head, &[&titled("/content/in/a")]).unwrap();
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
        &[
            &add("/content/out/b"),
            &add("/content/elsewhere"),
            &add("/content/in/untitled"),
        ],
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
    let (head, _) = commit(&mut store, head, &[&titled("/content/in/c")]).unwrap();
    assert_ne!(records(&store, head), before);
    // An incremental commit keeps the `uid` and the reindex completion
    // time `configureUniqueId` and the reindex wrote.
    assert_eq!(status(&store, head), first);
}

/// `indexedNodes` counts the documents one commit gave Oak's writer — the
/// editor context starts it at zero — not the documents the index holds.
#[test]
fn an_incremental_commit_records_the_nodes_it_indexed_not_the_index_size() {
    let titled = |path: &str, title: &str| {
        format!(
            r#"{{"op":"add-node","path":"{path}","primaryType":"nt:unstructured","properties":{{"jcr:title":{{"type":"String","value":"{title}"}}}}}}"#
        )
    };
    let (mut store, head) = repository(
        vec![("lucene", binary_lucene(None))],
        Node::typed("nt:unstructured"),
    );
    let indexed_nodes = |store: &_, head| {
        node(store, head, "/oak:index/lucene")
            .child_node(":status")
            .unwrap()
            .expect("written")
            .property("indexedNodes")
            .unwrap()
            .map(|property| property.values)
    };
    let long = |value: i64| {
        Some(crate::content::node::PropertyValues::Single(
            crate::content::PropertyValue::Long(value),
        ))
    };
    let (head, _) = commit(
        &mut store,
        head,
        &[
            &titled("/content/a", "alpha"),
            &titled("/content/b", "beta"),
            &titled("/content/c", "gamma"),
        ],
    )
    .unwrap();
    assert_eq!(indexed_nodes(&store, head), long(3));
    // One title changed: one document, though the index holds three.
    let (head, _) = commit(
        &mut store,
        head,
        &[&super::lifecycle_tests::set_line(
            "/content/b",
            "jcr:title",
            "String",
            r#""delta""#,
        )],
    )
    .unwrap();
    assert_eq!(indexed_nodes(&store, head), long(1));
    // A removal opens the writer and indexes nothing.
    let (head, _) = commit(
        &mut store,
        head,
        &[r#"{"op":"remove-node","path":"/content/c"}"#],
    )
    .unwrap();
    assert_eq!(indexed_nodes(&store, head), long(0));
    // The only indexed property removed: `indexIfSinglePropertyRemoved`
    // makes the update a document.
    let (head, _) = commit(
        &mut store,
        head,
        &[r#"{"op":"remove-property","path":"/content/a","property":"jcr:title"}"#],
    )
    .unwrap();
    assert_eq!(indexed_nodes(&store, head), long(1));
}

/// A writing data store keeping records past 1 KiB, a stop word list past
/// the segment store's inline limit (the stop word, then filler words),
/// and a text binary within 1 KiB, which the data store keeps in its id.
/// Every file the index's writer deletes stays within the minimum record
/// length, so no schedule of Oak's copy-on-write copier leaves a record
/// of one: the text's stored copy would not.
fn data_store_and_files() -> (
    crate::writer::content_edit::tree::DataStore,
    std::path::PathBuf,
    std::path::PathBuf,
) {
    use std::fmt::Write as _;

    use crate::writer::content_edit::tree::{DataStore, DataStoreOptions};

    let scratch =
        std::env::temp_dir().join(format!("froe-analyzer-data-store-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(scratch.join("datastore")).unwrap();
    let data_store = DataStore::open(
        &DataStoreOptions {
            directory: scratch.join("datastore"),
            min_record_length: 1024,
            length_in_id: false,
        },
        &[],
    )
    .unwrap()
    .writing();
    let words = scratch.join("stop.txt");
    let mut content = String::from("zebra\n");
    for filler in 0..3000 {
        writeln!(content, "filler{filler}").unwrap();
    }
    std::fs::write(&words, &content).unwrap();
    let text = scratch.join("text.txt");
    // A charset the image's detection finds, as in the vectors above.
    std::fs::write(&text, "<meta charset=\"UTF-8\"> okapi filler").unwrap();
    (data_store, words, text)
}

/// An analyzer resource and a binary the batch wrote to its data store are
/// read from it by the index pass — in automatic versioning's trial too,
/// whose store only hashes.
#[test]
fn analyzer_resources_and_binaries_in_the_data_store_are_read_from_it() {
    use crate::writer::content_edit::pipeline::{NewBinaries, StagedSegments, stage};
    use crate::writer::content_edit::session::values::SessionValues;
    use crate::writer::record_writer::RecordWriter;

    let (data_store, words, text) = data_store_and_files();
    let analyzer = Node::typed("nt:unstructured")
        .child(
            "tokenizer",
            Node::typed("nt:unstructured").string("name", "Whitespace"),
        )
        .child(
            "filters",
            Node::typed("nt:unstructured").child(
                "Stop",
                Node::typed("nt:unstructured")
                    .string("words", "stop.txt")
                    .child(
                        "stop.txt",
                        Node::typed("nt:unstructured")
                            .child("jcr:content", Node::typed("nt:unstructured")),
                    ),
            ),
        );
    let (mut store, head) = repository(
        vec![
            ("lucene", binary_lucene(Some(analyzer))),
            super::data_store_lucene_tests::nodetype(),
        ],
        Node::typed("nt:unstructured"),
    );
    let resource = "/oak:index/lucene/analyzers/default/filters/Stop/stop.txt/jcr:content";
    let lines = [
        format!(
            r#"{{"op":"set","path":"{resource}","property":"jcr:data","value":{{"type":"Binary","value":{{"file":"{}"}}}}}}"#,
            words.display()
        ),
        r#"{"op":"set","path":"/oak:index/lucene","property":"reindex","value":{"type":"Boolean","value":true}}"#.to_owned(),
        r#"{"op":"add-node","path":"/content/a","primaryType":"nt:unstructured","properties":{"jcr:title":{"type":"String","value":"zebra crossing"}}}"#.to_owned(),
        r#"{"op":"add-node","path":"/content/text","primaryType":"nt:unstructured","properties":{"jcr:mimeType":{"type":"String","value":"text/plain"}}}"#.to_owned(),
        format!(
            r#"{{"op":"set","path":"/content/text","property":"jcr:data","value":{{"type":"Binary","value":{{"file":"{}"}}}}}}"#,
            text.display()
        ),
    ];
    let borrowed: Vec<&str> = lines.iter().map(String::as_str).collect();
    let operations = crate::writer::content_edit::fixture::operations(&borrowed);
    let session = SessionValues::new("admin", super::lifecycle_tests::NOW.to_owned());
    let (staged, written) = {
        let segments = StagedSegments::new(&store);
        let staged = stage(
            &segments,
            head,
            &operations,
            NewBinaries::DataStore(&data_store),
            &session,
            true,
            &mut || {
                Ok(RecordWriter::new(
                    segments.sink(),
                    crate::writer::content_edit::fixture::GENERATION,
                ))
            },
        );
        (staged, segments.into_written())
    };
    super::tests::absorb(&mut store, written);
    let staged = staged.expect("the resource is read from the data store");
    let head = staged.head_after.unwrap();
    let data = node(&store, head, resource)
        .property("jcr:data")
        .unwrap()
        .unwrap();
    assert!(
        format!("{:?}", data.values).contains("External"),
        "the resource went to the data store: {:?}",
        data.values
    );
    let definition = node(&store, head, "/oak:index/lucene");
    let read =
        crate::index::definition::IndexDefinition::read(&definition, "/oak:index/lucene").unwrap();
    let paths = |field: &str, term: &str| {
        crate::index::lucene::term_lookup::stored_paths_for_term(
            &store,
            &definition,
            &read,
            field,
            term,
            10,
        )
        .unwrap()
    };
    assert_eq!(paths("full:jcr:title", "crossing"), ["/content/a"]);
    assert!(
        paths("full:jcr:title", "zebra").is_empty(),
        "the stop word was read and applied"
    );
    // A binary the batch wrote to the data store is extracted from it.
    assert_eq!(paths(":fulltext", "okapi"), ["/content/text"]);
    if let Some(scratch) = words.parent() {
        let _ = std::fs::remove_dir_all(scratch);
    }
}

/// A binary of 300 KB fills a bulk segment the batch writes; the index
/// pass extracts its text from it, as Oak's commit does.
#[test]
fn a_binary_past_one_bulk_segment_is_read_back_and_extracted() {
    // A charset the image's detection finds, as in the vectors above.
    let mut content = b"<meta charset=\"UTF-8\"> okapi ".to_vec();
    while content.len() < 300 * 1024 {
        content.extend_from_slice(b"lorem ipsum ");
    }
    assert_eq!(
        fulltext_paths(&[("large", "text/plain", &content)], "okapi"),
        ["/content/large"]
    );
}

/// A Lucene `:data` file the batch's first commit writes past one bulk
/// segment is read back by the incremental session of the commit after the
/// save boundary.
#[test]
fn an_index_file_past_one_bulk_segment_is_read_by_the_next_commit() {
    use crate::writer::content_edit::pipeline::{NewBinaries, StagedSegments, stage};
    use crate::writer::content_edit::session::values::SessionValues;
    use crate::writer::record_writer::RecordWriter;

    let (mut store, head) = repository(
        vec![("lucene", binary_lucene(None).boolean("reindex", true))],
        Node::typed("nt:unstructured"),
    );
    // The definition built, so the batch's commits update it incrementally.
    let built =
        r#"{"op":"set","path":"/content","property":"x","value":{"type":"String","value":"y"}}"#;
    let (head, _) = commit(&mut store, head, &[built]).unwrap();
    // Distinct terms over several nodes, each title well under a bulk
    // segment, so only the index file the commit writes outgrows one.
    let mut lines = Vec::new();
    let mut first = String::new();
    for node in 0..4_u32 {
        let mut title = String::new();
        for word in node * 25_000..(node + 1) * 25_000 {
            let mut value = word.wrapping_mul(2_654_435_761);
            for _ in 0..7 {
                title.push(char::from(b'a' + u8::try_from(value % 26).unwrap()));
                value /= 26;
            }
            title.push(' ');
        }
        if node == 0 {
            first = title.split(' ').next().unwrap().to_owned();
        }
        lines.push(format!(
            r#"{{"op":"add-node","path":"/content/large{node}","primaryType":"nt:unstructured","properties":{{"jcr:title":{{"type":"String","value":"{title}"}}}}}}"#
        ));
    }
    lines.extend([
        r#"{"op":"copy","from":"/content/large0","to":"/content/copy"}"#.to_owned(),
        r#"{"op":"add-node","path":"/content/later","primaryType":"nt:unstructured","properties":{"jcr:title":{"type":"String","value":"okapi"}}}"#.to_owned(),
    ]);
    let borrowed: Vec<&str> = lines.iter().map(String::as_str).collect();
    let operations = crate::writer::content_edit::fixture::operations(&borrowed);
    let session = SessionValues::new("admin", super::lifecycle_tests::NOW.to_owned());
    let (staged, spilled, written) = {
        let segments = StagedSegments::new(&store);
        let staged = stage(
            &segments,
            head,
            &operations,
            NewBinaries::Segments,
            &session,
            true,
            &mut || {
                Ok(RecordWriter::new(
                    segments.sink(),
                    crate::writer::content_edit::fixture::GENERATION,
                ))
            },
        );
        let (_, spilled) = segments.counts();
        (staged, spilled, segments.into_written())
    };
    super::tests::absorb(&mut store, written);
    let staged = staged.expect("the batch commits");
    let head = staged.head_after.unwrap();
    let definition = node(&store, head, "/oak:index/lucene");
    let read =
        crate::index::definition::IndexDefinition::read(&definition, "/oak:index/lucene").unwrap();
    let paths = |term: &str| {
        let mut paths = crate::index::lucene::term_lookup::stored_paths_for_term(
            &store,
            &definition,
            &read,
            "full:jcr:title",
            term,
            10,
        )
        .unwrap();
        paths.sort();
        paths
    };
    assert!(spilled > 0, "an index file filled a bulk segment");
    assert_eq!(paths("okapi"), ["/content/later"]);
    assert_eq!(paths(&first), ["/content/copy", "/content/large0"]);
}
