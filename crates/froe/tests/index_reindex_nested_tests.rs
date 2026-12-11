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
    /// A hidden child of the owner, `:hidden`, when one is wanted.
    owner_hidden_child: Option<Node>,
}

/// A repository with the owner `/content/site` (two titled children and
/// the nested `oak:index`), a titled sibling outside it, and a lane whose
/// checkpoint pins the same tree.
fn nested_store(directory: &TestDirectory, layout: Layout) -> PathBuf {
    let store = directory.store();
    let mut site = typed()
        .with_child("a", titled("Alpha Nested"))
        .with_child("b", titled("Beta Nested"))
        .with_child("oak:index", layout.nested);
    if let Some(hidden) = layout.owner_hidden_child {
        site = site.with_child(":hidden", hidden);
    }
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
            owner_hidden_child: None,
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
            owner_hidden_child: None,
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
            owner_hidden_child: None,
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
            owner_hidden_child: None,
        },
    );
    let refusals = refusals(&store, &directory, NESTED_LUCENE);
    assert!(
        refusals.iter().any(|refusal| refusal.contains(OWNER)
            && refusal.contains("lane checkpoint lane-checkpoint does not hold")),
        "{refusals:?}"
    );
}

/// A layout for the unnamed-run tests: the flagged nested `title`, an
/// unflagged nested `quiet` beside it, and a flagged definition under the
/// owner's hidden child `:hidden`, which Oak's visible-editor walk never
/// enters.
fn unnamed_run_layout() -> Layout {
    let quiet = title_definition().with("reindex", Property::Boolean(false));
    Layout {
        nested: Node::new()
            .with_child("title", title_definition())
            .with_child("quiet", quiet),
        root_definitions: Vec::new(),
        owner_at_checkpoint: true,
        owner_hidden_child: Some(Node::new().with_child(
            "oak:index",
            Node::new().with_child("ghost", title_definition()),
        )),
    }
}

#[test]
fn an_unnamed_run_finds_a_flagged_nested_definition_as_oaks_indexer_does() {
    // The store's `nodetype` index declares no `oak:QueryIndexDefinition`,
    // so Oak's index path service lists `/oak:index`'s children alone —
    // while Oak's `IndexUpdate` consults every visible node's `oak:index`
    // and rebuilds the flagged nested definition all the same.
    let directory = TestDirectory::new("nested-unnamed");
    let store = nested_store(&directory, unnamed_run_layout());
    let quiet_before = record_at(&store, "/content/site/oak:index/quiet");
    let ghost_before = record_at(&store, "/content/site/:hidden/oak:index/ghost");

    let outcome = reindex(&store, options(&directory)).expect("reindex");

    let rebuilt: Vec<&str> = outcome
        .definitions
        .iter()
        .map(|(path, _)| path.as_str())
        .collect();
    assert_eq!(
        rebuilt,
        vec![NESTED_PROPERTY],
        "the flagged nested definition, and neither the unflagged one nor the hidden one"
    );
    let DefinitionReport::Rebuilt { entries, .. } = &outcome.definitions[0].1 else {
        panic!("{:?}", outcome.definitions[0].1);
    };
    assert_eq!(*entries, 2, "over its owner, with owner-relative paths");
    assert_eq!(
        record_at(&store, "/content/site/oak:index/quiet"),
        quiet_before,
        "an unflagged nested definition is left alone"
    );
    assert_eq!(
        record_at(&store, "/content/site/:hidden/oak:index/ghost"),
        ghost_before,
        "a definition under a hidden node is never consulted"
    );
}

#[test]
fn a_named_run_does_not_walk_and_rebuilds_only_what_it_names() {
    let directory = TestDirectory::new("nested-named-only");
    let store = nested_store(&directory, unnamed_run_layout());
    let plan = plan_reindex(
        &store,
        &options(&directory).with_indexes(["/oak:index/nodetype".to_owned()]),
    )
    .expect("plan");
    assert!(
        plan.actions
            .iter()
            .all(|action| !format!("{action:?}").contains("/content/site")),
        "a named run considers the named definition alone: {:?}",
        plan.actions
    );
}

#[test]
fn a_listing_walks_for_the_nested_definitions_the_path_service_cannot_list() {
    let directory = TestDirectory::new("nested-listing");
    let store = nested_store(&directory, unnamed_run_layout());
    let repository = Repository::open(&store).expect("open");
    let super_root = repository.head();

    let printer = froe::index::inventory::IndexInventory::collect(&repository, &super_root)
        .expect("the path service's answer");
    let path_service_paths: Vec<&str> = printer
        .indexes
        .iter()
        .map(|info| info.path.as_str())
        .collect();
    assert_eq!(
        path_service_paths,
        vec!["/oak:index/nodetype"],
        "Oak's printer lists the root alone"
    );
    // A nodetype index that is usable but declares no
    // `oak:QueryIndexDefinition` is the path service's quiet branch: it
    // answers with `/oak:index`'s children and raises nothing.
    assert!(
        !printer.warnings.iter().any(|warning| matches!(
            warning,
            froe::index::IndexWarning::NonRootDefinitionsFoundByWalking { .. }
        )),
        "{:?}",
        printer.warnings
    );

    let listing = froe::index::inventory::IndexInventory::collect_walking_when_unlisted(
        &repository,
        &super_root,
        &mut froe::progress::DiscardedProgress,
    )
    .expect("the walked listing");
    let listed: Vec<&str> = listing
        .indexes
        .iter()
        .map(|info| info.path.as_str())
        .collect();
    assert_eq!(
        listed.first(),
        Some(&"/oak:index/nodetype"),
        "the path service's own come first"
    );
    // The walked ones follow in `oak:index`'s stored child order, which is
    // the map record's rather than the order the fixture named them in.
    let mut walked = listed[1..].to_vec();
    walked.sort_unstable();
    assert_eq!(
        walked,
        vec![
            "/content/site/oak:index/quiet",
            "/content/site/oak:index/title"
        ],
        "both nested definitions, and never the hidden one"
    );
    assert!(
        listing.warnings.iter().any(|warning| matches!(
            warning,
            froe::index::IndexWarning::NonRootDefinitionsFoundByWalking { .. }
        )) && !listing.warnings.iter().any(|warning| matches!(
            warning,
            froe::index::IndexWarning::NonRootDefinitionsNotEnumerated { .. }
        )),
        "{:?}",
        listing.warnings
    );
}

#[test]
fn discovery_takes_only_query_index_definitions_under_oak_index_nodes() {
    let directory = TestDirectory::new("nested-discovery");
    let not_a_definition = typed().with("type", Property::Text("property".to_owned()));
    let mut layout = unnamed_run_layout();
    layout.nested = layout.nested.with_child("loose", not_a_definition);
    let store = nested_store(&directory, layout);
    let repository = Repository::open(&store).expect("open");
    let content_root = repository.content_root().expect("content root");

    let found = froe::index::discovery::discover_definition_paths(
        &content_root,
        &mut froe::progress::DiscardedProgress,
    )
    .expect("walk");

    assert_eq!(
        found.first().map(String::as_str),
        Some("/oak:index/nodetype"),
        "an owner comes before its descendants"
    );
    let mut nested = found[1..].to_vec();
    nested.sort_unstable();
    assert_eq!(
        nested,
        vec![
            "/content/site/oak:index/quiet".to_owned(),
            "/content/site/oak:index/title".to_owned(),
        ],
        "an nt:unstructured child of oak:index is not a definition, and a hidden subtree \
         is never entered"
    );
}
