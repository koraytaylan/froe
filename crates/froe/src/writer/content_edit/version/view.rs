//! Reading nodes the way the version code does (`write-versioning.md`
//! §1.1, §1.3): through the overlay a hook writes into, so each step sees
//! what the steps before it wrote, as Oak's hooks see their builder.

use crate::content::node::NodeState;
use crate::content::provider::SegmentProvider;
use crate::error::Result;
use crate::writer::content_edit::model::{ContentPath, OnParentVersion, TypedProperty, TypedValue};
use crate::writer::content_edit::node_types::NodeTypeRegistry;
use crate::writer::content_edit::problem::EditResult;
use crate::writer::content_edit::snapshot::typed_property;
use crate::writer::content_edit::tree::internal::property_names_of;
use crate::writer::content_edit::tree::{
    EditTree, EditedChild, NodeView, edited_property, mixins_of, present_child_names,
    primary_type_of,
};

use super::opv::EffectiveTypes;
use super::{CheckedIn, IS_CHECKED_OUT, single_text};

/// The primary type and mixins of a viewed node.
pub(crate) fn types_of(
    provider: &dyn SegmentProvider,
    view: &NodeView<'_, '_>,
) -> Result<(Option<String>, Vec<String>)> {
    match view {
        NodeView::Edited(node) => {
            Ok((primary_type_of(provider, node)?, mixins_of(provider, node)?))
        }
        NodeView::Stored(node) => {
            let template = node.template()?;
            Ok((template.primary_type.clone(), template.mixin_types.clone()))
        }
    }
}

/// One property of a viewed node, `jcr:primaryType` and `jcr:mixinTypes`
/// included.
pub(crate) fn property_of(
    provider: &dyn SegmentProvider,
    view: &NodeView<'_, '_>,
    name: &str,
) -> Result<Option<TypedProperty>> {
    match view {
        NodeView::Edited(node) => edited_property(provider, node, name),
        NodeView::Stored(node) => Ok(node.property(name)?.map(typed_property)),
    }
}

/// Every property of a viewed node — `jcr:primaryType` and
/// `jcr:mixinTypes` first, hidden ones included — in stored order.
pub(crate) fn properties_of(
    provider: &dyn SegmentProvider,
    view: &NodeView<'_, '_>,
) -> Result<Vec<(String, TypedProperty)>> {
    match view {
        NodeView::Stored(node) => Ok(node
            .properties()?
            .into_iter()
            .map(|property| (property.name.clone(), typed_property(property)))
            .collect()),
        NodeView::Edited(node) => {
            let mut properties = Vec::new();
            for name in ["jcr:primaryType", "jcr:mixinTypes"] {
                if let Some(property) = edited_property(provider, node, name)? {
                    properties.push((name.to_owned(), property));
                }
            }
            for name in property_names_of(provider, node)? {
                if let Some(property) = edited_property(provider, node, &name)? {
                    properties.push((name, property));
                }
            }
            Ok(properties)
        }
    }
}

/// The children of a viewed node, hidden ones included: the base's in
/// stored order, then the ones the overlay added.
pub(crate) fn children_of<'tree, 'provider>(
    provider: &'provider dyn SegmentProvider,
    view: &NodeView<'tree, 'provider>,
) -> Result<Vec<(String, NodeView<'tree, 'provider>)>> {
    match view {
        NodeView::Stored(node) => Ok(node
            .child_node_entries()?
            .into_iter()
            .map(|(name, child)| (name, NodeView::Stored(child)))
            .collect()),
        NodeView::Edited(node) => {
            let mut children = Vec::new();
            for name in present_child_names(provider, node)? {
                let child = match node.children.get(&name) {
                    Some(EditedChild::Present(child)) => NodeView::Edited(child),
                    Some(EditedChild::Removed) => continue,
                    None => match node.base {
                        Some(base) => match NodeState::new(provider, base).child_node(&name)? {
                            Some(child) => NodeView::Stored(child),
                            None => continue,
                        },
                        None => continue,
                    },
                };
                children.push((name, child));
            }
            Ok(children)
        }
    }
}

/// §1.1: a node is versionable when it has `jcr:isCheckedOut` and its
/// primary type or a mixin is, or has as a supertype, `mix:versionable`.
pub(crate) fn is_versionable(
    registry: &NodeTypeRegistry<'_>,
    primary: Option<&str>,
    mixins: &[String],
    has_checked_out: bool,
) -> Result<bool> {
    if !has_checked_out {
        return Ok(false);
    }
    for type_name in primary.into_iter().chain(mixins.iter().map(String::as_str)) {
        if type_name == "mix:versionable" {
            return Ok(true);
        }
        if let Some(node_type) = registry.get(type_name)?
            && node_type.is_node_type("mix:versionable")
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// [`is_versionable`] for a stored node.
pub(crate) fn is_versionable_state(
    registry: &NodeTypeRegistry<'_>,
    node: &NodeState<'_>,
) -> Result<bool> {
    let template = node.template()?;
    is_versionable(
        registry,
        template.primary_type.as_deref(),
        &template.mixin_types,
        node.property(IS_CHECKED_OUT)?.is_some(),
    )
}

/// [`is_versionable`] for a viewed node.
pub(crate) fn is_versionable_view(
    registry: &NodeTypeRegistry<'_>,
    provider: &dyn SegmentProvider,
    view: &NodeView<'_, '_>,
) -> Result<bool> {
    let (primary, mixins) = types_of(provider, view)?;
    let has_checked_out = property_of(provider, view, IS_CHECKED_OUT)?.is_some();
    is_versionable(registry, primary.as_deref(), &mixins, has_checked_out)
}

/// `getValue(Type.BOOLEAN)` of a single value, as Java converts it.
pub(crate) fn boolean_value(property: &TypedProperty) -> bool {
    match property.values() {
        [TypedValue::Boolean(value)] => *value,
        [other] => single_text(&TypedProperty::single(other.clone()))
            .is_some_and(|text| text.eq_ignore_ascii_case("true")),
        _ => false,
    }
}

/// A stored node's `jcr:uuid` as `getValue(STRING)` reads it.
pub(crate) fn identifier_of_state(node: &NodeState<'_>) -> Result<Option<String>> {
    Ok(node
        .property("jcr:uuid")?
        .map(typed_property)
        .and_then(|property| single_text(&property)))
}

/// `ReadOnlyVersionManager.isCheckedOut` on the session's transient
/// state (§1.3), from `path` up: `None` when checked out, else the
/// checked-in versionable node the walk stopped at. A node `policy`
/// already recorded counts as checked out.
pub(crate) fn session_checked_in(
    tree: &EditTree<'_>,
    registry: &NodeTypeRegistry<'_>,
    path: &ContentPath,
    assumed_checked_out: &dyn Fn(&ContentPath) -> bool,
) -> EditResult<Option<CheckedIn>> {
    let provider = tree.provider();
    let mut current = Some(path.clone());
    while let Some(path) = current {
        if let Some(view) = tree.view(&path)?
            && let Some(flag) = property_of(provider, &view, IS_CHECKED_OUT)?
            && is_versionable_view(registry, provider, &view)?
        {
            if boolean_value(&flag) || assumed_checked_out(&path) {
                return Ok(None);
            }
            let identifier = property_of(provider, &view, "jcr:uuid")?
                .and_then(|property| single_text(&property));
            return Ok(Some(CheckedIn { path, identifier }));
        }
        current = path.parent();
    }
    Ok(None)
}

/// The path the `uuid` index lists for `identifier` in the state rooted
/// at `root` — `IdentifierManager.getPath` — or `None` when the store has
/// no such index or no such entry.
pub(crate) fn path_of_identifier(
    root: NodeState<'_>,
    identifier: &str,
) -> Result<Option<ContentPath>> {
    let mut node = Some(root);
    for segment in ["oak:index", "uuid", ":index", identifier] {
        node = match node {
            Some(node) => node.child_node(segment)?,
            None => return Ok(None),
        };
    }
    let Some(entry) = node
        .map(|node| node.property("entry"))
        .transpose()?
        .flatten()
    else {
        return Ok(None);
    };
    let entry = typed_property(entry);
    Ok(entry
        .values()
        .first()
        .map(super::value_text)
        .and_then(|text| ContentPath::parse(&text).ok()))
}

/// The session rule (§5.2, `NodeImpl`/`PropertyImpl` preconditions): a
/// `set` or `remove-property` of `property` (name and multiplicity) whose
/// action is not `IGNORE`, or a `set-mixins` (`None`), on the node at
/// `path` needs `internalIsCheckedOut` — the session walk, with the
/// node's own `IGNORE` definition exempting it. The checked-in node that
/// refuses it, if any.
pub(crate) fn session_rule(
    tree: &EditTree<'_>,
    registry: &NodeTypeRegistry<'_>,
    path: &ContentPath,
    property: Option<(&str, bool)>,
    assumed_checked_out: &dyn Fn(&ContentPath) -> bool,
) -> EditResult<Option<CheckedIn>> {
    let provider = tree.provider();
    let Some(checked_in) = session_checked_in(tree, registry, path, assumed_checked_out)? else {
        return Ok(None);
    };
    let Some(view) = tree.view(path)? else {
        return Ok(None);
    };
    let (primary, mixins) = types_of(provider, &view)?;
    let own = EffectiveTypes::of(registry, primary.as_deref(), &mixins)?;
    if let Some((name, multiple)) = property
        && own.property_action(path.as_str(), name, multiple)? == Some(OnParentVersion::Ignore)
    {
        return Ok(None);
    }
    if let (Some(parent), Some(name)) = (path.parent(), path.name())
        && let Some(parent_view) = tree.view(&parent)?
    {
        let (parent_primary, parent_mixins) = types_of(provider, &parent_view)?;
        let parent_types = EffectiveTypes::of(registry, parent_primary.as_deref(), &parent_mixins)?;
        if parent_types.child_action(parent.as_str(), name, &own.names())?
            == Some(OnParentVersion::Ignore)
        {
            return Ok(None);
        }
    }
    Ok(Some(checked_in))
}
