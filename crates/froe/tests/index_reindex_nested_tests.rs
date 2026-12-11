//! `froe index reindex` of definitions nested under a content node.
//!
//! Oak creates a nested definition's editors at its **owner** — the node
//! holding the `oak:index` — and every editor's root path is `/`, so the
//! rebuild covers the owner's subtree alone and every path it filters and
//! writes is relative to the owner (`write-index-lifecycle.md` §4.1). The
//! node types still come from the whole state. The rebuilt definition is
//! installed at its own path; nothing is written under `/oak:index`.

#![allow(
    dead_code,
    reason = "the shared support module is larger than any one test binary uses"
)]

mod support;

use std::path::{Path, PathBuf};

use froe::store::Repository;
use froe::writer::index::{DefinitionReport, ReindexWarning, plan_reindex, reindex};
use support::property_index_layout::{Node, Property};
use support::reindex_fixtures::{
    TestDirectory, definition, digest_lines, lucene_definition, lucene_options, options,
};

/// The owner of the nested definitions.
const OWNER: &str = "/content/site";

/// The nested property definition.
const NESTED_PROPERTY: &str = "/content/site/oak:index/title";

/// The nested Lucene definition.
const NESTED_LUCENE: &str = "/content/site/oak:index/lucene";

fn typed() -> Node {
    Node::new().with(
        "jcr:primaryType",
        Property::Name("nt:unstructured".to_owned()),
    )
}

fn titled(title: &str) -> Node {
    typed().with("jcr:title", Property::Text(title.to_owned()))
}

/// The `nodetype` definition the path service reads.
fn nodetype_definition() -> Node {
    Node::new()
        .with(
            "jcr:primaryType",
            Property::Name("oak:QueryIndexDefinition".to_owned()),
        )
        .with("type", Property::Text("property".to_owned()))
        .with(
            "propertyNames",
            Property::Names(vec!["jcr:primaryType".to_owned()]),
        )
}

/// The flagged `jcr:title` property definition.
fn title_definition() -> Node {
    definition(
        "property",
        vec![(
            "propertyNames",
            Property::Names(vec!["jcr:title".to_owned()]),
        )],
    )
}

/// The node types the Lucene rules resolve through.
fn node_types() -> Node {
    Node::new().with_child(
        "jcr:nodeTypes",
        Node::new().with_child(
            "nt:base",
            Node::new().with(
                "rep:primarySubtypes",
                Property::Names(vec!["nt:unstructured".to_owned()]),
            ),
        ),
    )
}

/// What the store holds: the owner's own definitions, and what
/// `/oak:index` holds beside `nodetype`.
struct Layout {
    nested: Node,
    root_definitions: Vec<(&'static str, Node)>,
    /// Whether the lane checkpoint's state holds the owner.
    owner_at_checkpoint: bool,
}

/// A repository with the owner `/content/site` (two titled children and
/// the nested `oak:index`), a titled sibling outside it, and a lane whose
/// checkpoint pins the same tree.
fn nested_store(directory: &TestDirectory, layout: Layout) -> PathBuf {
    let store = directory.store();
    let site = typed()
        .with_child("a", titled("Alpha Nested"))
        .with_child("b", titled("Beta Nested"))
        .with_child("oak:index", layout.nested);
    let content = |with_owner: bool| {
        let mut content = typed().with_child("other", titled("Alpha Outside"));
        if with_owner {
            content = content.with_child("site", site.clone());
        }
        content
    };
    let mut definitions = Node::new().with_child("nodetype", nodetype_definition());
    for (name, node) in layout.root_definitions {
        definitions = definitions.with_child(name, node);
    }
    let root = Node::new()
        .with_child("content", content(true))
        .with_child("jcr:system", node_types())
        .with_child(
            ":async",
            Node::new().with("async", Property::Text("lane-checkpoint".to_owned())),
        )
        .with_child("oak:index", definitions);
    let pinned = Node::new()
        .with_child("content", content(layout.owner_at_checkpoint))
        .with_child("jcr:system", node_types());
    support::property_index_layout::write_repository_with_checkpoints(
        &store,
        &root,
        &[("lane-checkpoint", pinned)],
    );
    store
}

/// The record a path resolves to.
fn record_at(store: &Path, path: &str) -> Option<String> {
    Repository::open(store)
        .expect("open")
        .node_at_path(path)
        .expect("resolve")
        .map(|node| node.record_identifier().to_string())
}

/// The digest's node paths below `path`, relative to it.
fn node_paths_below(store: &Path, path: &str) -> Vec<String> {
    digest_lines(store, path)
        .iter()
        .filter_map(|line| line.split('\t').next())
        .map(str::to_owned)
        .collect()
}

/// The skip reasons a plan carries.
fn refusals(store: &Path, directory: &TestDirectory, path: &str) -> Vec<String> {
    let plan = plan_reindex(
        store,
        &lucene_options(directory).with_indexes([path.to_owned()]),
    )
    .expect("planning answers a named definition");
    assert!(plan.is_empty(), "{:?}", plan.actions);
    plan.warnings
        .iter()
        .filter_map(|warning| match warning {
            ReindexWarning::Skipped { refusal } => Some(refusal.to_string()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_nested_property_definition_is_rebuilt_over_its_owner_with_owner_relative_paths() {
    let directory = TestDirectory::new("nested-property");
    let store = nested_store(
        &directory,
        Layout {
            nested: Node::new().with_child("title", title_definition()),
            root_definitions: Vec::new(),
            owner_at_checkpoint: true,
        },
    );
    let oak_index_before = digest_lines(&store, "/oak:index");

    let outcome = reindex(
        &store,
        options(&directory).with_indexes([NESTED_PROPERTY.to_owned()]),
    )
    .expect("reindex");

    assert_eq!(outcome.definitions.len(), 1);
    assert_eq!(outcome.definitions[0].0, NESTED_PROPERTY);
    let DefinitionReport::Rebuilt { entries, .. } = &outcome.definitions[0].1 else {
        panic!("{:?}", outcome.definitions[0].1);
    };
    assert_eq!(
        *entries, 2,
        "the two titled children of the owner, and no more"
    );
    let mut entries = node_paths_below(&store, &format!("{NESTED_PROPERTY}/:index"));
    entries.sort();
    assert_eq!(
        entries,
        vec![
            String::new(),
            "/Alpha+Nested".to_owned(),
            "/Alpha+Nested/a".to_owned(),
            "/Beta+Nested".to_owned(),
            "/Beta+Nested/b".to_owned(),
        ],
        "owner-relative paths, and nothing outside the owner"
    );
    let definition = digest_lines(&store, NESTED_PROPERTY).join(" ");
    assert!(definition.contains("reindex=Boolean:false"), "{definition}");
    assert!(definition.contains("reindexCount=Long:1"), "{definition}");
    assert_eq!(
        digest_lines(&store, "/oak:index"),
        oak_index_before,
        "nothing is installed under /oak:index"
    );
}

#[test]
fn a_nested_rebuild_leaves_a_root_definition_of_the_same_name_alone() {
    let directory = TestDirectory::new("nested-same-name");
    let mut unflagged = title_definition();
    unflagged = unflagged.with("reindex", Property::Boolean(false));
    let store = nested_store(
        &directory,
        Layout {
            nested: Node::new().with_child("title", title_definition()),
            root_definitions: vec![("title", unflagged)],
            owner_at_checkpoint: true,
        },
    );
    let root_before = record_at(&store, "/oak:index/title");
    let nested_before = record_at(&store, NESTED_PROPERTY);

    reindex(
        &store,
        options(&directory).with_indexes([NESTED_PROPERTY.to_owned()]),
    )
    .expect("reindex");

    assert_eq!(
        record_at(&store, "/oak:index/title"),
        root_before,
        "the root definition sharing the nested one's name is the same record"
    );
    assert_ne!(record_at(&store, NESTED_PROPERTY), nested_before);
    assert!(
        !node_paths_below(&store, &format!("{NESTED_PROPERTY}/:index")).is_empty(),
        "the nested definition is the one rebuilt"
    );
}

#[test]
fn a_nested_lucene_definition_indexes_its_owners_subtree_with_owner_relative_paths() {
    let directory = TestDirectory::new("nested-lucene");
    let store = nested_store(
        &directory,
        Layout {
            nested: Node::new().with_child("lucene", lucene_definition(Vec::new(), Vec::new())),
            root_definitions: Vec::new(),
            owner_at_checkpoint: true,
        },
    );
    let oak_index_before = digest_lines(&store, "/oak:index");

    let outcome = reindex(
        &store,
        lucene_options(&directory).with_indexes([NESTED_LUCENE.to_owned()]),
    )
    .expect("reindex");

    assert_eq!(outcome.definitions.len(), 1);
    assert_eq!(outcome.definitions[0].0, NESTED_LUCENE);
    let DefinitionReport::RebuiltIndex {
        documents,
        nodes_visited,
        ..
    } = &outcome.definitions[0].1
    else {
        panic!("{:?}", outcome.definitions[0].1);
    };
    // The owner's subtree alone: the owner, `a`, `b`, and its `oak:index`
    // with the definition's five visible nodes — never `/content`,
    // `/content/other`, `/jcr:system` or the root. Every one is a document
    // under the `nt:base` rule but `oak:index`, which carries no property
    // to index.
    assert_eq!(*nodes_visited, 9, "{nodes_visited} nodes visited");
    assert_eq!(*documents, 8, "{documents} documents");

    let repository = Repository::open(&store).expect("open");
    let node = repository
        .node_at_path(NESTED_LUCENE)
        .expect("resolve")
        .expect("exists");
    let model = froe::index::IndexDefinition::read(&node, NESTED_LUCENE).expect("model");
    let alpha = froe::index::lucene::term_lookup::stored_paths_for_term(
        &repository,
        &node,
        &model,
        ":fulltext",
        "alpha",
        10,
    )
    .expect("read the index");
    assert_eq!(
        alpha,
        vec!["/a".to_owned()],
        "the owner-relative path of the owner's child, and not /content/other"
    );
    let status = digest_lines(&store, &format!("{NESTED_LUCENE}/:status")).join(" ");
    assert!(status.contains("indexedNodes=Long:8"), "{status}");
    assert_eq!(
        digest_lines(&store, "/oak:index"),
        oak_index_before,
        "nothing is installed under /oak:index"
    );
}

#[test]
fn a_nested_definition_whose_owner_the_lane_checkpoint_lacks_is_refused() {
    let directory = TestDirectory::new("nested-owner-absent");
    let store = nested_store(
        &directory,
        Layout {
            nested: Node::new().with_child("lucene", lucene_definition(Vec::new(), Vec::new())),
            root_definitions: Vec::new(),
            owner_at_checkpoint: false,
        },
    );
    let refusals = refusals(&store, &directory, NESTED_LUCENE);
    assert!(
        refusals.iter().any(|refusal| refusal.contains(OWNER)
            && refusal.contains("lane checkpoint lane-checkpoint does not hold")),
        "{refusals:?}"
    );
}
