//! `writer::commit::rewrite_descendants`: replaced nodes land at their own
//! paths, and only there.
//!
//! The import and the reindex both publish through it, so the property
//! that keeps a nested definition from being installed as
//! `/oak:index/<name>` is pinned here once, below both.

#![allow(
    dead_code,
    reason = "the shared support module is larger than any one test binary uses"
)]

mod support;

use std::collections::BTreeMap;

use froe::segment::record::RecordIdentifier;
use froe::store::Repository;
use froe::writer::commit::rewrite_descendants;
use froe::writer::store_writer::WritableRepository;
use support::property_index_layout::{Node, Property, write_repository_with_tree};

struct Directory(std::path::PathBuf);

impl Directory {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "froe-rewrite-descendants-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create the store directory");
        Self(path)
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn titled(title: &str) -> Node {
    Node::new().with("jcr:title", Property::Text(title.to_owned()))
}

/// `/oak:index/lucene` and `/content/oak:index/lucene`, distinct nodes of
/// one name.
fn store(directory: &Directory) {
    write_repository_with_tree(
        &directory.0,
        &Node::new()
            .with_child(
                "oak:index",
                Node::new().with_child("lucene", titled("root")),
            )
            .with_child(
                "content",
                Node::new().with_child(
                    "oak:index",
                    Node::new().with_child("lucene", titled("nested")),
                ),
            ),
    );
}

fn record(repository: &Repository, path: &str) -> RecordIdentifier {
    repository
        .node_at_path(path)
        .expect("resolve")
        .unwrap_or_else(|| panic!("{path} exists"))
        .record_identifier()
}

/// Runs the rewrite over the content root with `replacements`, returning
/// the new content root's record without publishing it.
fn rewrite(
    directory: &Directory,
    replacements: &[(&str, &str)],
) -> froe::Result<(RecordIdentifier, Repository)> {
    let replacements_by_path = {
        let repository = Repository::open(&directory.0).expect("open");
        replacements
            .iter()
            .map(|(path, source)| ((*path).to_owned(), record(&repository, source)))
            .collect::<BTreeMap<_, _>>()
    };
    let store = WritableRepository::open(&directory.0).expect("open for writing");
    let content_root = store
        .head_node()
        .child_node("root")
        .expect("read")
        .expect("a content root")
        .record_identifier();
    let mut writer = store.record_writer(store.writing_generation().expect("generation"));
    let result = rewrite_descendants(&store, &mut writer, content_root, &replacements_by_path);
    writer.finish().expect("finish");
    let result = result?;
    let mut edits = froe::writer::commit::ChildEdits::new();
    edits.insert("root".to_owned(), Some(result));
    let mut writer = store.record_writer(store.writing_generation().expect("generation"));
    let head = store.head();
    let new_head = froe::writer::commit::rewrite_node_with_child_edits(
        &store,
        &mut writer,
        Some(head),
        &edits,
    )
    .expect("rewrite the super-root");
    writer.finish().expect("finish");
    assert!(store.compare_and_set_head(head, new_head));
    store.close().expect("close");
    Ok((result, Repository::open(&directory.0).expect("reopen")))
}

#[test]
fn a_nested_replacement_lands_at_its_own_path_and_nowhere_else() {
    let directory = Directory::new("own-path");
    store(&directory);
    let before = Repository::open(&directory.0).expect("open");
    let root_lucene = record(&before, "/oak:index/lucene");
    // Any record will do as the replacement; `/content` is one the store
    // already holds and is unmistakably not either `lucene`.
    let replacement = record(&before, "/content/oak:index");
    drop(before);

    let (_, after) = rewrite(
        &directory,
        &[("/content/oak:index/lucene", "/content/oak:index")],
    )
    .expect("rewrite");

    assert_eq!(record(&after, "/content/oak:index/lucene"), replacement);
    assert_eq!(
        record(&after, "/oak:index/lucene"),
        root_lucene,
        "the node sharing the replaced one's last name is the same record"
    );
}

#[test]
fn a_missing_ancestor_an_overlap_and_the_base_itself_are_refused() {
    let directory = Directory::new("refusals");
    store(&directory);

    let missing = rewrite(&directory, &[("/absent/oak:index/lucene", "/content")])
        .expect_err("a missing ancestor is refused");
    assert!(
        missing.to_string().contains("/absent does not exist"),
        "{missing}"
    );

    let overlap = rewrite(
        &directory,
        &[
            ("/content", "/oak:index"),
            ("/content/oak:index", "/oak:index"),
        ],
    )
    .expect_err("an overlap is refused");
    assert!(
        overlap.to_string().contains("/content is replaced"),
        "{overlap}"
    );

    let base = rewrite(&directory, &[("/", "/content")]).expect_err("the base is refused");
    assert!(base.to_string().contains("not a descendant"), "{base}");
}
