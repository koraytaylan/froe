//! The index lifecycle of `write-index-lifecycle.md`, commit by commit,
//! through the whole pipeline: every behaviour of §2–§7 and every Oak
//! failure of §8, each by the section that specifies it.

use crate::content::node::{NodeState, PropertyValues};
use crate::content::property::{PropertyType, PropertyValue};
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::fixture::{self, Node, standard_types, store};
use crate::writer::content_edit::pipeline::{StagedBatch, StagedSegments, stage};
use crate::writer::content_edit::problem::{EditError, EditProblem};
use crate::writer::content_edit::session::values::{GeneratedKind, SessionValues};
use crate::writer::memory_segments::MemorySegments;
use crate::writer::record_writer::RecordWriter;

use super::tests::absorb;

pub(super) const NOW: &str = "2024-05-06T07:08:09.010Z";

/// One batch through the pipeline, its segments moved into `store`.
pub(super) fn commit(
    store: &mut MemorySegments,
    head: RecordIdentifier,
    lines: &[&str],
) -> Result<(RecordIdentifier, StagedBatch), EditError> {
    commit_at(store, head, lines, NOW)
}

/// [`commit`] with the session's clock at `now`.
pub(super) fn commit_at(
    store: &mut MemorySegments,
    head: RecordIdentifier,
    lines: &[&str],
    now: &str,
) -> Result<(RecordIdentifier, StagedBatch), EditError> {
    commit_session(
        store,
        head,
        lines,
        &SessionValues::new("admin", now.to_owned()),
    )
}

/// [`commit`] drawing generated values from `session`.
pub(super) fn commit_session(
    store: &mut MemorySegments,
    head: RecordIdentifier,
    lines: &[&str],
    session: &SessionValues,
) -> Result<(RecordIdentifier, StagedBatch), EditError> {
    let operations = fixture::operations(lines);
    let (staged, written) = {
        let segments = StagedSegments::new(store);
        let staged = stage(
            &segments,
            head,
            &operations,
            crate::writer::content_edit::pipeline::NewBinaries::Segments,
            session,
            true,
            &mut || Ok(RecordWriter::new(segments.sink(), fixture::GENERATION)),
        );
        (staged, segments.into_written())
    };
    absorb(store, written);
    let staged = staged?;
    Ok((staged.head_after.unwrap_or(head), staged))
}

/// The refusal's rule and the exception or first words it names.
pub(super) fn failure(result: Result<(RecordIdentifier, StagedBatch), EditError>) -> String {
    match result {
        Err(EditError::Refused {
            problem: EditProblem::Refused { rule, details, .. },
            ..
        }) => format!("{rule} {}", details.split(':').next().unwrap_or("")),
        Err(other) => format!("other {other}"),
        Ok(_) => "accepted".to_owned(),
    }
}

pub(super) fn node<'store>(
    store: &'store MemorySegments,
    head: RecordIdentifier,
    path: &str,
) -> NodeState<'store> {
    fixture::node(store, head, path).unwrap_or_else(|| panic!("no node at {path}"))
}

pub(super) fn child<'store>(parent: &NodeState<'store>, name: &str) -> Option<NodeState<'store>> {
    parent.child_node(name).unwrap()
}

pub(super) fn property(node: &NodeState<'_>, name: &str) -> Option<PropertyValues> {
    node.property(name).unwrap().map(|property| property.values)
}

pub(super) fn long(node: &NodeState<'_>, name: &str) -> Option<i64> {
    match property(node, name) {
        Some(PropertyValues::Single(PropertyValue::Long(value))) => Some(value),
        _ => None,
    }
}

pub(super) fn boolean(node: &NodeState<'_>, name: &str) -> Option<bool> {
    match property(node, name) {
        Some(PropertyValues::Single(PropertyValue::Boolean(value))) => Some(value),
        _ => None,
    }
}

pub(super) fn text(node: &NodeState<'_>, name: &str) -> Option<String> {
    node.property(name)
        .unwrap()
        .and_then(|property| match property.values {
            PropertyValues::Single(value) => value.as_text(),
            PropertyValues::Multiple(_) => None,
        })
}

pub(super) fn texts(node: &NodeState<'_>, name: &str) -> Vec<String> {
    node.property(name)
        .unwrap()
        .map(|property| crate::index::converting_strings(Some(&property)))
        .unwrap_or_default()
}

/// The `(key, path)` pairs a content-mirror storage node holds.
pub(super) fn mirror(storage: &NodeState<'_>) -> Vec<(String, String)> {
    let mut entries = Vec::new();
    for (key, node) in storage.child_node_entries().unwrap() {
        let mut pending = vec![(String::new(), node)];
        while let Some((path, node)) = pending.pop() {
            if node.property("match").unwrap().is_some() {
                entries.push((
                    key.clone(),
                    if path.is_empty() {
                        "/".to_owned()
                    } else {
                        path.clone()
                    },
                ));
            }
            for (name, child) in node.child_node_entries().unwrap() {
                pending.push((format!("{path}/{name}"), child));
            }
        }
    }
    entries.sort();
    entries
}

pub(super) fn property_definition(names: &[&str]) -> Node {
    Node::typed("oak:QueryIndexDefinition")
        .string("type", "property")
        .names("propertyNames", names)
}

/// A repository whose `/oak:index` holds `definitions` and whose content
/// is `content`.
pub(super) fn repository(
    definitions: Vec<(&str, Node)>,
    content: Node,
) -> (MemorySegments, RecordIdentifier) {
    let mut index = Node::typed("nt:unstructured");
    for (name, definition) in definitions {
        index = index.child(name, definition);
    }
    store(
        &standard_types(),
        vec![("oak:index", index), ("content", content)],
    )
}

pub(super) fn titled(title: &str) -> Node {
    Node::typed("nt:unstructured").string("jcr:title", title)
}

pub(super) fn set_line(path: &str, name: &str, kind: &str, value: &str) -> String {
    format!(
        r#"{{"op":"set","path":"{path}","property":"{name}","value":{{"type":"{kind}","value":{value}}}}}"#
    )
}

// §3: adding a definition, and the rebuild it earns.

#[test]
fn a_definition_added_to_an_existing_owner_is_rebuilt_in_the_same_commit() {
    let (mut store, head) = repository(
        Vec::new(),
        Node::typed("nt:unstructured")
            .child("a", titled("alpha"))
            .child("b", titled("beta")),
    );
    let line = r#"{"op":"add-node","path":"/oak:index/title","primaryType":"oak:QueryIndexDefinition","properties":{"type":{"type":"String","value":"property"},"propertyNames":{"type":"Name","values":["jcr:title"]},"reindex":{"type":"Boolean","value":false}}}"#;
    let (head, staged) = commit(&mut store, head, &[line]).unwrap();
    let definition = node(&store, head, "/oak:index/title");
    assert_eq!(
        mirror(&child(&definition, ":index").unwrap()),
        [
            ("alpha".to_owned(), "/content/a".to_owned()),
            ("beta".to_owned(), "/content/b".to_owned())
        ]
    );
    // Rebuilt even though the session set `reindex = false` (§3, first row).
    assert_eq!(boolean(&definition, "reindex"), Some(false));
    assert_eq!(long(&definition, "reindexCount"), Some(1));
    assert_eq!(staged.index.rebuilt.len(), 1);
    assert_eq!(staged.index.rebuilt[0].owner, "/");
    assert_eq!(staged.index.rebuilt[0].path, "/oak:index/title");
}

#[test]
fn a_definition_inside_an_added_subtree_is_rebuilt_over_its_owner_with_relative_paths() {
    let (mut store, head) = repository(Vec::new(), Node::typed("nt:unstructured"));
    let line = r#"{"op":"add-node","path":"/content/site","primaryType":"nt:unstructured","children":{"page":{"primaryType":"nt:unstructured","properties":{"jcr:title":{"type":"String","value":"home"}}},"oak:index":{"primaryType":"nt:unstructured","children":{"title":{"primaryType":"oak:QueryIndexDefinition","properties":{"type":{"type":"String","value":"property"},"propertyNames":{"type":"Name","values":["jcr:title"]}}}}}}}"#;
    let (head, staged) = commit(&mut store, head, &[line]).unwrap();
    let definition = node(&store, head, "/content/site/oak:index/title");
    // §4.1: the path below the owner, with its leading slash.
    assert_eq!(
        mirror(&child(&definition, ":index").unwrap()),
        [("home".to_owned(), "/page".to_owned())]
    );
    assert_eq!(staged.index.rebuilt[0].owner, "/content/site");
    // Later commits maintain it incrementally at the same scope.
    let (head, _) = commit(
        &mut store,
        head,
        &[&set_line(
            "/content/site/page",
            "jcr:title",
            "String",
            r#""away""#,
        )],
    )
    .unwrap();
    let definition = node(&store, head, "/content/site/oak:index/title");
    assert_eq!(
        mirror(&child(&definition, ":index").unwrap()),
        [("away".to_owned(), "/page".to_owned())]
    );
}

#[test]
fn a_nested_definition_sees_only_its_owners_subtree() {
    let (mut store, head) = repository(
        Vec::new(),
        Node::typed("nt:unstructured").child(
            "site",
            Node::typed("nt:unstructured")
                .child(
                    "oak:index",
                    Node::typed("nt:unstructured").child(
                        "title",
                        property_definition(&["jcr:title"]).child(":index", Node::default()),
                    ),
                )
                .child("page", Node::typed("nt:unstructured")),
        ),
    );
    let (head, staged) = commit(
        &mut store,
        head,
        &[
            &set_line("/content/site/page", "jcr:title", "String", r#""inside""#),
            &set_line("/content", "jcr:title", "String", r#""outside""#),
        ],
    )
    .unwrap();
    let definition = node(&store, head, "/content/site/oak:index/title");
    assert_eq!(
        mirror(&child(&definition, ":index").unwrap()),
        [("inside".to_owned(), "/page".to_owned())]
    );
    assert_eq!(staged.index.rebuilt, Vec::new());
    assert_eq!(
        staged.index.maintained[0].added[0].path,
        "/content/site/page"
    );
}

// §2.5: the reindex branch.

#[test]
fn a_pending_reindex_rebuilds_and_rewrites_the_definition() {
    let (mut store, head) = repository(
        vec![(
            "title",
            property_definition(&["jcr:title"])
                .boolean("reindex", true)
                .prop("reindexCount", PropertyType::Long, "4")
                .prop("corrupt", PropertyType::Date, "2020-01-01T00:00:00.000Z")
                .child(
                    ":index",
                    Node::default().child("stale", Node::default().boolean("match", true)),
                )
                .child(
                    ":kept",
                    Node::default().boolean("retainNodeInReindex", true),
                )
                .child(
                    ":dropped",
                    Node::default().string("retainNodeInReindex", "true"),
                ),
        )],
        Node::typed("nt:unstructured").child("a", titled("alpha")),
    );
    let (head, staged) = commit(
        &mut store,
        head,
        &[&set_line("/content", "x", "String", r#""y""#)],
    )
    .unwrap();
    let definition = node(&store, head, "/oak:index/title");
    assert_eq!(boolean(&definition, "reindex"), Some(false));
    assert_eq!(long(&definition, "reindexCount"), Some(5));
    assert!(property(&definition, "corrupt").is_none());
    assert!(
        child(&definition, ":kept").is_some(),
        "a strict retain flag survives"
    );
    assert!(
        child(&definition, ":dropped").is_none(),
        "a STRING retain flag does not"
    );
    assert_eq!(
        mirror(&child(&definition, ":index").unwrap()),
        [("alpha".to_owned(), "/content/a".to_owned())]
    );
    assert_eq!(staged.index.rebuilt.len(), 1);
}

#[test]
fn reindex_async_moves_the_rebuild_to_the_async_reindex_lane() {
    let (mut store, head) = repository(
        vec![(
            "title",
            property_definition(&["jcr:title"])
                .boolean("reindex", true)
                .boolean("reindex-async", true)
                .child(":index", Node::default()),
        )],
        Node::typed("nt:unstructured").child("a", titled("alpha")),
    );
    let (head, staged) = commit(
        &mut store,
        head,
        &[&set_line("/content", "x", "String", r#""y""#)],
    )
    .unwrap();
    let definition = node(&store, head, "/oak:index/title");
    assert_eq!(text(&definition, "async").as_deref(), Some("async-reindex"));
    assert_eq!(boolean(&definition, "reindex"), Some(true));
    assert_eq!(staged.index.rebuilt, Vec::new());
}

#[test]
fn a_reference_and_a_counter_definition_are_rebuilt_over_their_owner() {
    let uuid = "0b2f8a39-6a5e-4c55-9b6c-3d1f0e4a7c21";
    let (mut store, head) = repository(
        vec![
            (
                "reference",
                Node::typed("oak:QueryIndexDefinition")
                    .string("type", "reference")
                    .boolean("reindex", true),
            ),
            (
                "counter",
                Node::typed("oak:QueryIndexDefinition")
                    .string("type", "counter")
                    .prop("resolution", PropertyType::Long, "1")
                    .prop("seed", PropertyType::Long, "42")
                    .boolean("reindex", true),
            ),
        ],
        Node::typed("nt:unstructured")
            .child(
                "target",
                Node::typed("nt:unstructured").string("jcr:uuid", uuid),
            )
            .child(
                "referrer",
                Node::typed("nt:unstructured").prop("link", PropertyType::Reference, uuid),
            ),
    );
    let (head, staged) = commit(
        &mut store,
        head,
        &[&set_line("/content", "x", "String", r#""y""#)],
    )
    .unwrap();
    let reference = node(&store, head, "/oak:index/reference");
    assert_eq!(
        mirror(&child(&reference, ":references").unwrap()),
        [(uuid.to_owned(), "/content/referrer/link".to_owned())]
    );
    assert!(child(&reference, ":weakreferences").is_none());
    let counter = node(&store, head, "/oak:index/counter");
    let expected = crate::writer::index::counter_builder::CounterBuilder::with_seed(42, 1)
        .build(&node(&store, head, "/"), &mut fixture::writer())
        .unwrap();
    assert_eq!(
        child(&counter, ":index").is_some(),
        expected.index_record.is_some()
    );
    if let Some(index) = child(&counter, ":index") {
        assert_eq!(
            long(&index, ":cnt"),
            expected.credited_by_path.get("/").copied()
        );
    }
    assert_eq!(staged.index.rebuilt.len(), 2);
}

#[test]
fn a_definition_removed_and_re_added_in_one_save_is_not_rebuilt() {
    let (mut store, head) = repository(
        vec![(
            "title",
            property_definition(&["jcr:title"]).child(":index", Node::default()),
        )],
        Node::typed("nt:unstructured").child("a", titled("alpha")),
    );
    let add = r#"{"op":"add-node","path":"/oak:index/title","primaryType":"oak:QueryIndexDefinition","properties":{"type":{"type":"String","value":"property"},"propertyNames":{"type":"Name","values":["jcr:title"]}}}"#;
    let (head, staged) = commit(
        &mut store,
        head,
        &[r#"{"op":"remove-node","path":"/oak:index/title"}"#, add],
    )
    .unwrap();
    let definition = node(&store, head, "/oak:index/title");
    // Not new by name, and no hidden child: incremental, from an empty
    // `:index` the root editor's `leave` creates.
    assert_eq!(staged.index.rebuilt, Vec::new());
    assert_eq!(mirror(&child(&definition, ":index").unwrap()), Vec::new());
    assert!(long(&definition, "reindexCount").is_none());
}

#[test]
fn a_renamed_definition_keeps_its_moved_storage_and_one_without_storage_is_rebuilt() {
    let (mut store, head) = repository(
        vec![
            (
                "title",
                property_definition(&["jcr:title"]).child(
                    ":index",
                    Node::default().child(
                        "alpha",
                        Node::default().child(
                            "content",
                            Node::default().child("a", Node::default().boolean("match", true)),
                        ),
                    ),
                ),
            ),
            (
                "reference",
                Node::typed("oak:QueryIndexDefinition").string("type", "reference"),
            ),
        ],
        Node::typed("nt:unstructured").child("a", titled("alpha")),
    );
    let (head, staged) = commit(
        &mut store,
        head,
        &[
            r#"{"op":"move","from":"/oak:index/title","to":"/oak:index/renamed"}"#,
            r#"{"op":"move","from":"/oak:index/reference","to":"/oak:index/references"}"#,
        ],
    )
    .unwrap();
    let rebuilt: Vec<&str> = staged
        .index
        .rebuilt
        .iter()
        .map(|index| index.path.as_str())
        .collect();
    assert_eq!(rebuilt, ["/oak:index/references"]);
    let renamed = node(&store, head, "/oak:index/renamed");
    assert_eq!(
        mirror(&child(&renamed, ":index").unwrap()),
        [("alpha".to_owned(), "/content/a".to_owned())]
    );
}

#[test]
fn a_copied_definition_is_rebuilt_in_the_copys_commit() {
    let (mut store, head) = repository(
        Vec::new(),
        Node::typed("nt:unstructured").child(
            "site",
            Node::typed("nt:unstructured")
                .child(
                    "oak:index",
                    Node::typed("nt:unstructured").child(
                        "title",
                        property_definition(&["jcr:title"])
                            .prop("reindexCount", PropertyType::Long, "2")
                            .child(":index", Node::default()),
                    ),
                )
                .child("page", titled("home")),
        ),
    );
    let (head, staged) = commit(
        &mut store,
        head,
        &[r#"{"op":"copy","from":"/content/site","to":"/content/copy"}"#],
    )
    .unwrap();
    let definition = node(&store, head, "/content/copy/oak:index/title");
    assert_eq!(long(&definition, "reindexCount"), Some(3));
    assert_eq!(
        mirror(&child(&definition, ":index").unwrap()),
        [("home".to_owned(), "/page".to_owned())]
    );
    assert_eq!(staged.index.rebuilt[0].owner, "/content/copy");
}

// §2.4 and §6.4: types without an editor.

#[test]
fn a_type_without_a_provider_is_flagged_and_disabled_and_ordered_are_inert() {
    let (mut store, head) = repository(
        vec![
            (
                "mystery",
                Node::typed("oak:QueryIndexDefinition").string("type", "mystery"),
            ),
            (
                "off",
                Node::typed("oak:QueryIndexDefinition").string("type", "disabled"),
            ),
            (
                "ordered",
                Node::typed("oak:QueryIndexDefinition")
                    .string("type", "ordered")
                    .boolean("reindex", true),
            ),
        ],
        Node::typed("nt:unstructured"),
    );
    let (head, staged) = commit(
        &mut store,
        head,
        &[&set_line("/content", "x", "String", r#""y""#)],
    )
    .unwrap();
    assert_eq!(
        boolean(&node(&store, head, "/oak:index/mystery"), "reindex"),
        Some(true)
    );
    assert!(property(&node(&store, head, "/oak:index/off"), "reindex").is_none());
    assert_eq!(
        boolean(&node(&store, head, "/oak:index/ordered"), "reindex"),
        Some(true)
    );
    assert_eq!(staged.index.actions.len(), 1, "{:?}", staged.index.actions);
}

#[test]
fn a_corrupt_definition_is_skipped_and_a_definition_oak_does_not_select_is_ignored() {
    let (mut store, head) = repository(
        vec![
            (
                "title",
                property_definition(&["jcr:title"])
                    .prop("corrupt", PropertyType::Date, "2020-01-01T00:00:00.000Z")
                    .child(":index", Node::default()),
            ),
            (
                "untyped",
                Node::typed("oak:QueryIndexDefinition").names("propertyNames", &["jcr:title"]),
            ),
            (
                "named",
                Node::typed("oak:QueryIndexDefinition")
                    .prop("type", PropertyType::Name, "property")
                    .names("propertyNames", &["jcr:title"]),
            ),
        ],
        Node::typed("nt:unstructured"),
    );
    let (head, staged) = commit(
        &mut store,
        head,
        &[&set_line("/content", "jcr:title", "String", r#""t""#)],
    )
    .unwrap();
    assert_eq!(staged.index.skipped, ["/oak:index/title"]);
    assert_eq!(
        mirror(&child(&node(&store, head, "/oak:index/title"), ":index").unwrap()),
        Vec::new()
    );
    assert!(child(&node(&store, head, "/oak:index/named"), ":index").is_none());
}

#[test]
fn an_unbuildable_path_filter_or_counter_setting_skips_the_definition() {
    let (mut store, head) = repository(
        vec![
            (
                "relative",
                property_definition(&["jcr:title"])
                    .multiple("includedPaths", PropertyType::String, &["relative"])
                    .child(":index", Node::default()),
            ),
            (
                "counter",
                Node::typed("oak:QueryIndexDefinition")
                    .string("type", "counter")
                    .multiple("resolution", PropertyType::Long, &["1", "2"]),
            ),
        ],
        Node::typed("nt:unstructured"),
    );
    let (_, staged) = commit(&mut store, head, &[r#"{"op":"add-node","path":"/content/n","primaryType":"nt:unstructured","properties":{"jcr:title":{"type":"String","value":"t"}}}"#]).unwrap();
    assert_eq!(
        staged.index.skipped,
        ["/oak:index/counter", "/oak:index/relative"]
    );
}

// §5: the disabler.

#[test]
fn supersedes_raises_the_flag_on_the_rebuild_and_the_next_commit_disables() {
    let (mut store, head) = repository(
        vec![
            (
                "old",
                property_definition(&["jcr:title"]).child(":index", Node::default()),
            ),
            (
                "typed",
                property_definition(&["status"])
                    .names(
                        "declaringNodeTypes",
                        &["nt:folder", "nt:unstructured", "sling:Folder"],
                    )
                    .child(":index", Node::default()),
            ),
        ],
        Node::typed("nt:unstructured"),
    );
    let add = r#"{"op":"add-node","path":"/oak:index/new","primaryType":"oak:QueryIndexDefinition","properties":{"type":{"type":"String","value":"property"},"propertyNames":{"type":"Name","values":["jcr:title"]},"supersedes":{"type":"String","values":["/oak:index/old","/oak:index/typed/@nt:folder"]}}}"#;
    let (head, staged) = commit(&mut store, head, &[add]).unwrap();
    let new = node(&store, head, "/oak:index/new");
    assert_eq!(boolean(&new, ":disableIndexesOnNextCycle"), Some(true));
    assert_eq!(
        text(&node(&store, head, "/oak:index/old"), "type").as_deref(),
        Some("property")
    );
    assert!(
        staged
            .index
            .actions
            .iter()
            .any(|action| action.path == "/oak:index/new")
    );
    // Commit n + 1 acts on the flag, whatever it is.
    let (head, _) = commit(
        &mut store,
        head,
        &[&set_line("/content", "x", "String", r#""y""#)],
    )
    .unwrap();
    let new = node(&store, head, "/oak:index/new");
    assert!(property(&new, ":disableIndexesOnNextCycle").is_none());
    assert_eq!(
        text(&node(&store, head, "/oak:index/old"), "type").as_deref(),
        Some("disabled")
    );
    let typed = node(&store, head, "/oak:index/typed");
    let property = typed.property("declaringNodeTypes").unwrap().unwrap();
    assert_eq!(property.property_type, PropertyType::Name);
    // Java's HashSet order of the two remaining names.
    let mut set = crate::java_hash::JavaHashSet::new();
    set.insert("nt:unstructured".to_owned());
    set.insert("sling:Folder".to_owned());
    let expected: Vec<String> = set.iter().map(str::to_owned).collect();
    assert_eq!(texts(&typed, "declaringNodeTypes"), expected);
}

#[test]
fn a_definition_disabled_earlier_in_the_loop_is_not_maintained_by_later_ones() {
    // `a` is judged first and disables `b` in the same commit; `b`, judged
    // later, reads `disabled` and is not maintained (§2.6).
    let (mut store, head) = repository(
        vec![
            (
                "a",
                property_definition(&["jcr:title"])
                    .multiple("supersedes", PropertyType::String, &["/oak:index/b"])
                    .boolean(":disableIndexesOnNextCycle", true)
                    .child(":index", Node::default()),
            ),
            (
                "b",
                property_definition(&["jcr:title"]).child(":index", Node::default()),
            ),
        ],
        Node::typed("nt:unstructured"),
    );
    let order: Vec<String> = node(&store, head, "/oak:index")
        .child_node_entries()
        .unwrap()
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    let (head, _) = commit(
        &mut store,
        head,
        &[&set_line("/content", "jcr:title", "String", r#""t""#)],
    )
    .unwrap();
    let b = node(&store, head, "/oak:index/b");
    assert_eq!(text(&b, "type").as_deref(), Some("disabled"));
    let maintained_b = !mirror(&child(&b, ":index").unwrap()).is_empty();
    assert_eq!(maintained_b, order[0] == "b", "stored order {order:?}");
}

// §6.3: the counter.

#[test]
fn a_counter_without_a_seed_draws_one_and_logs_it() {
    let (mut store, head) = repository(
        vec![(
            "counter",
            Node::typed("oak:QueryIndexDefinition")
                .string("type", "counter")
                .prop("resolution", PropertyType::Long, "1")
                .child(":index", Node::default()),
        )],
        Node::typed("nt:unstructured"),
    );
    let (head, staged) = commit(
        &mut store,
        head,
        &[r#"{"op":"add-node","path":"/content/n","primaryType":"nt:unstructured"}"#],
    )
    .unwrap();
    let counter = node(&store, head, "/oak:index/counter");
    let seed = long(&counter, "seed").expect("a LONG seed");
    let logged: Vec<_> = staged
        .generated
        .iter()
        .filter(|value| value.kind == GeneratedKind::Seed)
        .collect();
    assert_eq!(logged.len(), 1);
    assert_eq!(logged[0].value, seed.to_string());
    // This commit hashed with the full 64-bit seed.
    let hit =
        crate::index::counter::sip_hash::hash_for_path(seed, "/content/n").hash_code() & 1 == 0;
    let index = child(&counter, ":index").unwrap();
    assert_eq!(long(&index, ":cnt"), hit.then_some(2));
}

#[test]
fn a_moved_owner_re_inserts_its_subtree_into_its_counter() {
    // §4.4: the owner arrives with `before = MISSING_NODE`, so the
    // counter counts every node of the moved subtree again.
    let (mut store, head) = repository(
        Vec::new(),
        Node::typed("nt:unstructured").child(
            "site",
            Node::typed("nt:unstructured")
                .child(
                    "oak:index",
                    Node::typed("nt:unstructured").child(
                        "counter",
                        Node::typed("oak:QueryIndexDefinition")
                            .string("type", "counter")
                            .prop("resolution", PropertyType::Long, "1")
                            .prop("seed", PropertyType::Long, "7")
                            .boolean("reindex", true),
                    ),
                )
                .child("a", Node::typed("nt:unstructured"))
                .child("b", Node::typed("nt:unstructured"))
                .child("c", Node::typed("nt:unstructured")),
        ),
    );
    let (head, _) = commit(
        &mut store,
        head,
        &[&set_line("/content/site", "x", "String", r#""y""#)],
    )
    .unwrap();
    let before = child(
        &node(&store, head, "/content/site/oak:index/counter"),
        ":index",
    )
    .and_then(|index| long(&index, ":cnt"))
    .unwrap_or(0);
    let (head, _) = commit(
        &mut store,
        head,
        &[r#"{"op":"move","from":"/content/site","to":"/content/moved"}"#],
    )
    .unwrap();
    let after = child(
        &node(&store, head, "/content/moved/oak:index/counter"),
        ":index",
    )
    .and_then(|index| long(&index, ":cnt"))
    .unwrap_or(0);
    assert_eq!(after, before * 2);
}

// §7: mount-decorated storage.

#[test]
fn mount_children_are_ignored_incrementally_and_dropped_by_a_rebuild() {
    let (mut store, head) = repository(
        vec![
            (
                "title",
                property_definition(&["jcr:title"])
                    .child(":index", Node::default())
                    .child(":oak:mount-libs-index", Node::default()),
            ),
            (
                "flagged",
                property_definition(&["jcr:title"])
                    .boolean("reindex", true)
                    .child(":oak:mount-libs-index", Node::default()),
            ),
        ],
        Node::typed("nt:unstructured"),
    );
    let (head, _) = commit(
        &mut store,
        head,
        &[&set_line("/content", "jcr:title", "String", r#""t""#)],
    )
    .unwrap();
    assert!(
        child(
            &node(&store, head, "/oak:index/title"),
            ":oak:mount-libs-index"
        )
        .is_some()
    );
    let flagged = node(&store, head, "/oak:index/flagged");
    assert!(child(&flagged, ":oak:mount-libs-index").is_none());
    assert_eq!(
        mirror(&child(&flagged, ":index").unwrap()),
        [("t".to_owned(), "/content".to_owned())]
    );
}

#[test]
fn a_removed_definition_and_a_changed_one_act_without_a_rebuild() {
    let (mut store, head) = repository(
        vec![
            (
                "gone",
                property_definition(&["jcr:title"]).child(":index", Node::default()),
            ),
            (
                "title",
                property_definition(&["jcr:title"]).child(":index", Node::default()),
            ),
        ],
        Node::typed("nt:unstructured"),
    );
    // §3: the changed `propertyNames` drives this very commit's
    // maintenance, and the removed definition simply goes.
    let (head, staged) = commit(
        &mut store,
        head,
        &[
            r#"{"op":"remove-node","path":"/oak:index/gone"}"#,
            r#"{"op":"set","path":"/oak:index/title","property":"propertyNames","value":{"type":"Name","values":["status"]}}"#,
            r#"{"op":"add-node","path":"/content/a","primaryType":"nt:unstructured","properties":{"jcr:title":{"type":"String","value":"t"},"status":{"type":"String","value":"s"}}}"#,
        ],
    )
    .unwrap();
    assert_eq!(staged.index.rebuilt, Vec::new());
    assert!(fixture::node(&store, head, "/oak:index/gone").is_none());
    assert_eq!(
        mirror(&child(&node(&store, head, "/oak:index/title"), ":index").unwrap()),
        [("s".to_owned(), "/content/a".to_owned())]
    );
}

#[test]
fn adding_async_moves_a_definition_to_its_lane() {
    let (mut store, head) = repository(
        vec![(
            "title",
            property_definition(&["jcr:title"]).child(":index", Node::default()),
        )],
        Node::typed("nt:unstructured"),
    );
    let (head, staged) = commit(
        &mut store,
        head,
        &[
            r#"{"op":"set","path":"/oak:index/title","property":"async","value":{"type":"String","values":["async"]}}"#,
            &set_line("/content", "jcr:title", "String", r#""t""#),
        ],
    )
    .unwrap();
    assert_eq!(
        staged.index.on_lane,
        [("/oak:index/title".to_owned(), "async".to_owned())]
    );
    assert_eq!(
        mirror(&child(&node(&store, head, "/oak:index/title"), ":index").unwrap()),
        Vec::new()
    );
}
