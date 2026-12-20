//! What the JCR session layer does around an edit before the commit hooks
//! see it (`write-session-semantics.md` §1, §10): `TreeUtil.addChild` with
//! its orderable flag and autocreated items, `TreeUtil.addMixin` with its
//! implied-mixin rule, and `NodeDelegate.setProperty` with its definition,
//! protection and conversion — each builder write replayed into the
//! session's child-order model.
//!
//! Autocreation dispatches on the item's name, as `TreeUtil` does: a fresh
//! `jcr:uuid`, the session's clock for `jcr:created` and
//! `jcr:lastModified`, its user id for `jcr:createdBy` and
//! `jcr:lastModifiedBy`, a definition's `jcr:defaultValues` otherwise; an
//! autocreated child node is added with its definition's default type.
//! Only an item with none of these is refused, as Oak refuses it.

use std::rc::Rc;

use crate::content::node::{NodeState, PropertyValues};
use crate::content::property::PropertyType;
use crate::content::provider::SegmentProvider;
use crate::writer::content_edit::model::{
    BinarySource, ContentPath, NodeSpec, TypedProperty, TypedValue,
};
use crate::writer::content_edit::node_types::{NodeType, NodeTypeRegistry};
use crate::writer::content_edit::problem::{EditError, EditProblem, EditResult};
use crate::writer::content_edit::session::conversion::{ConversionProblem, convert_property};
use crate::writer::content_edit::session::definitions::{
    default_child_type, effective_types, find_matching_property_definition, is_node_protected,
    is_property_protected, node_types, required_property_type, type_names,
};
use crate::writer::content_edit::session::values::SessionValues;
use crate::writer::content_edit::snapshot::typed_property;

use super::child_order::{append_to_child_order, start_child_order};
use super::session_builder::SessionBuilder;
use super::{
    EditTree, EditedChild, EditedNode, NodeView, edited_property, mixins_of, primary_type_of,
    set_mixins_of, set_property,
};
use super::{ExternalBlobProblem, external_content};

/// A refusal the session layer makes, named by the exception Oak throws.
pub(crate) fn session_refusal(path: &ContentPath, details: impl Into<String>) -> EditError {
    EditError::rule("Session", path.as_str(), details)
}

/// Maximum nested depth of autocreated child definitions.
pub(crate) const MAX_AUTOCREATE_DEPTH: usize = 64;

/// What the session layer works with while an operation builds or changes
/// nodes: the registry, the child-order model and the generated values.
pub(crate) struct Session<'context, 'provider> {
    pub(crate) provider: &'provider dyn SegmentProvider,
    pub(crate) registry: &'context NodeTypeRegistry<'provider>,
    pub(crate) builder: &'context mut SessionBuilder,
    pub(crate) values: &'context mut SessionValues,
    pub(crate) autocreate_types: Vec<String>,
}

/// What an operation supplies itself, which autocreation leaves to it: a
/// copy writes the source's items over the autocreated ones, so creating
/// them first would change nothing but the generated-value log.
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

/// The primary type `TreeUtil.addChild` gives a child `name` of a parent
/// whose effective types are `parent_types`: `requested`, or the default
/// child type when none is requested; it must exist, must not be a mixin,
/// and must not be abstract unless it is the default (OAK-1013).
pub(crate) fn child_type<'provider>(
    registry: &NodeTypeRegistry<'provider>,
    parent_types: &[Rc<NodeType<'provider>>],
    path: &ContentPath,
    requested: Option<&str>,
) -> EditResult<Rc<NodeType<'provider>>> {
    let name = path.name().unwrap_or("");
    let default = default_child_type(parent_types, name)?;
    let Some(type_name) = requested.or(default.as_deref()) else {
        return Err(session_refusal(
            path,
            "ConstraintViolationException: no default node type available",
        ));
    };
    let invalid = |reason| {
        EditError::refused(EditProblem::InvalidNodeType {
            path: path.as_str().to_owned(),
            name: type_name.to_owned(),
            reason,
        })
    };
    let node_type = registry
        .get(type_name)?
        .ok_or_else(|| invalid("does not exist"))?;
    if node_type.is_abstract && default.as_deref() != Some(type_name) {
        return Err(invalid("is abstract"));
    }
    if node_type.is_mixin {
        return Err(invalid("is a mixin, not a primary type"));
    }
    Ok(node_type)
}

/// The effective types of an overlay node, as `TreeUtil.getEffectiveType`
/// reads them.
pub(crate) fn effective_types_of<'provider>(
    session: &Session<'_, 'provider>,
    node: &EditedNode,
) -> EditResult<Vec<Rc<NodeType<'provider>>>> {
    Ok(effective_types(
        session.registry,
        primary_type_of(session.provider, node)?.as_deref(),
        &mixins_of(session.provider, node)?,
    )?)
}

/// `TreeUtil.autoCreateItems` for one type on `node`.
pub(crate) fn autocreate(
    session: &mut Session<'_, '_>,
    node: &mut EditedNode,
    node_type: &NodeType<'_>,
    path: &ContentPath,
    supplied: &Supplied<'_>,
) -> EditResult<()> {
    if session
        .autocreate_types
        .iter()
        .any(|active| active == &node_type.name)
    {
        return Err(session_refusal(
            path,
            format!(
                "ConstraintViolationException: Cyclic autocreated node type '{}'",
                node_type.name
            ),
        ));
    }
    if session.autocreate_types.len() >= MAX_AUTOCREATE_DEPTH {
        return Err(session_refusal(
            path,
            format!(
                "ConstraintViolationException: Autocreated child depth exceeds maximum of \
                 {MAX_AUTOCREATE_DEPTH}"
            ),
        ));
    }
    session.autocreate_types.push(node_type.name.clone());
    let result = autocreate_items(session, node, node_type, path, supplied);
    session.autocreate_types.pop();
    result
}

/// Checks for a collision with a supplied, autocreated or stored child
/// without enumerating its siblings.
fn has_child(provider: &dyn SegmentProvider, node: &EditedNode, name: &str) -> EditResult<bool> {
    match node.children.get(name) {
        Some(EditedChild::Present(_)) => Ok(true),
        Some(EditedChild::Removed) => Ok(false),
        None => match node.base {
            Some(base) => Ok(NodeState::new(provider, base).child_node(name)?.is_some()),
            None => Ok(false),
        },
    }
}

fn autocreate_items(
    session: &mut Session<'_, '_>,
    node: &mut EditedNode,
    node_type: &NodeType<'_>,
    path: &ContentPath,
    supplied: &Supplied<'_>,
) -> EditResult<()> {
    let provider = session.provider;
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
        // `TreeUtil.addChild` autocreates on the fresh node, before the
        // operation's own items are written: a supplied item is written
        // over the autocreated one, but an item with no value to autocreate
        // fails the call even when the operation supplies it.
        let supplied_here = supplied.properties.contains(&name.as_str());
        let generated = matches!(
            name.as_str(),
            "jcr:uuid"
                | "jcr:created"
                | "jcr:lastModified"
                | "jcr:createdBy"
                | "jcr:lastModifiedBy"
        );
        if supplied_here && generated {
            continue;
        }
        let value = match name.as_str() {
            "jcr:uuid" => Some(TypedProperty::single(TypedValue::String(
                session.values.identifier(path, &name)?,
            ))),
            "jcr:created" | "jcr:lastModified" => Some(TypedProperty::single(TypedValue::Date(
                session.values.time(path, &name),
            ))),
            "jcr:createdBy" | "jcr:lastModifiedBy" => Some(TypedProperty::single(
                TypedValue::String(session.values.user(path, &name)),
            )),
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
            return Err(session_refusal(
                path,
                format!(
                    "RepositoryException: Unable to auto-create value for {} ({} autocreates \
                     it without a default)",
                    path.stored_child(&name),
                    node_type.name
                ),
            ));
        };
        if supplied_here {
            continue;
        }
        session.builder.update(path);
        set_property(provider, node, &name, Some(value))?;
    }
    for (name, definitions) in node_type.all_named_child_definitions()? {
        let Some(definition) = definitions.iter().find(|definition| definition.autocreated) else {
            continue;
        };
        if has_child(provider, node, &name)? {
            continue;
        }
        let child_path = path.stored_child(&name);
        let parent_types = effective_types_of(session, node)?;
        let child = add_child(
            session,
            node,
            path,
            &parent_types,
            &child_path,
            definition.default_primary_type.as_deref(),
        )?;
        node.children
            .insert(name, EditedChild::Present(Box::new(child)));
    }
    Ok(())
}

/// `TreeUtil.addChild(parent, name, type)`: `parent.addChild(name)` — the
/// parent's `:childOrder` — then `jcr:primaryType`, an empty `:childOrder`
/// when the type is orderable, and the type's autocreated items. Returns
/// the new node for the caller to place.
pub(crate) fn add_child<'provider>(
    session: &mut Session<'_, 'provider>,
    parent: &mut EditedNode,
    parent_path: &ContentPath,
    parent_types: &[Rc<NodeType<'provider>>],
    path: &ContentPath,
    requested: Option<&str>,
) -> EditResult<EditedNode> {
    let node_type = child_type(session.registry, parent_types, path, requested)?;
    if session
        .autocreate_types
        .iter()
        .any(|active| active == &node_type.name)
    {
        return Err(session_refusal(
            path,
            format!(
                "ConstraintViolationException: Cyclic autocreated node type '{}'",
                node_type.name
            ),
        ));
    }
    if session.autocreate_types.len() >= MAX_AUTOCREATE_DEPTH {
        return Err(session_refusal(
            path,
            format!(
                "ConstraintViolationException: Autocreated child depth exceeds maximum of \
                 {MAX_AUTOCREATE_DEPTH}"
            ),
        ));
    }
    let name = path.name().unwrap_or("");
    session.builder.update(path);
    append_to_child_order(session.provider, session.builder, parent, parent_path, name)?;
    let mut node = EditedNode {
        placed: true,
        primary_type: Some(node_type.name.clone()),
        ..EditedNode::default()
    };
    session.builder.update(path);
    if node_type.orderable {
        start_child_order(session.provider, session.builder, &mut node, path)?;
    }
    autocreate(session, &mut node, &node_type, path, &Supplied::none())?;
    Ok(node)
}

/// `TreeUtil.addMixin`: validates the mixin, skips one already implied by
/// the primary type or an existing mixin, appends it and autocreates its
/// items.
pub(crate) fn add_mixin(
    session: &mut Session<'_, '_>,
    node: &mut EditedNode,
    path: &ContentPath,
    mixin: &str,
    supplied: &Supplied<'_>,
) -> EditResult<()> {
    let provider = session.provider;
    let invalid = |reason| {
        EditError::refused(EditProblem::InvalidNodeType {
            path: path.as_str().to_owned(),
            name: mixin.to_owned(),
            reason,
        })
    };
    let node_type = session
        .registry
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
    session.builder.update(path);
    set_mixins_of(provider, node, mixins)?;
    autocreate(session, node, &node_type, path, supplied)
}

/// `NodeDelegate.setProperty(state, exactTypeMatch, false)`, as
/// `Node.setProperty` calls it: a single value matches fuzzily, a
/// multi-valued one exactly (§10.1). The property's arity must agree with
/// an existing one's; the definition found must not be protected; a
/// required type converts the values.
pub(crate) fn set_property_checked(
    session: &mut Session<'_, '_>,
    node: &mut EditedNode,
    path: &ContentPath,
    name: &str,
    property: &TypedProperty,
) -> EditResult<()> {
    let provider = session.provider;
    let multiple = property.is_multiple();
    if let Some(old) = edited_property(provider, node, name)?
        && old.is_multiple() != multiple
    {
        return Err(session_refusal(
            path,
            if multiple {
                format!(
                    "ValueFormatException: can not assign multiple values to single valued \
                     property {name}"
                )
            } else {
                format!(
                    "ValueFormatException: can not assign a single value to multi-valued \
                     property {name}"
                )
            },
        ));
    }
    let types = node_types(
        session.registry,
        primary_type_of(provider, node)?.as_deref(),
        &mixins_of(provider, node)?,
    )?;
    let Some(definition) = find_matching_property_definition(
        &types,
        name,
        property.property_type(),
        multiple,
        multiple,
    )?
    else {
        return Err(session_refusal(
            path,
            format!("ConstraintViolationException: no matching property definition for {name}"),
        ));
    };
    if definition.protected {
        return Err(session_refusal(
            path,
            format!("ConstraintViolationException: property {name} is protected"),
        ));
    }
    let converted = match required_property_type(&definition) {
        Some(required) => {
            let property = &binary_content(session, path, property, required)?;
            convert_property(property, required).map_err(|problem| match problem {
                ConversionProblem::Oak(details) => {
                    session_refusal(path, format!("ValueFormatException: {name}: {details}"))
                }
                ConversionProblem::NumberFormat(details) => {
                    session_refusal(path, format!("NumberFormatException: {name}: {details}"))
                }
            })?
        }
        None => property.clone(),
    };
    let converted_to_binary = converted.property_type() == PropertyType::Binary
        && property.property_type() != PropertyType::Binary
        && !converted.values().is_empty();
    if converted_to_binary && session.values.external_blob_store_unnamed() {
        return Err(super::binary::external_store_required());
    }
    session.builder.update(path);
    super::set_property_with_session(provider, node, name, Some(converted), Some(session.values))?;
    if converted_to_binary && node.properties.contains_key(name) {
        node.converted_binaries
            .get_or_insert_with(Box::default)
            .insert(name.to_owned());
    }
    Ok(())
}

/// A `BINARY` property about to be converted to `required`, with every
/// value's content in hand: `Conversions.convert(Blob).toString()` reads a
/// stored binary from the segment store, an external one from its blob
/// store — a `--data-store` must name it — and a file is read as the
/// client's `Binary` would stream it.
fn binary_content(
    session: &Session<'_, '_>,
    path: &ContentPath,
    property: &TypedProperty,
    required: PropertyType,
) -> EditResult<TypedProperty> {
    if property.property_type() != PropertyType::Binary || required == PropertyType::Binary {
        return Ok(property.clone());
    }
    let mut values = Vec::with_capacity(property.values().len());
    for value in property.values() {
        let TypedValue::Binary(source) = value else {
            values.push(value.clone());
            continue;
        };
        let bytes = match source {
            BinarySource::Inline(_) => {
                values.push(value.clone());
                continue;
            }
            BinarySource::File(file) => session.values.binary_files.read(file)?,
            BinarySource::Preserved { record, .. } => {
                match crate::content::value::read_binary_value(session.provider, *record)? {
                    crate::content::value::BinaryValue::External { blob_identifier } => {
                        external_blob(session, path, &blob_identifier)?
                    }
                    crate::content::value::BinaryValue::Inline { .. } => {
                        crate::content::value::read_binary_content(session.provider, *record)?
                    }
                }
            }
            BinarySource::External { identifier } => external_blob(session, path, identifier)?,
        };
        values.push(TypedValue::Binary(BinarySource::Inline(bytes)));
    }
    if property.is_multiple() {
        TypedProperty::multiple(PropertyType::Binary, values)
            .map_err(|problem| session_refusal(path, problem.to_string()))
    } else {
        Ok(TypedProperty::single(values.remove(0)))
    }
}

/// The content of the external binary `identifier`: what the data store
/// holds, the refusal of a store froe was not given, or Oak's failure to
/// read a record that is not there.
fn external_blob(
    session: &Session<'_, '_>,
    path: &ContentPath,
    identifier: &str,
) -> EditResult<Vec<u8>> {
    external_content(session.values.data_store(), identifier).map_err(|problem| match problem {
        ExternalBlobProblem::NoDataStore(details) => {
            EditError::rule("R-external-blob-store", path.as_str(), details)
        }
        ExternalBlobProblem::Unreadable(details) | ExternalBlobProblem::NotFound(details) => {
            session_refusal(
                path,
                format!("IllegalArgumentException: java.io.IOException: {details}"),
            )
        }
    })
}

/// `TreeUtil.addChild` for a node `spec` describes, then its mixins,
/// properties and children as successive `addMixin`, `setProperty` and
/// `addNode` calls would leave them. Returns the new node for the caller to
/// place under `parent`, whose `:childOrder` this updates.
pub(crate) fn build_added_node(
    session: &mut Session<'_, '_>,
    parent: &mut EditedNode,
    parent_path: &ContentPath,
    path: &ContentPath,
    spec: &NodeSpec,
) -> EditResult<EditedNode> {
    let parent_types = effective_types_of(session, parent)?;
    let mut node = add_child(
        session,
        parent,
        parent_path,
        &parent_types,
        path,
        spec.primary_type.as_deref(),
    )?;
    for mixin in &spec.mixins {
        add_mixin(session, &mut node, path, mixin, &Supplied::none())?;
    }
    for (name, property) in &spec.properties {
        set_property_checked(session, &mut node, path, name, property)?;
    }
    for (name, child) in &spec.children {
        let child_path = path.child(name).map_err(|_| {
            EditError::rule(
                "NameValidator",
                path.as_str(),
                format!("invalid name {name}"),
            )
        })?;
        if has_child(session.provider, &node, name)? {
            return Err(EditError::refused(EditProblem::NodeExists {
                path: child_path.as_str().to_owned(),
            }));
        }
        let built = build_added_node(session, &mut node, path, &child_path, child)?;
        node.children
            .insert(name.clone(), EditedChild::Present(Box::new(built)));
    }
    Ok(node)
}

impl<'provider> EditTree<'provider> {
    /// The session over this tree's registry, model and values.
    pub(crate) fn session_parts(&mut self) -> (Session<'_, 'provider>, &mut EditedNode) {
        (
            Session {
                provider: self.provider,
                registry: &self.registry,
                builder: &mut self.session,
                values: &mut self.values,
                autocreate_types: Vec::new(),
            },
            &mut self.root,
        )
    }

    /// The primary type and mixins of the node at `path` as the batch has
    /// left it.
    pub(crate) fn types_at(&self, path: &ContentPath) -> EditResult<(Option<String>, Vec<String>)> {
        match self.view(path)? {
            Some(NodeView::Edited(node)) => Ok((
                primary_type_of(self.provider, node)?,
                mixins_of(self.provider, node)?,
            )),
            Some(NodeView::Stored(node)) => {
                let template = node.template()?;
                Ok((template.primary_type.clone(), template.mixin_types.clone()))
            }
            None => Err(EditError::refused(EditProblem::NodeNotFound {
                path: path.as_str().to_owned(),
            })),
        }
    }

    /// `ItemWriteOperation.checkPreconditions`' protection check of the
    /// node at `path` (§10.2): a node its parent's definitions protect is
    /// not written through the session.
    pub(crate) fn check_not_protected(&self, path: &ContentPath) -> EditResult<()> {
        let (Some(parent), Some(name)) = (path.parent(), path.name()) else {
            return Ok(());
        };
        let (parent_primary, parent_mixins) = self.types_at(&parent)?;
        let parent_types = node_types(&self.registry, parent_primary.as_deref(), &parent_mixins)?;
        let (primary, mixins) = self.types_at(path)?;
        let own = node_types(&self.registry, primary.as_deref(), &mixins)?;
        if is_node_protected(&parent_types, name, &type_names(&own))? {
            return Err(session_refusal(
                path,
                "ConstraintViolationException: the node is protected",
            ));
        }
        Ok(())
    }

    /// `froe set`: `Node.setProperty` on an existing node.
    pub(super) fn set(
        &mut self,
        path: &ContentPath,
        name: &str,
        property: &TypedProperty,
    ) -> EditResult<()> {
        self.check_binaries(property)?;
        self.check_not_protected(path)?;
        if self.exists(path)? {
            self.check_checked_out(path, Some((name, property.is_multiple())))?;
        }
        let (mut session, root) = self.session_parts();
        let node = super::existing_in(session.provider, root, path)?;
        set_property_checked(&mut session, node, path, name, property)
    }

    /// `Property.remove()`: the property must exist and must not be
    /// protected.
    pub(super) fn remove_property(&mut self, path: &ContentPath, name: &str) -> EditResult<()> {
        let provider = self.provider;
        let Some(existing) = self.property(path, name)? else {
            return Err(EditError::refused(EditProblem::PropertyNotFound {
                path: path.as_str().to_owned(),
                name: name.to_owned(),
            }));
        };
        let (primary, mixins) = self.types_at(path)?;
        let types = node_types(&self.registry, primary.as_deref(), &mixins)?;
        if is_property_protected(
            &types,
            name,
            existing.property_type(),
            existing.is_multiple(),
        )? {
            return Err(session_refusal(
                path,
                format!("ConstraintViolationException: property {name} is protected"),
            ));
        }
        self.check_checked_out(path, Some((name, existing.is_multiple())))?;
        let node = super::existing_in(provider, &mut self.root, path)?;
        set_property(provider, node, name, None)?;
        self.session.update(path);
        Ok(())
    }

    pub(super) fn add_node(&mut self, path: &ContentPath, spec: &NodeSpec) -> EditResult<()> {
        let (parent_path, name) = Self::split(path)?;
        if self.exists(path)? {
            return Err(EditError::refused(EditProblem::NodeExists {
                path: path.as_str().to_owned(),
            }));
        }
        if !self.exists(&parent_path)? {
            return Err(EditError::refused(EditProblem::NodeNotFound {
                path: parent_path.as_str().to_owned(),
            }));
        }
        self.check_spec_binaries(spec)?;
        self.check_not_protected(&parent_path)?;
        let (mut session, root) = self.session_parts();
        let parent = super::existing_in(session.provider, root, &parent_path)?;
        let built = build_added_node(&mut session, parent, &parent_path, path, spec)?;
        place_child(parent, &name, built);
        Ok(())
    }
}

/// Puts `node` at child `name` of `parent`. A stored child of that name
/// is replaced: the writer compares against the stored parent.
pub(crate) fn place_child(parent: &mut EditedNode, name: &str, node: EditedNode) {
    debug_assert!(node.placed, "a node put at a new path is placed");
    parent
        .children
        .insert(name.to_owned(), EditedChild::Present(Box::new(node)));
}
