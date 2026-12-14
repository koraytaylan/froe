//! An in-memory node: what the registries' builders hold while a
//! registration call or a commit hook rewrites them, and how the result is
//! laid over the edit overlay.
//!
//! A [`MemoryNode`] carries `jcr:primaryType` and `jcr:mixinTypes` among
//! its properties, as Oak's node states do. Children are unordered, as the
//! registry nodes are (none of them is orderable); where Oak iterates a
//! child map, the caller reads the order from the stored record.

use std::collections::{BTreeMap, HashSet};

use crate::content::node::NodeState;
use crate::content::property::PropertyType;
use crate::content::provider::SegmentProvider;
use crate::error::{Error, Result};
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::model::{TypedProperty, TypedValue};
use crate::writer::content_edit::snapshot::typed_property;
use crate::writer::content_edit::tree::internal::property_names_of;
use crate::writer::content_edit::tree::{
    EditedChild, EditedNode, detach_child, present_child_names, set_mixin_property,
    set_primary_type_of, set_property,
};

/// A node held in memory.
#[derive(Clone, PartialEq, Debug, Default)]
pub(super) struct MemoryNode {
    pub(super) properties: BTreeMap<String, TypedProperty>,
    pub(super) children: BTreeMap<String, MemoryNode>,
}

const MAX_MEMORY_NODE_DEPTH: usize = 256;
const MAX_MEMORY_NODE_VISITS: usize = 1_000_000;

impl MemoryNode {
    /// A node with only a primary type.
    pub(super) fn typed(primary_type: &str) -> Self {
        let mut node = Self::default();
        node.set_name("jcr:primaryType", primary_type);
        node
    }

    /// Reads a stored node and its whole subtree.
    pub(super) fn read(node: &NodeState<'_>) -> Result<Self> {
        let mut active_records = HashSet::new();
        let mut visits = 0;
        Self::read_bounded(node, &mut active_records, 0, &mut visits)
    }

    fn read_bounded(
        node: &NodeState<'_>,
        active_records: &mut HashSet<RecordIdentifier>,
        depth: usize,
        visits: &mut usize,
    ) -> Result<Self> {
        if depth >= MAX_MEMORY_NODE_DEPTH {
            return Err(Error::InvalidFormat {
                details: format!(
                    "memory node read exceeds maximum depth of {MAX_MEMORY_NODE_DEPTH}"
                ),
            });
        }
        *visits += 1;
        if *visits > MAX_MEMORY_NODE_VISITS {
            return Err(Error::InvalidFormat {
                details: format!("memory node read exceeds {MAX_MEMORY_NODE_VISITS} nodes"),
            });
        }
        let record = node.record_identifier();
        if !active_records.insert(record) {
            return Err(Error::InvalidFormat {
                details: format!(
                    "node record {record} is contained in its own subtree; the node records form \
                     a cycle"
                ),
            });
        }
        let result = (|| {
            let mut properties = BTreeMap::new();
            for property in node.properties()? {
                properties.insert(property.name.clone(), typed_property(property));
            }
            let mut children = BTreeMap::new();
            for (name, child) in node.child_node_entries()? {
                children.insert(
                    name,
                    Self::read_bounded(&child, active_records, depth + 1, visits)?,
                );
            }
            Ok(Self {
                properties,
                children,
            })
        })();
        active_records.remove(&record);
        result
    }

    pub(super) fn property(&self, name: &str) -> Option<&TypedProperty> {
        self.properties.get(name)
    }

    pub(super) fn has_property(&self, name: &str) -> bool {
        self.properties.contains_key(name)
    }

    pub(super) fn set(&mut self, name: &str, property: TypedProperty) {
        self.properties.insert(name.to_owned(), property);
    }

    pub(super) fn remove(&mut self, name: &str) {
        self.properties.remove(name);
    }

    pub(super) fn set_name(&mut self, name: &str, value: &str) {
        self.set(
            name,
            TypedProperty::single(TypedValue::Name(value.to_owned())),
        );
    }

    pub(super) fn set_boolean(&mut self, name: &str, value: bool) {
        self.set(name, TypedProperty::single(TypedValue::Boolean(value)));
    }

    pub(super) fn set_string(&mut self, name: &str, value: &str) {
        self.set(
            name,
            TypedProperty::single(TypedValue::String(value.to_owned())),
        );
    }

    /// Sets a `NAMES` property.
    pub(super) fn set_names(&mut self, name: &str, values: Vec<String>) {
        self.set(name, names(values));
    }

    /// `NodeBuilder.getBoolean`: a single `BOOLEAN` that is `true`.
    pub(super) fn boolean(&self, name: &str) -> bool {
        matches!(
            self.property(name)
                .map(|property| (property.is_multiple(), property.values())),
            Some((false, [TypedValue::Boolean(true)]))
        )
    }

    /// `NodeBuilder.getString`: a single `STRING`'s text.
    pub(super) fn string(&self, name: &str) -> Option<&str> {
        match self
            .property(name)
            .map(|property| (property.is_multiple(), property.values()))
        {
            Some((false, [TypedValue::String(text)])) => Some(text),
            _ => None,
        }
    }

    /// `NodeBuilder.getName`: a single `NAME`'s text.
    pub(super) fn name(&self, name: &str) -> Option<&str> {
        match self
            .property(name)
            .map(|property| (property.is_multiple(), property.values()))
        {
            Some((false, [TypedValue::Name(text)])) => Some(text),
            _ => None,
        }
    }

    /// `NodeBuilder.getNames`: a `NAMES` property's values, empty for any
    /// other property or none.
    pub(super) fn names(&self, name: &str) -> Vec<String> {
        match self.property(name) {
            Some(property)
                if property.is_multiple() && property.property_type() == PropertyType::Name =>
            {
                property
                    .values()
                    .iter()
                    .filter_map(|value| match value {
                        TypedValue::Name(text) => Some(text.clone()),
                        _ => None,
                    })
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    /// `addNameToList`: appends `value` to the `NAMES` list `name` unless
    /// present, creating the list when absent.
    pub(super) fn add_name_to_list(&mut self, name: &str, value: &str) {
        let mut values = self.names(name);
        if !values.iter().any(|existing| existing == value) {
            values.push(value.to_owned());
        }
        self.set_names(name, values);
    }

    pub(super) fn primary_type(&self) -> Option<&str> {
        self.name("jcr:primaryType")
    }

    /// The child `name`, created (empty) when absent, as
    /// `NodeBuilder.child` does.
    pub(super) fn child(&mut self, name: &str) -> &mut MemoryNode {
        self.children.entry(name.to_owned()).or_default()
    }
}

/// A multi-valued `NAME` property.
pub(super) fn names(values: Vec<String>) -> TypedProperty {
    crate::writer::content_edit::tree::names_property(values)
}

/// A multi-valued property of `property_type` (`STRINGS`, `LONGS`, …).
pub(super) fn multiple(property_type: PropertyType, values: Vec<TypedValue>) -> TypedProperty {
    TypedProperty::multiple(property_type, values)
        .unwrap_or_else(|_| unreachable!("every value carries the property's type"))
}

/// Lays `target` over the overlay node `node`, recording only what
/// differs from what `node` already holds: properties set or removed,
/// children added, removed or rewritten, recursively.
pub(super) fn lay_over(
    provider: &dyn SegmentProvider,
    node: &mut EditedNode,
    target: &MemoryNode,
) -> Result<()> {
    if let Some(primary) = target.primary_type() {
        set_primary_type_of(provider, node, primary)?;
    }
    let mixins = target
        .property("jcr:mixinTypes")
        .map(|property| property.values().iter().map(name_text).collect());
    set_mixin_property(provider, node, mixins)?;
    for name in property_names_of(provider, node)? {
        if !target.properties.contains_key(&name) {
            set_property(provider, node, &name, None)?;
        }
    }
    for (name, property) in &target.properties {
        if name != "jcr:primaryType" && name != "jcr:mixinTypes" {
            set_property(provider, node, name, Some(property.clone()))?;
        }
    }
    for name in present_child_names(provider, node)? {
        if !target.children.contains_key(&name) {
            detach_child(provider, node, &name)?;
        }
    }
    for (name, child_target) in &target.children {
        let child = child_entry(provider, node, name)?;
        lay_over(provider, child, child_target)?;
    }
    Ok(())
}

fn name_text(value: &TypedValue) -> String {
    match value {
        TypedValue::Name(text) => text.clone(),
        _ => String::new(),
    }
}

/// The overlay child `name` of `node`: the present one, entered into the
/// overlay, or a new empty one.
fn child_entry<'node>(
    provider: &dyn SegmentProvider,
    node: &'node mut EditedNode,
    name: &str,
) -> Result<&'node mut EditedNode> {
    if !matches!(node.children.get(name), Some(EditedChild::Present(_))) {
        let stored = match (node.children.get(name), node.base) {
            (None, Some(base)) => NodeState::new(provider, base)
                .child_node(name)?
                .map(|child| EditedNode::stored(child.record_identifier())),
            _ => None,
        };
        let child = stored.unwrap_or_else(|| EditedNode {
            placed: true,
            ..EditedNode::default()
        });
        node.children
            .insert(name.to_owned(), EditedChild::Present(Box::new(child)));
    }
    match node.children.get_mut(name) {
        Some(EditedChild::Present(child)) => Ok(child),
        _ => unreachable!("the child was just made present"),
    }
}
