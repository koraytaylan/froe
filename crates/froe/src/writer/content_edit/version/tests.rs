//! End-to-end tests of versioning (`write-versioning.md` §8.2), through
//! the pipeline over an in-memory store whose types — the built-ins, the
//! version types and a test type with one item per on-parent-version
//! action — are registered by a CND import, with the `uuid`, `nodetype`
//! and `reference` indexes.

mod auto;
mod chained;
mod explicit;
mod hooks;
mod reused_names;

use crate::content::property::PropertyType;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::fixture::{Node, operations, write, writer};
use crate::writer::content_edit::pipeline::{StagedBatch, StagedSegments, stage};
use crate::writer::content_edit::problem::{EditError, EditProblem, EditResult};
use crate::writer::content_edit::session::values::SessionValues;
use crate::writer::content_edit::system::tests::{BUILT_INS, MAPPINGS, cnd_line, node, values};
use crate::writer::content_edit::version::{VersionEvent, VersionEventKind};
use crate::writer::memory_segments::MemorySegments;
use crate::writer::record_writer::RecordWriter;

/// The version types of Oak's `builtin_nodetypes.cnd`, the lock mixin, and
/// `froe:opv` (§8): a property and a child per action.
const VERSION_TYPES: &str = r"
<jcr='http://www.jcp.org/jcr/1.0'>
<nt='http://www.jcp.org/jcr/nt/1.0'>
<mix='http://www.jcp.org/jcr/mix/1.0'>
<rep='internal'>
<froe='http://example.com/froe/1.0'>

[mix:referenceable] mixin
  - jcr:uuid (STRING) mandatory autocreated protected INITIALIZE

[mix:simpleVersionable] mixin
  - jcr:isCheckedOut (BOOLEAN) = 'true' mandatory autocreated protected IGNORE

[mix:versionable] > mix:simpleVersionable, mix:referenceable mixin
  - jcr:versionHistory (REFERENCE) mandatory protected IGNORE < 'nt:versionHistory'
  - jcr:baseVersion (REFERENCE) mandatory protected IGNORE < 'nt:version'
  - jcr:predecessors (REFERENCE) mandatory protected multiple IGNORE < 'nt:version'
  - jcr:mergeFailed (REFERENCE) protected multiple ABORT
  - jcr:activity (REFERENCE) protected
  - jcr:configuration (REFERENCE) protected IGNORE

[mix:lockable] mixin
  - jcr:lockOwner (STRING) protected IGNORE
  - jcr:lockIsDeep (BOOLEAN) protected IGNORE

[nt:versionHistory] > mix:referenceable
  - jcr:versionableUuid (STRING) mandatory autocreated protected ABORT
  - jcr:copiedFrom (WEAKREFERENCE) protected ABORT
  + jcr:rootVersion (nt:version) = nt:version mandatory autocreated protected ABORT
  + jcr:versionLabels (nt:versionLabels) = nt:versionLabels mandatory autocreated protected ABORT
  + * (nt:version) = nt:version protected ABORT

[nt:versionLabels]
  - * (REFERENCE) protected ABORT

[nt:version] > mix:referenceable
  - jcr:created (DATE) mandatory autocreated protected ABORT
  - jcr:predecessors (REFERENCE) protected multiple ABORT
  - jcr:successors (REFERENCE) protected multiple ABORT
  + jcr:frozenNode (nt:frozenNode) protected ABORT

[nt:frozenNode] orderable
  - jcr:frozenPrimaryType (NAME) mandatory autocreated protected ABORT
  - jcr:frozenMixinTypes (NAME) protected multiple ABORT
  - jcr:frozenUuid (STRING) mandatory autocreated protected ABORT
  - * (UNDEFINED) protected ABORT
  - * (UNDEFINED) protected multiple ABORT
  + * (nt:base) protected sns ABORT

[nt:versionedChild]
  - jcr:childVersionHistory (REFERENCE) mandatory autocreated protected ABORT

[rep:versionStorage]
  - * (UNDEFINED) protected ABORT
  - * (UNDEFINED) protected multiple ABORT
  + * (nt:versionHistory) = nt:versionHistory protected ABORT
  + * (rep:versionStorage) = rep:versionStorage protected ABORT

[rep:VersionablePaths] mixin
  - * (PATH) protected ABORT

[froe:opv] orderable
  - copy (STRING) COPY
  - version (STRING) VERSION
  - initialize (STRING) = 'initial' INITIALIZE
  - compute (STRING) COMPUTE
  - ignore (STRING) IGNORE
  - abort (STRING) ABORT
  + copied (nt:base) = nt:unstructured COPY
  + ignored (nt:base) = nt:unstructured IGNORE
  + * (nt:base) = nt:unstructured VERSION
";

/// The store before any type is registered: `/jcr:system` with an empty
/// registry and version storage, the three indexes, `/content`.
fn initial() -> (MemorySegments, RecordIdentifier) {
    initial_with(Vec::new())
}

/// [`initial`] with further index definitions.
fn initial_with(definitions: Vec<(&str, Node)>) -> (MemorySegments, RecordIdentifier) {
    initial_store(definitions, Some(Node::typed("nt:unstructured")))
}

/// [`initial`] with no `/jcr:system/jcr:versionStorage`.
fn initial_without_version_storage() -> (MemorySegments, RecordIdentifier) {
    initial_store(Vec::new(), None)
}

/// The initial store with further index definitions and, if given, the
/// version storage node.
fn initial_store(
    definitions: Vec<(&str, Node)>,
    version_storage: Option<Node>,
) -> (MemorySegments, RecordIdentifier) {
    let mut namespaces = Node::typed("rep:Unstructured");
    for (prefix, uri) in MAPPINGS {
        namespaces = namespaces.string(prefix, uri);
    }
    let long = |value: i64| value.to_string();
    let privileges = Node::typed("rep:Privileges")
        .multiple("rep:next", PropertyType::Long, &[&long(4)])
        .child(
            "jcr:read",
            Node::typed("rep:Privilege").multiple("rep:bits", PropertyType::Long, &["1"]),
        )
        .child(
            "jcr:all",
            Node::typed("rep:Privilege")
                .names("rep:aggregates", &["jcr:read"])
                .multiple("rep:bits", PropertyType::Long, &[&long(3)]),
        );
    let mut system = Node::typed("rep:system")
        .child("jcr:nodeTypes", Node::typed("rep:nodeTypes"))
        .child("rep:namespaces", namespaces)
        .child("rep:privileges", privileges);
    if let Some(version_storage) = version_storage {
        system = system.child("jcr:versionStorage", version_storage);
    }
    let index = Node::typed("nt:unstructured")
        .child(
            "uuid",
            Node::typed("oak:QueryIndexDefinition")
                .string("type", "property")
                .names("propertyNames", &["jcr:uuid"])
                .boolean("unique", true)
                .child(":index", Node::default()),
        )
        .child(
            "nodetype",
            Node::typed("oak:QueryIndexDefinition")
                .string("type", "property")
                .names("propertyNames", &["jcr:primaryType", "jcr:mixinTypes"]),
        )
        .child(
            "reference",
            Node::typed("oak:QueryIndexDefinition").string("type", "reference"),
        );
    let index = definitions
        .into_iter()
        .fold(index, |index, (name, definition)| {
            index.child(name, definition)
        });
    let root = Node::typed("rep:root")
        .child("jcr:system", system)
        .child("oak:index", index)
        .child("content", Node::typed("nt:unstructured"));
    let super_root = Node::default()
        .child("root", root)
        .child("checkpoints", Node::default());
    let mut writer = writer();
    let head = write(&mut writer, &super_root);
    (writer.finish().unwrap(), head)
}

/// The fixed clock of the tests.
const NOW: &str = "2026-01-02T03:04:05.006Z";

/// Stages JSON `lines` over `head`, versioning automatically when `auto`.
fn stage_lines(
    staged: &StagedSegments<'_>,
    head: RecordIdentifier,
    lines: &[&str],
    auto: bool,
) -> EditResult<StagedBatch> {
    let generation = crate::writer::content_edit::fixture::GENERATION;
    stage(
        staged,
        head,
        &operations(lines),
        crate::writer::content_edit::pipeline::NewBinaries::Segments,
        &SessionValues::new("admin", NOW.to_owned()),
        auto,
        &mut || Ok(RecordWriter::new(staged.sink(), generation)),
    )
}

/// Applies `lines` automatically versioned, and returns the batch.
fn run(staged: &StagedSegments<'_>, head: RecordIdentifier, lines: &[&str]) -> StagedBatch {
    stage_lines(staged, head, lines, true).unwrap()
}

/// Applies `lines` automatically versioned, and returns the new head.
fn apply(staged: &StagedSegments<'_>, head: RecordIdentifier, lines: &[&str]) -> RecordIdentifier {
    run(staged, head, lines)
        .head_after
        .expect("the batch changes the store")
}

/// The store with every type registered.
fn bootstrap(staged: &StagedSegments<'_>, head: RecordIdentifier) -> RecordIdentifier {
    apply(
        staged,
        head,
        &[&cnd_line(BUILT_INS), &cnd_line(VERSION_TYPES)],
    )
}

/// The refusal's rule or Oak code, and its details.
fn refusal(result: EditResult<StagedBatch>) -> (String, String) {
    match result {
        Err(EditError::Refused {
            problem: EditProblem::Refused { rule, details, .. },
            ..
        }) => (rule.to_owned(), details),
        Err(EditError::Refused {
            problem: EditProblem::CheckedIn { code, details, .. },
            ..
        }) => (code.to_owned(), details),
        Err(other) => panic!("expected a refusal, got {other}"),
        Ok(_) => panic!("expected a refusal, the batch was accepted"),
    }
}

/// The single value of `name` at `at`, or `None`.
fn value(
    staged: &StagedSegments<'_>,
    head: RecordIdentifier,
    at: &str,
    name: &str,
) -> Option<String> {
    values(staged, head, at, name).into_iter().next()
}

/// The history path of a versionable node at `at`.
fn history(staged: &StagedSegments<'_>, head: RecordIdentifier, at: &str) -> String {
    let uuid = value(staged, head, at, "jcr:uuid").expect("a versionable node has jcr:uuid");
    format!(
        "/jcr:system/jcr:versionStorage/{}/{}/{}/{uuid}",
        &uuid[0..2],
        &uuid[2..4],
        &uuid[4..6]
    )
}

/// The names of the versions of the history at `history`, root version
/// and labels aside, sorted.
fn versions(staged: &StagedSegments<'_>, head: RecordIdentifier, history: &str) -> Vec<String> {
    let Some(history) = node(staged, head, history) else {
        return Vec::new();
    };
    history
        .child_node_entries()
        .unwrap()
        .into_iter()
        .map(|(name, _)| name)
        .filter(|name| name != "jcr:rootVersion" && name != "jcr:versionLabels")
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// The name of the version the versionable at `at` has as its base.
fn base_version(staged: &StagedSegments<'_>, head: RecordIdentifier, at: &str) -> String {
    let history = history(staged, head, at);
    let base = value(staged, head, at, "jcr:baseVersion").expect("a base version");
    let names = node(staged, head, &history)
        .unwrap()
        .child_node_entries()
        .unwrap();
    names
        .into_iter()
        .find(|(_, version)| {
            version.property("jcr:uuid").unwrap().is_some_and(|uuid| {
                crate::writer::content_edit::snapshot::typed_property(uuid).values()
                    == [crate::writer::content_edit::model::TypedValue::String(
                        base.clone(),
                    )]
            })
        })
        .map(|(name, _)| name)
        .expect("the base version is a version of the history")
}

/// The events of `kind`, as `path detail`.
fn events(batch: &StagedBatch, kind: VersionEventKind) -> Vec<String> {
    batch
        .versioning
        .iter()
        .filter(|event| event.kind == kind)
        .map(|VersionEvent { path, detail, .. }| match detail {
            Some(detail) => format!("{path} {detail}"),
            None => path.clone(),
        })
        .collect()
}

/// `add-node` of an `nt:unstructured` versionable node at `at`.
fn add_versionable(at: &str) -> String {
    format!(
        r#"{{"op":"add-node","path":"{at}","primaryType":"nt:unstructured","mixins":["mix:versionable"]}}"#
    )
}

/// `set` of a `STRING` property.
fn set(at: &str, name: &str, text: &str) -> String {
    format!(
        r#"{{"op":"set","path":"{at}","property":"{name}","value":{{"type":"String","value":"{text}"}}}}"#
    )
}

/// An explicit version operation `op` on `at` with extra JSON `fields`.
fn version_op(op: &str, at: &str, fields: &str) -> String {
    format!(r#"{{"op":"{op}","path":"{at}"{fields}}}"#)
}

/// The registered store with a versionable `/content/v` (with a child
/// `c`), checked out, with an empty history.
fn with_versionable(staged: &StagedSegments<'_>, head: RecordIdentifier) -> RecordIdentifier {
    let head = bootstrap(staged, head);
    apply(
        staged,
        head,
        &[
            &add_versionable("/content/v"),
            r#"{"op":"add-node","path":"/content/v/c","primaryType":"nt:unstructured"}"#,
        ],
    )
}

/// Whether the node at `segments` (hidden ones allowed) exists under the
/// content root of `head`.
fn exists_at(staged: &StagedSegments<'_>, head: RecordIdentifier, segments: &[&str]) -> bool {
    let mut current =
        Some(crate::writer::content_edit::system::content_root(staged, head).unwrap());
    for segment in segments {
        current = current.and_then(|node| node.child_node(segment).unwrap());
    }
    current.is_some()
}

/// Whether the `uuid` index lists `uuid`.
fn indexed_uuid(staged: &StagedSegments<'_>, head: RecordIdentifier, uuid: &str) -> bool {
    exists_at(staged, head, &["oak:index", "uuid", ":index", uuid])
}
