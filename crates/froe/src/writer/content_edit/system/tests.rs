//! End-to-end tests of `/jcr:system` edits and the registration
//! operations, through the pipeline over an in-memory store whose node
//! type registry is itself registered — and compiled — by a CND import.

mod binary_defaults;
mod missing_registries;
mod namespaces;
mod node_types;
mod privileges;
mod protection;

use crate::content::node::{NodeState, PropertyValues};
use crate::content::property::PropertyType;
use crate::content::property::PropertyValue;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::fixture::{Node, operations, path, write, writer};
use crate::writer::content_edit::pipeline::{StagedBatch, StagedSegments, stage};
use crate::writer::content_edit::problem::{EditError, EditProblem, EditResult};
use crate::writer::content_edit::session::values::SessionValues;
use crate::writer::content_edit::snapshot::node_at;
use crate::writer::memory_segments::MemorySegments;
use crate::writer::record_writer::RecordWriter;

use super::content_root;

/// The built-in types the tests need, shaped as Oak's
/// `builtin_nodetypes.cnd` declares them — `nt:propertyDefinition`'s
/// literal-word value constraints included.
pub(crate) const BUILT_INS: &str = r"
<jcr='http://www.jcp.org/jcr/1.0'>
<nt='http://www.jcp.org/jcr/nt/1.0'>
<mix='http://www.jcp.org/jcr/mix/1.0'>
<rep='internal'>

[nt:base] abstract
  - jcr:primaryType (NAME) mandatory autocreated protected COMPUTE
  - jcr:mixinTypes (NAME) protected multiple COMPUTE

[nt:unstructured] orderable
  - * (UNDEFINED) multiple
  - * (UNDEFINED)
  + * (nt:base) = nt:unstructured sns VERSION

[rep:root] > nt:unstructured
  + jcr:system (rep:system) = rep:system mandatory IGNORE

[rep:system] orderable
  + jcr:versionStorage (nt:unstructured) = nt:unstructured protected ABORT
  + jcr:nodeTypes (rep:nodeTypes) = rep:nodeTypes mandatory protected ABORT
  + jcr:configurations (nt:unstructured) = nt:unstructured protected ABORT
  + * (nt:base) = nt:base IGNORE
  + rep:privileges (rep:Privileges) = rep:Privileges protected ABORT

[rep:nodeTypes]
  + * (nt:nodeType) = nt:nodeType protected ABORT

[nt:nodeType]
  - jcr:nodeTypeName (NAME) protected mandatory
  - jcr:supertypes (NAME) protected multiple
  - jcr:isAbstract (BOOLEAN) protected mandatory
  - jcr:isQueryable (BOOLEAN) protected mandatory
  - jcr:isMixin (BOOLEAN) protected mandatory
  - jcr:hasOrderableChildNodes (BOOLEAN) protected mandatory
  - jcr:primaryItemName (NAME) protected
  + jcr:propertyDefinition (nt:propertyDefinition) = nt:propertyDefinition protected sns
  + jcr:childNodeDefinition (nt:childNodeDefinition) = nt:childNodeDefinition protected sns

[nt:propertyDefinition]
  - jcr:name (NAME) protected
  - jcr:autoCreated (BOOLEAN) protected mandatory
  - jcr:mandatory (BOOLEAN) protected mandatory
  - jcr:onParentVersion (STRING) protected mandatory
    < 'COPY', 'VERSION', 'INITIALIZE', 'COMPUTE', 'IGNORE', 'ABORT'
  - jcr:protected (BOOLEAN) protected mandatory
  - jcr:requiredType (STRING) protected mandatory
    < 'STRING', 'URI', 'BINARY', 'LONG', 'DOUBLE', 'DECIMAL', 'BOOLEAN', 'DATE', 'NAME', 'PATH',
      'REFERENCE', 'WEAKREFERENCE', 'UNDEFINED'
  - jcr:valueConstraints (STRING) protected multiple
  - jcr:defaultValues (UNDEFINED) protected multiple
  - jcr:multiple (BOOLEAN) protected mandatory
  - jcr:availableQueryOperators (NAME) protected mandatory multiple
  - jcr:isFullTextSearchable (BOOLEAN) protected mandatory
  - jcr:isQueryOrderable (BOOLEAN) protected mandatory

[nt:childNodeDefinition]
  - jcr:name (NAME) protected
  - jcr:autoCreated (BOOLEAN) protected mandatory
  - jcr:mandatory (BOOLEAN) protected mandatory
  - jcr:onParentVersion (STRING) protected mandatory
    < 'COPY', 'VERSION', 'INITIALIZE', 'COMPUTE', 'IGNORE', 'ABORT'
  - jcr:protected (BOOLEAN) protected mandatory
  - jcr:requiredPrimaryTypes (NAME) = 'nt:base' protected mandatory multiple
  - jcr:defaultPrimaryType (NAME) protected
  - jcr:sameNameSiblings (BOOLEAN) protected mandatory

[rep:NodeType] > nt:nodeType
  - rep:supertypes (NAME) protected multiple IGNORE
  - rep:primarySubtypes (NAME) protected multiple IGNORE
  - rep:mixinSubtypes (NAME) protected multiple IGNORE
  - rep:mandatoryProperties (NAME) protected multiple IGNORE
  - rep:mandatoryChildNodes (NAME) protected multiple IGNORE
  - rep:protectedProperties (NAME) protected multiple IGNORE
  - rep:protectedChildNodes (NAME) protected multiple IGNORE
  - rep:hasProtectedResidualProperties (BOOLEAN) protected IGNORE
  - rep:hasProtectedResidualChildNodes (BOOLEAN) protected IGNORE
  - rep:namedSingleValuedProperties (NAME) protected multiple IGNORE
  + rep:namedPropertyDefinitions (rep:NamedPropertyDefinitions)
    = rep:NamedPropertyDefinitions protected IGNORE
  + rep:residualPropertyDefinitions (rep:PropertyDefinitions)
    = rep:PropertyDefinitions protected IGNORE
  + rep:namedChildNodeDefinitions (rep:NamedChildNodeDefinitions)
    = rep:NamedChildNodeDefinitions protected IGNORE
  + rep:residualChildNodeDefinitions (rep:ChildNodeDefinitions)
    = rep:ChildNodeDefinitions protected IGNORE

[rep:NamedPropertyDefinitions]
  + * (rep:PropertyDefinitions) = rep:PropertyDefinitions protected IGNORE
[rep:PropertyDefinitions]
  + * (rep:PropertyDefinition) = rep:PropertyDefinition protected IGNORE
[rep:PropertyDefinition] > nt:propertyDefinition
  - rep:declaringNodeType (NAME) protected mandatory IGNORE
[rep:NamedChildNodeDefinitions]
  + * (rep:ChildNodeDefinitions) = rep:ChildNodeDefinitions protected IGNORE
[rep:ChildNodeDefinitions]
  + * (rep:ChildNodeDefinition) = rep:ChildNodeDefinition protected IGNORE
[rep:ChildNodeDefinition] > nt:childNodeDefinition
  - rep:declaringNodeType (NAME) protected mandatory IGNORE

[rep:Unstructured]
  - * (UNDEFINED) multiple
  - * (UNDEFINED)
  + * (nt:base) = rep:Unstructured IGNORE

[rep:Privileges]
  - rep:next (LONG) protected multiple mandatory IGNORE
  + * (rep:Privilege) = rep:Privilege protected IGNORE
[rep:Privilege]
  - rep:isAbstract (BOOLEAN) protected IGNORE
  - rep:aggregates (NAME) protected multiple IGNORE
  - rep:bits (LONG) protected multiple mandatory IGNORE

[rep:PermissionStore]
  - rep:accessControlledPath (STRING) protected IGNORE
  - rep:numPermissions (LONG) protected IGNORE
  - rep:modCount (LONG) protected IGNORE
  + * (rep:PermissionStore) = rep:PermissionStore protected IGNORE
  + * (rep:Permissions) = rep:Permissions protected IGNORE

[rep:Permissions]
  - * (UNDEFINED) protected IGNORE
  - * (UNDEFINED) protected multiple IGNORE
  + * (rep:Permissions) = rep:Permissions protected IGNORE

[mix:title] mixin
  - jcr:title (STRING)
  - jcr:description (STRING)

[nt:hierarchyNode] abstract
[nt:folder] > nt:hierarchyNode
  + * (nt:hierarchyNode) VERSION
";

/// The namespace mappings of the initial store, in the order written.
pub(crate) const MAPPINGS: [(&str, &str); 7] = [
    ("jcr", "http://www.jcp.org/jcr/1.0"),
    ("nt", "http://www.jcp.org/jcr/nt/1.0"),
    ("mix", "http://www.jcp.org/jcr/mix/1.0"),
    ("rep", "internal"),
    ("xml", "http://www.w3.org/XML/1998/namespace"),
    ("sv", "http://www.jcp.org/jcr/sv/1.0"),
    ("oak", "http://jackrabbit.apache.org/oak/ns/1.0"),
];

/// A store with an empty type registry, the namespaces, a privilege
/// store holding `jcr:read` and `jcr:all` over two built-ins, a
/// permission store and `/content`.
fn initial() -> (MemorySegments, RecordIdentifier) {
    initial_without(&[])
}

/// [`initial`] without the `/jcr:system` children named in `omitted`
/// (`rep:privileges/jcr:all` omits that privilege).
fn initial_without(omitted: &[&str]) -> (MemorySegments, RecordIdentifier) {
    initial_store(omitted, Node::typed("nt:unstructured"))
}

/// [`initial_without`], with `content` at `/content`.
fn initial_store(omitted: &[&str], content: Node) -> (MemorySegments, RecordIdentifier) {
    let mut namespaces = Node::typed("rep:Unstructured");
    for (prefix, uri) in MAPPINGS {
        namespaces = namespaces.string(prefix, uri);
    }
    let long = |value: i64| value.to_string();
    let privileges = Node::typed("rep:Privileges")
        .multiple("rep:next", PropertyType::Long, &[&long(1 << 21)])
        .child(
            "rep:readNodes",
            Node::typed("rep:Privilege").multiple("rep:bits", PropertyType::Long, &["1"]),
        )
        .child(
            "rep:readProperties",
            Node::typed("rep:Privilege").multiple("rep:bits", PropertyType::Long, &["2"]),
        )
        .child(
            "jcr:read",
            Node::typed("rep:Privilege")
                .names("rep:aggregates", &["rep:readNodes", "rep:readProperties"])
                .multiple("rep:bits", PropertyType::Long, &["3"]),
        );
    let privileges = if omitted.contains(&"rep:privileges/jcr:all") {
        privileges
    } else {
        privileges.child(
            "jcr:all",
            Node::typed("rep:Privilege")
                .names("rep:aggregates", &["jcr:read"])
                .multiple("rep:bits", PropertyType::Long, &[&long((1 << 21) - 1)]),
        )
    };
    let children = [
        ("jcr:nodeTypes", Node::typed("rep:nodeTypes")),
        ("rep:namespaces", namespaces),
        ("rep:privileges", privileges),
        (
            "rep:permissionStore",
            Node::typed("rep:PermissionStore").string("rep:accessControlledPath", "x"),
        ),
        ("jcr:versionStorage", Node::typed("nt:unstructured")),
    ];
    let system = children
        .into_iter()
        .filter(|(name, _)| !omitted.contains(name))
        .fold(Node::typed("rep:system"), |system, (name, child)| {
            system.child(name, child)
        });
    let root = Node::typed("rep:root")
        .child("jcr:system", system)
        .child("content", content);
    let super_root = Node::default()
        .child("root", root)
        .child("checkpoints", Node::default());
    let mut writer = writer();
    let head = write(&mut writer, &super_root);
    (writer.finish().unwrap(), head)
}

/// Stages `operations` over `head`.
fn run(
    staged: &StagedSegments<'_>,
    head: RecordIdentifier,
    operations: &[crate::writer::content_edit::model::Operation],
) -> EditResult<StagedBatch> {
    let generation = crate::writer::content_edit::fixture::GENERATION;
    stage(
        staged,
        head,
        operations,
        crate::writer::content_edit::pipeline::NewBinaries::Segments,
        &SessionValues::default(),
        true,
        &mut || Ok(RecordWriter::new(staged.sink(), generation)),
    )
}

/// Stages JSON `lines` over `head` and returns the new head.
fn apply(staged: &StagedSegments<'_>, head: RecordIdentifier, lines: &[&str]) -> RecordIdentifier {
    run(staged, head, &operations(lines))
        .unwrap()
        .head_after
        .expect("the batch changes the store")
}

/// The rule and operation of a refusal.
fn refusal(result: EditResult<StagedBatch>) -> (&'static str, Option<usize>, String) {
    match result {
        Err(EditError::Refused {
            operation,
            problem: EditProblem::Refused { rule, details, .. },
        }) => (rule, operation, details),
        Err(other) => panic!("expected a rule's refusal, got {other}"),
        Ok(_) => panic!("expected a refusal, the batch was accepted"),
    }
}

/// A JSON string literal of `text`.
pub(crate) fn quoted(text: &str) -> String {
    let mut quoted = String::from("\"");
    for character in text.chars() {
        match character {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            other => quoted.push(other),
        }
    }
    quoted.push('"');
    quoted
}

/// The `register-node-types` line importing `cnd`.
pub(crate) fn cnd_line(cnd: &str) -> String {
    format!(r#"{{"op":"register-node-types","cnd":{}}}"#, quoted(cnd))
}

/// The store after the built-in types are registered.
fn bootstrap(staged: &StagedSegments<'_>, head: RecordIdentifier) -> RecordIdentifier {
    apply(staged, head, &[&cnd_line(BUILT_INS)])
}

/// The node at `at` under `head`.
pub(crate) fn node<'store>(
    staged: &'store StagedSegments<'_>,
    head: RecordIdentifier,
    at: &str,
) -> Option<NodeState<'store>> {
    node_at(content_root(staged, head).unwrap(), &path(at)).unwrap()
}

/// The text values of property `name` at `at`.
pub(crate) fn values(
    staged: &StagedSegments<'_>,
    head: RecordIdentifier,
    at: &str,
    name: &str,
) -> Vec<String> {
    let Some(property) = node(staged, head, at).unwrap().property(name).unwrap() else {
        return Vec::new();
    };
    let text = |value: &PropertyValue| crate::writer::content_edit::node_types::value_text(value);
    match &property.values {
        PropertyValues::Single(value) => vec![text(value)],
        PropertyValues::Multiple(values) => values.iter().map(text).collect(),
    }
}

/// `String.hashCode` with its high half folded into the low, which
/// decides a `HashMap` bucket.
fn spread_hash(key: &str) -> u32 {
    let hash = key.encode_utf16().fold(0_i32, |hash, unit| {
        hash.wrapping_mul(31).wrapping_add(i32::from(unit))
    });
    let hash = hash.cast_unsigned();
    hash ^ (hash >> 16)
}

/// A plain model of a Java `HashMap`'s key order (no tree bins): keys
/// inserted in `keys` order into a table of `capacity` buckets, doubled
/// whenever the size passes three quarters of it. A resize keeps the
/// relative order of a bucket's keys, so a bucket iterates in insertion
/// order whatever the resizes.
fn hash_order(keys: &[String], mut capacity: usize) -> Vec<String> {
    let mut inserted: Vec<String> = Vec::new();
    for key in keys {
        if !inserted.contains(key) {
            inserted.push(key.clone());
        }
    }
    while inserted.len() * 4 > capacity * 3 {
        capacity *= 2;
    }
    iterate(&inserted, capacity)
}

/// Keys in bucket order, insertion order inside a bucket.
fn iterate(keys: &[String], capacity: usize) -> Vec<String> {
    let mut ordered: Vec<(usize, usize, String)> = keys
        .iter()
        .enumerate()
        .map(|(position, key)| {
            let bucket = usize::try_from(spread_hash(key)).unwrap() & (capacity - 1);
            (bucket, position, key.clone())
        })
        .collect();
    ordered.sort();
    ordered.into_iter().map(|(_, _, key)| key).collect()
}

/// `new HashMap<>(map)` of a map holding `size` keys in `source` order.
fn copy_order(source: &[String]) -> Vec<String> {
    #[expect(clippy::cast_precision_loss, reason = "a handful of keys")]
    let wanted = (source.len() as f32 / 0.75_f32 + 1.0) as usize;
    hash_order(source, wanted.next_power_of_two())
}
