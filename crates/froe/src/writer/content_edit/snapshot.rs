//! Reading stored content into the edit model: what `froe get` prints.
//!
//! A node becomes a [`NodeSpec`] whose printing parses back with the edit
//! format, so it can be edited and applied. Lookup goes through the child
//! maps one path segment at a time — never a walk — so a read costs in
//! proportion to the path's depth, not to the store or to any node's width.
//!
//! Hidden (`:`-prefixed) properties and children are Oak's bookkeeping
//! (`:childOrder`, index storage) and are not part of the edit model; they
//! are left out, as the format refuses them. `froe node` shows them.

use std::collections::HashSet;

use super::format::{
    MAXIMUM_LINE_BYTES, MAXIMUM_NESTING_DEPTH, encoded_key_bytes, encoded_names_bytes,
    encoded_property_bytes, encoded_string_bytes, print_property,
};
use super::tree::{CHILD_ORDER, ordered_children};

use crate::content::node::{NodeState, PropertyState, PropertyValues};
use crate::content::property::{PropertyType, PropertyValue};
use crate::content::value::BinaryValue;
use crate::error::{Error, Result};
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::model::{
    BinarySource, ContentPath, NodeSpec, TypedProperty, TypedValue,
};

/// Resolves `path` below `root` (a content root), one child-map lookup
/// per segment.
pub fn node_at<'provider>(
    root: NodeState<'provider>,
    path: &ContentPath,
) -> Result<Option<NodeState<'provider>>> {
    let mut current = root;
    for name in path.segments() {
        match current.child_node(name)? {
            Some(child) => current = child,
            None => return Ok(None),
        }
    }
    Ok(Some(current))
}

/// Converts one stored value. Stored text is taken as Oak wrote it, not
/// re-validated: a read must show what is there.
fn typed_value(value: PropertyValue) -> TypedValue {
    match value {
        PropertyValue::String(text) => TypedValue::String(text),
        PropertyValue::Binary(BinaryValue::Inline {
            length,
            record_identifier,
        }) => TypedValue::Binary(BinarySource::Preserved {
            record: record_identifier,
            length,
        }),
        PropertyValue::Binary(BinaryValue::External { blob_identifier }) => {
            TypedValue::Binary(BinarySource::External {
                identifier: blob_identifier,
            })
        }
        PropertyValue::Long(number) => TypedValue::Long(number),
        PropertyValue::Double(number) => TypedValue::Double(number),
        PropertyValue::Date(text) => TypedValue::Date(text),
        PropertyValue::Boolean(truth) => TypedValue::Boolean(truth),
        PropertyValue::Name(text) => TypedValue::Name(text),
        PropertyValue::Path(text) => TypedValue::Path(text),
        PropertyValue::Reference(text) => TypedValue::Reference(text),
        PropertyValue::WeakReference(text) => TypedValue::WeakReference(text),
        PropertyValue::Uri(text) => TypedValue::Uri(text),
        PropertyValue::Decimal(text) => TypedValue::Decimal(text),
    }
}

/// Converts a stored property into the edit model.
#[must_use]
pub fn typed_property(property: PropertyState) -> TypedProperty {
    match property.values {
        PropertyValues::Single(value) => TypedProperty::single(typed_value(value)),
        PropertyValues::Multiple(values) => {
            let values = values.into_iter().map(typed_value).collect();
            // Every value a stored property decodes to carries the type
            // its template names, so the multiple constructor's check
            // cannot fail; fall back to an empty list rather than panic
            // on a store that proves otherwise.
            TypedProperty::multiple(property.property_type, values).unwrap_or_else(|_| {
                TypedProperty::multiple(property.property_type, Vec::new())
                    .unwrap_or_else(|_| unreachable!("an empty list has no mismatched value"))
            })
        }
    }
}

/// The names a `jcr:primaryType` or `jcr:mixinTypes` property carries, when
/// it is stored as Oak stores it (NAME values).
pub(super) fn names_of(property: &PropertyState) -> Option<Vec<String>> {
    if property.property_type != PropertyType::Name {
        return None;
    }
    let values: Vec<&PropertyValue> = match &property.values {
        PropertyValues::Single(value) => vec![value],
        PropertyValues::Multiple(values) => values.iter().collect(),
    };
    values
        .into_iter()
        .map(|value| match value {
            PropertyValue::Name(name) => Some(name.clone()),
            _ => None,
        })
        .collect()
}

// Each child is a field in a nested "children" object. The root node
// and an add-node operation both start at JSON depth zero.
const CHILD_DEPTH: usize = 2;

fn too_deep(depth: usize) -> Error {
    Error::InvalidFormat {
        details: format!(
            "node at depth {depth} exceeds the edit format limit of {MAXIMUM_NESTING_DEPTH} JSON levels. Reduce --depth or read this subtree separately"
        ),
    }
}

/// Check the fields actually present. A leaf with only a primary type fits
/// deeper than one with a list of binary descriptors.
fn check_field_depth(spec: &NodeSpec, depth: usize) -> Result<()> {
    let remaining = MAXIMUM_NESTING_DEPTH - depth * CHILD_DEPTH;
    if remaining >= 5 {
        return Ok(());
    }
    if (remaining == 0 && spec.primary_type.is_some()) || (remaining < 2 && !spec.mixins.is_empty())
    {
        return Err(too_deep(depth));
    }
    for (_, property) in &spec.properties {
        // properties -> name -> value(s) -> optional array element ->
        // optional field of the binary descriptor.
        let populated = !property.values().is_empty();
        let levels = 3
            + usize::from(populated && property.is_multiple())
            + usize::from(populated && property.property_type() == PropertyType::Binary);
        if levels > remaining {
            return Err(too_deep(depth));
        }
    }
    Ok(())
}

const MAX_NODE_SPEC_VISITS: usize = 1_000_000;

/// Prints a stored property's edit-format JSON after checking its encoded
/// size, including escapes and binary descriptors, without allocating that
/// JSON until it is known to fit the line limit.
pub fn print_snapshot_property(property: PropertyState) -> Result<String> {
    let property = typed_property(property);
    SnapshotBudget::new(MAXIMUM_LINE_BYTES).charge(encoded_property_bytes(&property))?;
    Ok(print_property(&property))
}

fn too_large() -> Error {
    Error::InvalidFormat {
        details: format!(
            "snapshot exceeds the edit format limit of {MAXIMUM_LINE_BYTES} bytes per line. Reduce --depth or read individual nodes and properties"
        ),
    }
}

/// The remaining encoded JSON bytes, excluding the newline. Account for
/// keys, escapes, delimiters and every occurrence of a shared record.
struct SnapshotBudget {
    remaining: usize,
}

impl SnapshotBudget {
    const fn new(limit: usize) -> Self {
        Self { remaining: limit }
    }

    fn charge(&mut self, bytes: usize) -> Result<()> {
        self.remaining = self.remaining.checked_sub(bytes).ok_or_else(too_large)?;
        Ok(())
    }

    /// Reconcile a primary type or mixin field with its previous value.
    /// Stored slots can also carry these special names.
    fn replace_field(&mut self, spec: &NodeSpec, previous: usize, next: usize) -> Result<()> {
        let comma = usize::from(field_count(spec) > usize::from(previous > 0));
        if previous > 0 {
            self.remaining += previous + comma;
        }
        if next > 0 {
            self.charge(next + comma)?;
        }
        Ok(())
    }

    fn add_property(
        &mut self,
        spec: &mut NodeSpec,
        name: String,
        property: TypedProperty,
    ) -> Result<()> {
        if spec.properties.is_empty() {
            self.charge(encoded_key_bytes("properties") + 2 + usize::from(field_count(spec) > 0))?;
        } else {
            self.charge(1)?;
        }
        self.charge(encoded_key_bytes(&name) + encoded_property_bytes(&property))?;
        spec.properties.push((name, property));
        Ok(())
    }

    fn primary_type(&mut self, spec: &mut NodeSpec, name: Option<String>) -> Result<()> {
        let size = |name: &str| encoded_key_bytes("primaryType") + encoded_string_bytes(name);
        self.replace_field(
            spec,
            spec.primary_type.as_deref().map_or(0, size),
            name.as_deref().map_or(0, size),
        )?;
        spec.primary_type = name;
        Ok(())
    }

    fn mixins(&mut self, spec: &mut NodeSpec, names: Vec<String>) -> Result<()> {
        let size = |names: &[String]| {
            if names.is_empty() {
                0
            } else {
                encoded_key_bytes("mixins") + encoded_names_bytes(names)
            }
        };
        self.replace_field(spec, size(&spec.mixins), size(&names))?;
        spec.mixins = names;
        Ok(())
    }

    fn child_entry(&mut self, spec: &NodeSpec, name: &str, index: usize) -> Result<()> {
        if index == 0 {
            self.charge(encoded_key_bytes("children") + 2 + usize::from(field_count(spec) > 0))?;
        } else {
            self.charge(1)?;
        }
        // Include the child's own braces before walking its fields.
        self.charge(encoded_key_bytes(name) + 2)
    }
}

fn field_count(spec: &NodeSpec) -> usize {
    usize::from(spec.primary_type.is_some())
        + usize::from(!spec.mixins.is_empty())
        + usize::from(!spec.properties.is_empty())
        + usize::from(!spec.children.is_empty())
}

/// Reads a node into the edit model, with its children `depth` levels
/// deep (0: the node's own properties only). A snapshot must fit in one
/// edit-format line, measured during the walk.
pub fn node_spec(node: &NodeState<'_>, depth: usize) -> Result<NodeSpec> {
    Snapshot::new(MAXIMUM_LINE_BYTES).read(node, depth)
}

struct Snapshot {
    active_records: HashSet<RecordIdentifier>,
    visits: usize,
    budget: SnapshotBudget,
}

impl Snapshot {
    fn new(limit: usize) -> Self {
        Self {
            active_records: HashSet::new(),
            visits: 0,
            budget: SnapshotBudget::new(limit),
        }
    }

    fn read(&mut self, node: &NodeState<'_>, depth: usize) -> Result<NodeSpec> {
        self.budget.charge(2)?;
        self.node(node, depth, 0)
    }

    fn node(
        &mut self,
        node: &NodeState<'_>,
        remaining_depth: usize,
        current_depth: usize,
    ) -> Result<NodeSpec> {
        if current_depth > MAXIMUM_NESTING_DEPTH / CHILD_DEPTH {
            return Err(too_deep(current_depth));
        }
        self.visits += 1;
        if self.visits > MAX_NODE_SPEC_VISITS {
            return Err(Error::InvalidFormat {
                details: format!("node snapshot traversal exceeds {MAX_NODE_SPEC_VISITS} nodes"),
            });
        }
        let record = node.record_identifier();
        if !self.active_records.insert(record) {
            return Err(Error::InvalidFormat {
                details: format!(
                    "node record {record} is contained in its own subtree; the node records form a \
                     cycle"
                ),
            });
        }
        let result = self.node_fields(node, remaining_depth, current_depth);
        self.active_records.remove(&record);
        result
    }

    fn node_fields(
        &mut self,
        node: &NodeState<'_>,
        remaining_depth: usize,
        current_depth: usize,
    ) -> Result<NodeSpec> {
        let template = node.template()?;
        let mut spec = NodeSpec::default();
        let mut order = None;
        self.budget
            .primary_type(&mut spec, template.primary_type.clone())?;
        if template.has_mixin_types {
            self.budget
                .mixins(&mut spec, template.mixin_types.clone())?;
        }
        // Decode one property at a time so a rejected snapshot never
        // materializes the remaining property values of a wide node.
        node.visit_stored_property_records(&template, |property, record| {
            if property.name == CHILD_ORDER && remaining_depth > 0 && property.is_multiple {
                order = names_of(&node.property_from_value(property, record)?);
            } else if !property.name.starts_with(':') {
                self.property(&mut spec, node.property_from_value(property, record)?)?;
            }
            Ok(())
        })?;
        drop(template);
        check_field_depth(&spec, current_depth)?;
        if remaining_depth > 0 {
            self.children(
                node,
                &mut spec,
                order,
                (remaining_depth - 1, current_depth + 1),
            )?;
        }
        Ok(spec)
    }

    fn property(&mut self, spec: &mut NodeSpec, property: PropertyState) -> Result<()> {
        match property.name.as_str() {
            "jcr:primaryType" if !matches!(property.values, PropertyValues::Multiple(_)) => {
                self.budget
                    .primary_type(spec, names_of(&property).and_then(|mut names| names.pop()))?;
                if spec.primary_type.is_some() {
                    return Ok(());
                }
            }
            "jcr:mixinTypes" => {
                if let Some(names) = names_of(&property) {
                    return self.budget.mixins(spec, names);
                }
            }
            _ => {}
        }
        self.budget
            .add_property(spec, property.name.clone(), typed_property(property))
    }

    fn children(
        &mut self,
        node: &NodeState<'_>,
        spec: &mut NodeSpec,
        order: Option<Vec<String>>,
        (remaining_depth, current_depth): (usize, usize),
    ) -> Result<()> {
        let visible = node.children()?.filter(|entry| {
            entry.as_ref().is_ok_and(|(name, _)| !name.starts_with(':')) || entry.is_err()
        });
        if let Some(order) = order.filter(|order| !order.is_empty()) {
            // Ordering requires the names first. Charge them (and the
            // minimum bytes of their node objects) while gathering them.
            let mut entries = Vec::new();
            for entry in visible {
                let (name, child) = entry?;
                self.budget.child_entry(spec, &name, entries.len())?;
                entries.push((name, child));
            }
            let entries = ordered_children(&order, entries, |(name, _)| name);
            // Stale names do not count toward the visible line. Avoid
            // retaining a potentially large hidden list at every level.
            drop(order);
            for (name, child) in entries {
                spec.children
                    .push((name, self.node(&child, remaining_depth, current_depth)?));
            }
        } else {
            for entry in visible {
                let (name, child) = entry?;
                self.budget.child_entry(spec, &name, spec.children.len())?;
                spec.children
                    .push((name, self.node(&child, remaining_depth, current_depth)?));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::sync::Arc;

    use super::{Snapshot, node_at, node_spec};
    use crate::content::node::NodeState;
    use crate::content::property::PropertyType;
    use crate::content::provider::SegmentProvider;
    use crate::content::template::Template;
    use crate::error::Result;
    use crate::segment::identifier::SegmentIdentifier;
    use crate::segment::record::RecordIdentifier;
    use crate::segment::view::SegmentView;
    use crate::writer::content_edit::format::{parse_node_spec, print_node_spec};
    use crate::writer::content_edit::model::{BinarySource, ContentPath, TypedValue};
    use crate::writer::memory_segments::MemorySegments as MemoryStore;
    use crate::writer::record_writer::{
        ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite, RecordWriter,
        sort_properties_for_template,
    };
    use crate::writer::segment_builder::GarbageCollectionGeneration;

    fn new_writer() -> RecordWriter<MemoryStore> {
        RecordWriter::new(
            MemoryStore::default(),
            GarbageCollectionGeneration {
                generation: 1,
                full_generation: 1,
                is_compacted: false,
            },
        )
    }

    /// Counts every segment access, the unit every record read costs.
    struct CountingProvider<'inner> {
        inner: &'inner MemoryStore,
        segment_reads: Cell<usize>,
        template_reads: Cell<usize>,
    }

    impl SegmentProvider for CountingProvider<'_> {
        fn segment(&self, segment_identifier: SegmentIdentifier) -> Result<SegmentView<'_>> {
            self.segment_reads.set(self.segment_reads.get() + 1);
            self.inner.segment(segment_identifier)
        }

        fn string(&self, record_identifier: RecordIdentifier) -> Result<Arc<str>> {
            crate::content::value::read_string(self, record_identifier).map(Arc::from)
        }

        fn template(&self, record_identifier: RecordIdentifier) -> Result<Arc<Template>> {
            self.template_reads.set(self.template_reads.get() + 1);
            crate::content::template::read_template(self, record_identifier).map(Arc::new)
        }
    }

    const WIDTH: usize = 3_000;

    /// `/wide` with [`WIDTH`] children, each with a title, one with a
    /// binary and a multi-valued property; `/wide` itself has mixins.
    fn wide_store() -> (MemoryStore, RecordIdentifier) {
        let mut writer = new_writer();
        let mut children = Vec::with_capacity(WIDTH);
        for index in 0..WIDTH {
            let title = writer.write_string(&format!("title {index}")).unwrap();
            let mut properties = vec![PropertyToWrite {
                name: "jcr:title".to_owned(),
                property_type: PropertyType::String,
                values: PropertyValuesToWrite::Single(title),
            }];
            if index == 7 {
                let binary = writer.write_binary_content(b"seven").unwrap();
                let first = writer.write_string("a").unwrap();
                let second = writer.write_string("b").unwrap();
                properties.push(PropertyToWrite {
                    name: "data".to_owned(),
                    property_type: PropertyType::Binary,
                    values: PropertyValuesToWrite::Single(binary),
                });
                properties.push(PropertyToWrite {
                    name: "tags".to_owned(),
                    property_type: PropertyType::String,
                    values: PropertyValuesToWrite::Multiple(vec![first, second]),
                });
                let hidden = writer.write_string("x").unwrap();
                properties.push(PropertyToWrite {
                    name: ":hidden".to_owned(),
                    property_type: PropertyType::String,
                    values: PropertyValuesToWrite::Single(hidden),
                });
            }
            sort_properties_for_template(&mut properties);
            let node = writer
                .write_node(
                    Some("nt:unstructured"),
                    &[],
                    &ChildNodesToWrite::Zero,
                    &properties,
                )
                .unwrap();
            children.push((format!("child{index}"), node));
        }
        let wide = writer
            .write_node(
                Some("nt:unstructured"),
                &["mix:title".to_owned(), "mix:created".to_owned()],
                &ChildNodesToWrite::Many(children),
                &[],
            )
            .unwrap();
        let root = writer
            .write_node(
                Some("rep:root"),
                &[],
                &ChildNodesToWrite::One {
                    name: "wide".to_owned(),
                    node: wide,
                },
                &[],
            )
            .unwrap();
        (writer.finish().unwrap(), root)
    }

    #[test]
    fn a_lookup_costs_in_proportion_to_depth_not_width() {
        let (store, root) = wide_store();
        let counting = CountingProvider {
            inner: &store,
            segment_reads: Cell::new(0),
            template_reads: Cell::new(0),
        };
        let root = NodeState::new(&counting, root);
        let path = ContentPath::parse("/wide/child2999").unwrap();
        let node = node_at(root, &path).unwrap().expect("present");
        node_spec(&node, 0).unwrap();
        let lookup_reads = counting.segment_reads.replace(0);

        let wide = node_at(root, &ContentPath::parse("/wide").unwrap())
            .unwrap()
            .unwrap();
        wide.child_node_entries().unwrap();
        let enumeration_reads = counting.segment_reads.get();

        assert!(
            lookup_reads * 50 < enumeration_reads,
            "a lookup read {lookup_reads} times, enumerating {WIDTH} children {enumeration_reads}"
        );
        assert!(lookup_reads < 64, "lookup read {lookup_reads} times");
        assert!(
            node_at(root, &ContentPath::parse("/wide/absent").unwrap())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_read_node_prints_in_the_edit_format_and_parses_back() {
        let (store, root) = wide_store();
        let root = NodeState::new(&store, root);
        let wide = node_at(root, &ContentPath::parse("/wide").unwrap())
            .unwrap()
            .unwrap();

        let shallow = node_spec(&wide, 0).unwrap();
        assert_eq!(shallow.primary_type.as_deref(), Some("nt:unstructured"));
        assert_eq!(shallow.mixins, ["mix:title", "mix:created"]);
        assert_eq!(shallow.children, Vec::new());

        let deep = node_spec(&wide, 1).unwrap();
        assert_eq!(deep.children.len(), WIDTH);
        let seven = &deep
            .children
            .iter()
            .find(|(name, _)| name == "child7")
            .unwrap()
            .1;
        let names: Vec<&str> = seven
            .properties
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        assert!(!names.contains(&":hidden"), "{names:?}");
        let data = &seven
            .properties
            .iter()
            .find(|(name, _)| name == "data")
            .unwrap()
            .1;
        assert!(matches!(
            data.values(),
            [TypedValue::Binary(BinarySource::Preserved {
                length: 5,
                ..
            })]
        ));

        let printed = print_node_spec(&deep);
        assert_eq!(parse_node_spec(&printed).unwrap(), deep);
    }

    #[test]
    fn snapshot_reapplies_visible_children_in_declared_order() {
        use crate::writer::content_edit::fixture::{Node, apply, node, standard_types, store};

        let leaf = || Node::typed("nt:unstructured");
        let parent = leaf()
            .names(":childOrder", &["z", ":hidden", "missing", "a", "z"])
            .child("a", leaf().string("label", "first"))
            .child("z", leaf().string("label", "last"))
            .child(":hidden", leaf())
            .child("unlisted", leaf());
        let (mut segments, head) = store(&standard_types(), vec![("source", parent)]);
        let source = node(&segments, head, "/source").unwrap();
        let snapshot = node_spec(&source, 1).unwrap();
        assert_eq!(
            snapshot
                .children
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>(),
            ["z", "a", "unlisted"]
        );
        let json = print_node_spec(&snapshot);
        let edit = format!(r#"{{"op":"add-node","path":"/clone",{}"#, &json[1..]);
        let written = apply(&mut segments, head, &[&edit]).unwrap().unwrap();
        let clone = node(&segments, written.head, "/clone").unwrap();
        let order = clone.property(":childOrder").unwrap().unwrap();
        assert_eq!(super::names_of(&order).unwrap(), ["z", "a", "unlisted"]);
        assert_eq!(node_spec(&clone, 1).unwrap(), snapshot);
    }

    #[test]
    fn snapshot_encoded_budget_accepts_exactly_its_limit() {
        use crate::writer::content_edit::fixture::{Node, node, standard_types, store};

        let parent = Node::typed("nt:unstructured")
            .names(":childOrder", &["z", "a"])
            .mixin("mix:title")
            .multiple("numbers", PropertyType::Long, &["1", "-2"])
            .external("data", &["blob\u{202e}"], true)
            .string("title", "é\n\u{202e}\u{0080}\\\"")
            .child("a", Node::typed("nt:unstructured").string("label", "a"))
            .child("z", Node::typed("nt:unstructured").string("label", "z"))
            .child(":hidden", Node::typed("nt:unstructured"));
        let (segments, head) = store(&standard_types(), vec![("source", parent)]);
        let source = node(&segments, head, "/source").unwrap();
        let expected = node_spec(&source, 1).unwrap();
        let encoded = print_node_spec(&expected);
        assert_eq!(
            Snapshot::new(encoded.len()).read(&source, 1).unwrap(),
            expected
        );
        let error = Snapshot::new(encoded.len() - 1)
            .read(&source, 1)
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("snapshot exceeds the edit format limit")
        );
    }

    #[test]
    fn snapshot_property_accepts_the_encoded_line_limit_and_refuses_one_byte_more() {
        use super::{MAXIMUM_LINE_BYTES, print_snapshot_property};
        use crate::content::node::{PropertyState, PropertyValues};
        use crate::content::property::PropertyValue;

        let property = |text: String| PropertyState {
            name: "title".into(),
            property_type: PropertyType::String,
            values: PropertyValues::Single(PropertyValue::String(text)),
        };
        let overhead = print_snapshot_property(property(String::new()))
            .unwrap()
            .len();
        let available = MAXIMUM_LINE_BYTES - overhead;
        let text = || {
            // A NUL encodes as six bytes, so the raw value is far smaller
            // than the line it produces. Fill the remainder with ASCII.
            let mut text = "\0".repeat(available / 6);
            text.push_str(&"x".repeat(available % 6));
            text
        };
        assert_eq!(
            print_snapshot_property(property(text())).unwrap().len(),
            MAXIMUM_LINE_BYTES
        );
        let mut too_long = text();
        too_long.push('x');
        let error = print_snapshot_property(property(too_long)).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("snapshot exceeds the edit format limit")
        );
    }

    #[test]
    fn oversized_shared_child_snapshot_stops_reading_child_payloads_early() {
        let mut writer = new_writer();
        let value = writer.write_string(&"x".repeat(64 * 1024)).unwrap();
        let child = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::Zero,
                &[PropertyToWrite {
                    name: "value".to_owned(),
                    property_type: PropertyType::String,
                    values: PropertyValuesToWrite::Single(value),
                }],
            )
            .unwrap();
        let parent = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::Many(
                    (0..4096)
                        .map(|index| (format!("child{index}"), child))
                        .collect(),
                ),
                &[],
            )
            .unwrap();
        let store = writer.finish().unwrap();
        let counting = CountingProvider {
            inner: &store,
            segment_reads: Cell::new(0),
            template_reads: Cell::new(0),
        };
        let parent = NodeState::new(&counting, parent);
        let error = node_spec(&parent, 1).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("snapshot exceeds the edit format limit")
        );
        let templates = counting.template_reads.get();
        assert!(
            templates < 1100,
            "decoded {templates} templates before refusal"
        );
    }

    #[test]
    fn snapshots_respect_the_edit_parsers_actual_nesting_limit() {
        // Exercise both recursive readers on a stack sized for debug builds.
        std::thread::Builder::new()
            .stack_size(16 << 20)
            .spawn(|| {
                let mut writer = new_writer();
                let binary = writer.write_binary_content(b"data").unwrap();
                let mut child = writer
                    .write_node(
                        Some("nt:unstructured"),
                        &[],
                        &ChildNodesToWrite::Zero,
                        &[PropertyToWrite {
                            name: "files".into(),
                            property_type: PropertyType::Binary,
                            values: PropertyValuesToWrite::Multiple(vec![binary]),
                        }],
                    )
                    .unwrap();
                let mut chain = vec![child];
                for _ in 0..130 {
                    child = writer
                        .write_node(
                            Some("nt:unstructured"),
                            &[],
                            &ChildNodesToWrite::One {
                                name: "x".into(),
                                node: child,
                            },
                            &[],
                        )
                        .unwrap();
                    chain.push(child);
                }
                let store = writer.finish().unwrap();
                let read = |height, depth| node_spec(&NodeState::new(&store, chain[height]), depth);
                for (height, depth) in [(125, usize::MAX), (130, 127)] {
                    let snapshot = read(height, depth).unwrap();
                    assert_eq!(
                        parse_node_spec(&print_node_spec(&snapshot)).unwrap(),
                        snapshot
                    );
                }
                for (height, depth) in [(126, usize::MAX), (130, 128)] {
                    let error = read(height, depth).unwrap_err();
                    assert!(error.to_string().contains("Reduce --depth"));
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn cyclic_node_spec_returns_error_instead_of_stack_overflow() {
        use crate::content::provider::tests::MemorySegmentProvider;
        use crate::content::template::tests::{TemplateArity, template_record};
        use crate::segment::parsed_segment::tests::{
            data_segment_identifier, synthetic_data_segment,
        };
        let identifier_bytes = |record_number: u32| {
            let mut bytes = [0u8; 6];
            bytes[2..6].copy_from_slice(&record_number.to_be_bytes());
            bytes
        };
        let segment = data_segment_identifier(1);
        let mut child_name = vec![4u8];
        child_name.extend_from_slice(b"self");
        let mut node = Vec::new();
        node.extend_from_slice(&identifier_bytes(30)); // stable identifier
        node.extend_from_slice(&identifier_bytes(21)); // template
        node.extend_from_slice(&identifier_bytes(30)); // child: itself
        let mut provider = MemorySegmentProvider::default();
        provider.insert(
            segment,
            synthetic_data_segment(
                &[],
                &[
                    (1, 4, child_name),
                    (
                        21,
                        6,
                        template_record(None, &[], &TemplateArity::One(1), None, &[]),
                    ),
                    (30, 7, node),
                ],
            ),
        );
        let root = NodeState::new(&provider, RecordIdentifier::new(segment, 30));
        let error = node_spec(&root, 1000).expect_err("cyclic node_spec must fail");
        assert!(
            matches!(error, crate::Error::InvalidFormat { .. })
                && error.to_string().contains("cycle"),
            "unexpected error: {error}"
        );
    }
}
