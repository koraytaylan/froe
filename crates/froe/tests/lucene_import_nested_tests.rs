//! `froe index import` of a definition nested under a content node.
//!
//! oak-run's `IndexImporter` works on a definition at any index path, and
//! `froe index dump` lists nested Lucene definitions, so a dump and an
//! import of one is a round trip an operator can run. The import must
//! install the index at the definition's own path, and nowhere else: an
//! install under `/oak:index/<name>` would publish an index Oak never
//! asked for, or replace a root definition of the same name, and leave the
//! nested one as it was.

#![allow(
    dead_code,
    reason = "the shared support module is larger than any one test binary uses"
)]

mod support;

use std::path::Path;

use froe::index::lucene::dump::{DumpOptions, dump_lucene_indexes};
use froe::store::Repository;
use froe::writer::index::lucene_import::{LuceneImportOptions, lucene_import};
use support::lucene_import_fixtures::{TestDirectory, data_directory, digest_lines, sample_files};
use support::property_index_layout::{Node, Property};

/// The nested definition's path.
const NESTED: &str = "/content/site/oak:index/lucene";

/// An asynchronous Lucene definition holding the sample index.
fn definition() -> Node {
    Node::new()
        .with(
            "jcr:primaryType",
            Property::Name("oak:QueryIndexDefinition".to_owned()),
        )
        .with("type", Property::Text("lucene".to_owned()))
        .with("async", Property::Text("async".to_owned()))
        .with_child(":data", data_directory(&sample_files()))
}

/// A store whose Lucene definition is nested at [`NESTED`], with
/// `/oak:index` holding `root_definitions`.
fn nested_store(directory: &TestDirectory, root_definitions: Node) -> std::path::PathBuf {
    let store = directory.store();
    let site = Node::new()
        .with_child(
            "page",
            Node::new().with("jcr:title", Property::Text("Alpha".to_owned())),
        )
        .with_child("oak:index", Node::new().with_child("lucene", definition()));
    let root = Node::new()
        .with_child("content", Node::new().with_child("site", site))
        .with_child(
            ":async",
            Node::new().with("async", Property::Text("checkpoint-1".to_owned())),
        )
        .with_child("oak:index", root_definitions);
    support::property_index_layout::write_repository_with_checkpoints(
        &store,
        &root,
        &[("checkpoint-1", root.clone())],
    );
    store
}

/// Dumps the nested definition by name, as `froe index dump --index` does:
/// a store whose `nodetype` index does not declare
/// `oak:QueryIndexDefinition` — Sling's own — enumerates only the root's
/// definitions, exactly as Oak's index path service does.
fn dump(directory: &TestDirectory, store: &Path) -> std::path::PathBuf {
    dump_lucene_indexes(
        &Repository::open(store).expect("open"),
        &DumpOptions::new(vec![NESTED.to_owned()], directory.dump()),
    )
    .expect("dump");
    directory.input()
}

/// The `:data` file bytes at `path`, read back through the reader.
fn stored_files_at(store: &Path, path: &str) -> Vec<(String, Vec<u8>)> {
    use std::io::Read as _;
    let repository = Repository::open(store).expect("open");
    let node = repository
        .node_at_path(path)
        .expect("resolve")
        .unwrap_or_else(|| panic!("{path} exists"));
    let definition = froe::index::IndexDefinition::read(&node, path).expect("model");
    let directory =
        froe::index::lucene::OakDirectory::open(&repository, &node, &definition, ":data")
            .expect("open :data")
            .expect(":data exists");
    let mut files = Vec::new();
    for name in directory.file_names() {
        let file = directory.file(name).expect("open");
        let mut bytes = Vec::new();
        file.reader().read_to_end(&mut bytes).expect("read");
        files.push((name.clone(), bytes));
    }
    files.sort();
    files
}

/// The record a path resolves to, or `None`.
fn record_at(store: &Path, path: &str) -> Option<String> {
    Repository::open(store)
        .expect("open")
        .node_at_path(path)
        .expect("resolve")
        .map(|node| node.record_identifier().to_string())
}

#[test]
fn a_nested_definition_is_imported_at_its_own_path() {
    let directory = TestDirectory::new("nested-round-trip");
    let store = nested_store(&directory, Node::new());
    let before = stored_files_at(&store, NESTED);
    let nested_before = record_at(&store, NESTED);
    let input = dump(&directory, &store);

    let outcome = lucene_import(&store, &LuceneImportOptions::new(input)).expect("import");

    assert_eq!(outcome.indexes.len(), 1);
    assert_eq!(outcome.indexes[0].path, NESTED);
    assert_ne!(
        record_at(&store, NESTED),
        nested_before,
        "the import must rewrite the nested definition itself"
    );
    assert_eq!(stored_files_at(&store, NESTED), before, "byte for byte");
    let repository = Repository::open(&store).expect("open");
    let node = repository
        .node_at_path(NESTED)
        .expect("resolve")
        .expect("exists");
    let model = froe::index::IndexDefinition::read(&node, NESTED).expect("model");
    assert_eq!(model.reindex.count, 1, "the import's own increment");
    let status = digest_lines(&store, &format!("{NESTED}/:status"));
    assert!(
        status
            .first()
            .is_some_and(|line| line.contains("uid=String:")),
        "the nested definition carries the import's :status: {status:?}"
    );
    assert!(
        digest_lines(&store, "/oak:index/lucene").is_empty(),
        "the import must not install anything under /oak:index"
    );
}

#[test]
fn a_nested_import_leaves_a_root_definition_of_the_same_name_alone() {
    // The regression the wrong-path install would produce: the nested
    // definition's index published as `/oak:index/lucene`, replacing a
    // root definition that shares its last name.
    let directory = TestDirectory::new("nested-same-name");
    let store = nested_store(&directory, Node::new().with_child("lucene", definition()));
    let root_before = record_at(&store, "/oak:index/lucene");
    let root_digest = digest_lines(&store, "/oak:index");
    let nested_before = record_at(&store, NESTED);
    let input = dump(&directory, &store);

    lucene_import(
        &store,
        &LuceneImportOptions::new(input).with_indexes([NESTED.to_owned()]),
    )
    .expect("import");

    assert_eq!(
        record_at(&store, "/oak:index/lucene"),
        root_before,
        "the root definition of the same name is the same record"
    );
    assert_eq!(digest_lines(&store, "/oak:index"), root_digest);
    assert_ne!(record_at(&store, NESTED), nested_before);
    let status = digest_lines(&store, &format!("{NESTED}/:status"));
    assert!(
        status
            .first()
            .is_some_and(|line| line.contains("uid=String:")),
        "the nested definition is the one imported: {status:?}"
    );
}
