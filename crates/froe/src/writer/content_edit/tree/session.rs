//! What the JCR session layer does around an edit before the commit hooks
//! see it (specification §5.4, §5.6.1, §5.7): `TreeUtil.addChild` with its
//! orderable flag and autocreated items, `TreeUtil.addMixin` with its
//! implied-mixin rule, `NodeDelegate.setMixins`, and the `:childOrder`
//! updates of `AbstractMutableTree`.
//!
//! Autocreation is reproduced only where its value is determined: a fresh
//! `jcr:uuid` (random in Oak too) and a definition's `jcr:defaultValues`.
//! A missing time- or user-valued item, or an autocreated child node, is
//! refused (`R-copy`, §5.6.3): froe has no session user and does not invent
//! a timestamp. An item the operation itself supplies is not missing — Oak
//! would autocreate it and then overwrite it.

use std::fmt::Write as _;

use crate::content::node::PropertyValues;
use crate::content::provider::SegmentProvider;
use crate::error::Result;
use crate::writer::content_edit::model::{ContentPath, NodeSpec, TypedProperty, TypedValue};
use crate::writer::content_edit::node_types::{NodeType, NodeTypeRegistry};
use crate::writer::content_edit::problem::{EditError, EditProblem, EditResult};
use crate::writer::content_edit::snapshot::typed_property;

use super::{
    CHILD_ORDER, EditTree, EditedChild, EditedNode, child_names_of, edited_property, mixins_of,
    names_property, primary_type_of, set_mixins_of, set_property,
};

/// A fresh random identifier, as `UUIDUtils.generateUUID` makes one: a
/// version 4 UUID from the operating system's entropy.
pub(crate) fn fresh_uuid() -> Result<String> {
    let mut bytes = [0u8; 16];
    crate::writer::identifier_generator::random_bytes(&mut bytes)?;
    bytes[6] = (bytes[6] & 0x0F) | 0x40;
    bytes[8] = (bytes[8] & 0x3F) | 0x80;
    let hex = bytes
        .iter()
        .fold(String::with_capacity(32), |mut hex, byte| {
            // Writing to a `String` cannot fail.
            let _ = write!(hex, "{byte:02x}");
            hex
        });
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    ))
}

/// The node's `:childOrder`, when it has one. Oak reads it as strict
/// `NAMES`; one stored as anything else is refused rather than guessed at.
pub(crate) fn child_order(
    provider: &dyn SegmentProvider,
    node: &EditedNode,
    path: &ContentPath,
) -> EditResult<Option<Vec<String>>> {
    let Some(order) = edited_property(provider, node, CHILD_ORDER)? else {
        return Ok(None);
    };
    if !order.is_multiple() || order.property_type() != crate::content::property::PropertyType::Name
    {
        return Err(EditError::rule(
            "R-child-order",
            path.as_str(),
            ":childOrder is not a multi-valued NAME property",
        ));
    }
    Ok(Some(
        order
            .values()
            .iter()
            .map(|value| match value {
                TypedValue::Name(name) => name.clone(),
                _ => unreachable!("a NAME property holds NAME values"),
            })
            .collect(),
    ))
}

fn set_child_order(
    provider: &dyn SegmentProvider,
    node: &mut EditedNode,
    names: Vec<String>,
) -> Result<()> {
    set_property(provider, node, CHILD_ORDER, Some(names_property(names)))?;
    Ok(())
}

/// `AbstractMutableTree.remove`: a parent with `:childOrder` loses the
/// name, order otherwise kept.
pub(crate) fn remove_from_child_order(
    provider: &dyn SegmentProvider,
    parent: &mut EditedNode,
    name: &str,
) -> EditResult<()> {
    if let Some(order) = child_order(provider, parent, &ContentPath::root())? {
        let order = order.into_iter().filter(|listed| listed != name).collect();
        set_child_order(provider, parent, order)?;
    }
    Ok(())
}

/// `AbstractMutableTree.addChild`: a parent with `:childOrder` gets the
/// name moved to the end.
pub(crate) fn append_to_child_order(
    provider: &dyn SegmentProvider,
    parent: &mut EditedNode,
    name: &str,
) -> EditResult<()> {
    if let Some(order) = child_order(provider, parent, &ContentPath::root())? {
        let mut order: Vec<String> = order.into_iter().filter(|listed| listed != name).collect();
        order.push(name.to_owned());
        set_child_order(provider, parent, order)?;
    }
    Ok(())
}

/// `getChildNames()` of a node with `:childOrder`: the listed names still
/// present, in list order, then the unlisted children in the builder's
/// order. That order is not pinned (open question 2), so more than one
/// unlisted child is refused.
pub(crate) fn ordered_child_names(
    provider: &dyn SegmentProvider,
    node: &EditedNode,
    order: &[String],
    path: &ContentPath,
) -> EditResult<Vec<String>> {
    let present = child_names_of(provider, node)?;
    let mut names: Vec<String> = order
        .iter()
        .filter(|listed| present.contains(listed))
        .cloned()
        .collect();
    let unlisted: Vec<&String> = present
        .iter()
        .filter(|name| !order.contains(name))
        .collect();
    if unlisted.len() > 1 {
        return Err(EditError::rule(
            "R-child-order",
            path.as_str(),
            format!(
                ":childOrder omits {} children; the order Oak would rebuild it in is not pinned",
                unlisted.len()
            ),
        ));
    }
    names.extend(unlisted.into_iter().cloned());
    Ok(names)
}

/// `updateChildOrder(false)`: a node with `:childOrder` gets it rebuilt
/// from `getChildNames()`.
pub(crate) fn rebuild_child_order(
    provider: &dyn SegmentProvider,
    node: &mut EditedNode,
    path: &ContentPath,
) -> EditResult<()> {
    if let Some(order) = child_order(provider, node, path)? {
        let names = ordered_child_names(provider, node, &order, path)?;
        set_child_order(provider, node, names)?;
    }
    Ok(())
}

/// A registered, concrete primary type, as `TreeUtil.addChild` requires.
pub(crate) fn primary_type<'provider>(
    registry: &NodeTypeRegistry<'provider>,
    path: &ContentPath,
    name: Option<&str>,
) -> EditResult<std::rc::Rc<NodeType<'provider>>> {
    let Some(name) = name else {
        return Err(EditError::rule(
            "R-no-primary",
            path.as_str(),
            "a node without a primary type",
        ));
    };
    let invalid = |reason| {
        EditError::refused(EditProblem::InvalidNodeType {
            path: path.as_str().to_owned(),
            name: name.to_owned(),
            reason,
        })
    };
    let node_type = registry
        .get(name)?
        .ok_or_else(|| invalid("does not exist"))?;
    if node_type.is_abstract {
        return Err(invalid("is abstract"));
    }
    if node_type.is_mixin {
        return Err(invalid("is a mixin, not a primary type"));
    }
    Ok(node_type)
}

/// What an operation supplies itself, which autocreation must not refuse.
pub(crate) struct Supplied<'spec> {
    pub(crate) properties: Vec<&'spec str>,
}

impl Supplied<'_> {
    pub(crate) fn none() -> Self {
        Supplied {
            properties: Vec::new(),
        }
    }
}

/// `TreeUtil.autoCreateItems` for one type on `node`.
pub(crate) fn autocreate(
    provider: &dyn SegmentProvider,
    node: &mut EditedNode,
    node_type: &NodeType<'_>,
    path: &ContentPath,
    supplied: &Supplied<'_>,
) -> EditResult<()> {
    for (name, definitions) in node_type.all_named_property_definitions()? {
        if name == "jcr:primaryType" || name == "jcr:mixinTypes" {
            continue;
        }
        let Some(definition) = definitions.iter().find(|definition| definition.autocreated) else {
            continue;
        };
        if edited_property(provider, node, &name)?.is_some() {
            continue;
        }
        if supplied.properties.contains(&name.as_str()) {
            continue;
        }
        let value = match name.as_str() {
            "jcr:uuid" => Some(TypedProperty::single(TypedValue::String(fresh_uuid()?))),
            "jcr:created" | "jcr:lastModified" | "jcr:createdBy" | "jcr:lastModifiedBy" => None,
            _ => match &definition.default_values {
                Some(defaults) if definition.multiple => Some(typed_property(defaults.clone())),
                Some(defaults) => match &defaults.values {
                    PropertyValues::Single(_) => Some(typed_property(defaults.clone())),
                    PropertyValues::Multiple(values) => values.first().map(|first| {
                        typed_property(crate::content::node::PropertyState {
                            name: name.clone(),
                            property_type: defaults.property_type,
                            values: PropertyValues::Single(first.clone()),
                        })
                    }),
                },
                None => None,
            },
        };
        let Some(value) = value else {
            return Err(EditError::rule(
                "R-copy",
                path.as_str(),
                format!(
                    "{} would autocreate {name}, whose value froe cannot determine; \
                     supply it in the operation",
                    node_type.name
                ),
            ));
        };
        set_property(provider, node, &name, Some(value))?;
    }
    for (name, definitions) in node_type.all_named_child_definitions()? {
        if definitions.iter().any(|definition| definition.autocreated)
            && !child_names_of(provider, node)?.contains(&name)
        {
            return Err(EditError::rule(
                "R-copy",
                path.as_str(),
                format!(
                    "{} would autocreate child node {name}, which froe does not do",
                    node_type.name
                ),
            ));
        }
    }
    Ok(())
}

/// `TreeUtil.addMixin`: validates the mixin, skips one already implied by
/// the primary type or an existing mixin, appends it and autocreates its
/// items.
pub(crate) fn add_mixin(
    provider: &dyn SegmentProvider,
    registry: &NodeTypeRegistry<'_>,
    node: &mut EditedNode,
    path: &ContentPath,
    mixin: &str,
    supplied: &Supplied<'_>,
) -> EditResult<()> {
    let invalid = |reason| {
        EditError::refused(EditProblem::InvalidNodeType {
            path: path.as_str().to_owned(),
            name: mixin.to_owned(),
            reason,
        })
    };
    let node_type = registry
        .get(mixin)?
        .ok_or_else(|| invalid("does not exist"))?;
    if node_type.is_abstract {
        return Err(invalid("is abstract"));
    }
    if !node_type.is_mixin {
        return Err(invalid("is not a mixin"));
    }
    if let Some(primary) = primary_type_of(provider, node)?
        && node_type.primary_subtypes.contains(&primary)
    {
        return Ok(());
    }
    let mut mixins = mixins_of(provider, node)?;
    if mixins
        .iter()
        .any(|existing| existing == mixin || node_type.mixin_subtypes.contains(existing))
    {
        return Ok(());
    }
    mixins.push(mixin.to_owned());
    set_mixins_of(provider, node, mixins)?;
    autocreate(provider, node, &node_type, path, supplied)
}

/// `TreeUtil.addChild` for a node `spec` describes, then its mixins,
/// properties and children as successive `addMixin`, `setProperty` and
/// `addNode` calls would leave them.
pub(crate) fn build_added_node(
    provider: &dyn SegmentProvider,
    registry: &NodeTypeRegistry<'_>,
    path: &ContentPath,
    spec: &NodeSpec,
) -> EditResult<EditedNode> {
    let node_type = primary_type(registry, path, spec.primary_type.as_deref())?;
    let mut node = EditedNode {
        placed: true,
        added_primary_type: spec.primary_type.clone(),
        ..EditedNode::default()
    };
    if node_type.orderable {
        set_child_order(provider, &mut node, Vec::new())?;
    }
    let supplied = Supplied {
        properties: spec
            .properties
            .iter()
            .map(|(name, _)| name.as_str())
            .collect(),
    };
    autocreate(provider, &mut node, &node_type, path, &supplied)?;
    for mixin in &spec.mixins {
        add_mixin(provider, registry, &mut node, path, mixin, &supplied)?;
    }
    for (name, property) in &spec.properties {
        set_property(provider, &mut node, name, Some(property.clone()))?;
    }
    for (name, child) in &spec.children {
        let child_path = path.child(name).map_err(|_| {
            EditError::rule(
                "NameValidator",
                path.as_str(),
                format!("invalid name {name}"),
            )
        })?;
        if node.children.contains_key(name) {
            return Err(EditError::refused(EditProblem::NodeExists {
                path: child_path.as_str().to_owned(),
            }));
        }
        let built = build_added_node(provider, registry, &child_path, child)?;
        node.children
            .insert(name.clone(), EditedChild::Present(Box::new(built)));
        append_to_child_order(provider, &mut node, name)?;
    }
    Ok(node)
}

impl EditTree<'_> {
    pub(super) fn add_node(&mut self, path: &ContentPath, spec: &NodeSpec) -> EditResult<()> {
        let (parent_path, name) = Self::split(path)?;
        if self.exists(path)? {
            return Err(EditError::refused(EditProblem::NodeExists {
                path: path.as_str().to_owned(),
            }));
        }
        self.check_spec_binaries(spec)?;
        let built = build_added_node(self.provider, &self.registry, path, spec)?;
        let provider = self.provider;
        let parent = self.existing_node_mut(&parent_path)?;
        place_child(parent, &name, built);
        append_to_child_order(provider, parent, &name)?;
        Ok(())
    }

    /// `NodeDelegate.setMixins`: add the new mixins through `addMixin`,
    /// then — when any are removed — rewrite `jcr:mixinTypes` as the
    /// remaining ones plus every requested one, as Oak does.
    pub(super) fn set_mixins(
        &mut self,
        path: &ContentPath,
        requested: &[String],
    ) -> EditResult<()> {
        let provider = self.provider;
        let segments: Vec<&str> = path.segments().collect();
        let node = super::enter(provider, &mut self.root, &segments)?.ok_or_else(|| {
            EditError::refused(EditProblem::NodeNotFound {
                path: path.as_str().to_owned(),
            })
        })?;
        let existing = mixins_of(provider, node)?;
        let mut to_add: Vec<String> = Vec::new();
        for mixin in requested {
            if !to_add.contains(mixin) {
                to_add.push(mixin.clone());
            }
        }
        let to_remove: Vec<String> = existing
            .iter()
            .filter(|mixin| !to_add.contains(mixin))
            .cloned()
            .collect();
        to_add.retain(|mixin| !existing.contains(mixin));
        for mixin in &to_add {
            add_mixin(
                provider,
                &self.registry,
                node,
                path,
                mixin,
                &Supplied::none(),
            )?;
        }
        for mixin in &to_remove {
            check_mixin_removal(provider, &self.registry, node, path, mixin)?;
        }
        if !to_remove.is_empty() {
            let mut mixins: Vec<String> = mixins_of(provider, node)?
                .into_iter()
                .filter(|mixin| !to_remove.contains(mixin))
                .collect();
            for mixin in &to_add {
                if !mixins.contains(mixin) {
                    mixins.push(mixin.clone());
                }
            }
            set_mixins_of(provider, node, mixins)?;
        }
        Ok(())
    }
}

/// `NodeDelegate.updateMixins` step 3 removes the items whose definition
/// came from a removed mixin. froe does not reproduce that cleanup: it
/// refuses removing a mixin whose named definitions match an item the node
/// carries.
fn check_mixin_removal(
    provider: &dyn SegmentProvider,
    registry: &NodeTypeRegistry<'_>,
    node: &EditedNode,
    path: &ContentPath,
    mixin: &str,
) -> EditResult<()> {
    let Some(node_type) = registry.get(mixin)? else {
        return Ok(());
    };
    for (name, _) in node_type.all_named_property_definitions()? {
        if name != "jcr:primaryType"
            && name != "jcr:mixinTypes"
            && edited_property(provider, node, &name)?.is_some()
        {
            return Err(EditError::rule(
                "R-copy",
                path.as_str(),
                format!("removing {mixin} would make Oak remove property {name}; remove it first"),
            ));
        }
    }
    // Residual definitions: Oak removes an item that matched one only when
    // no remaining definition matches or the old one was protected — froe
    // does not read protection, so any match refuses.
    let residual = node_type.residual_property_definitions()?;
    if !residual.is_empty() {
        for name in super::internal::property_names_of(provider, node)? {
            if name.starts_with(':') || name == "jcr:primaryType" || name == "jcr:mixinTypes" {
                continue;
            }
            let Some(property) = edited_property(provider, node, &name)? else {
                continue;
            };
            let multiple = property.is_multiple();
            let key = crate::writer::content_edit::node_types::property_key(
                property.property_type(),
                multiple,
            );
            let undefined = if multiple { "UNDEFINEDS" } else { "UNDEFINED" };
            if residual
                .iter()
                .any(|definition| definition.key == key || definition.key == undefined)
            {
                return Err(EditError::rule(
                    "R-copy",
                    path.as_str(),
                    format!(
                        "removing {mixin} may make Oak remove property {name}, which a residual \
                         definition of {mixin} matches"
                    ),
                ));
            }
        }
    }
    let children = child_names_of(provider, node)?;
    if !node_type.residual_child_definitions()?.is_empty()
        && children.iter().any(|name| !name.starts_with(':'))
    {
        return Err(EditError::rule(
            "R-copy",
            path.as_str(),
            format!(
                "removing {mixin} may make Oak remove child nodes a residual definition of it matches"
            ),
        ));
    }
    for (name, _) in node_type.all_named_child_definitions()? {
        if children.contains(&name) {
            return Err(EditError::rule(
                "R-copy",
                path.as_str(),
                format!(
                    "removing {mixin} would make Oak remove child node {name}; remove it first"
                ),
            ));
        }
    }
    Ok(())
}

/// Puts `node` at child `name` of `parent`. A stored child of that name
/// is replaced: the writer compares against the stored parent.
pub(crate) fn place_child(parent: &mut EditedNode, name: &str, node: EditedNode) {
    debug_assert!(node.placed, "a node put at a new path is placed");
    parent
        .children
        .insert(name.to_owned(), EditedChild::Present(Box::new(node)));
}
