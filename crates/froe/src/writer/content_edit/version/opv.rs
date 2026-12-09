//! On-parent-version resolution as the version code performs it
//! (`write-versioning.md` §1.2): through `ReadOnlyNodeTypeManager` and
//! `EffectiveNodeTypeImpl`, not through `TypeEditor`'s effective type.
//!
//! The effective type lists the primary type, then depth first its
//! declared supertypes (`jcr:supertypes`, in value order, each type once),
//! then each mixin the same way, then `nt:base`. Each type contributes the
//! definitions it *declares* — the compiled children whose
//! `rep:declaringNodeType` names it — in stored order. A property takes the
//! first named definition of its multiplicity, else the first residual one;
//! a child the first named definition whose required primary types its
//! effective type includes, else the first such residual one. An absent
//! `jcr:onParentVersion` is `COPY`.
//!
//! Two definitions one type declares for the same item with different
//! actions would make the answer depend on the registry's child order:
//! that is refused (**R-version-opv**) rather than pinned.

use std::collections::BTreeSet;
use std::rc::Rc;

use crate::content::node::{NodeState, PropertyState};
use crate::index::{strict_boolean, strict_name, strict_names};
use crate::writer::content_edit::model::OnParentVersion;
use crate::writer::content_edit::node_types::{NodeType, NodeTypeRegistry};
use crate::writer::content_edit::problem::{EditError, EditResult};

/// `CommitFailedException(VERSION, 0, "Unexpected RepositoryException")`:
/// a definition lookup the version code needed failed.
pub(crate) fn lookup_failure(path: &str, details: impl Into<String>) -> EditError {
    EditError::rule(
        "OakVersion0000",
        path,
        format!("Unexpected RepositoryException: {}", details.into()),
    )
}

/// A compiled definition the resolver considers: its node and action.
struct Definition<'provider> {
    node: NodeState<'provider>,
    action: OnParentVersion,
}

/// The effective type of one node, as `EffectiveNodeTypeImpl` orders it.
pub(crate) struct EffectiveTypes<'provider> {
    types: Vec<Rc<NodeType<'provider>>>,
}

impl<'provider> EffectiveTypes<'provider> {
    /// The effective type of a node of `primary` with `mixins`; a type the
    /// registry does not hold is skipped, as Oak's lookup of it fails to
    /// add anything.
    pub(crate) fn of(
        registry: &NodeTypeRegistry<'provider>,
        primary: Option<&str>,
        mixins: &[String],
    ) -> EditResult<Self> {
        let mut types: Vec<Rc<NodeType<'provider>>> = Vec::new();
        for name in primary.into_iter().chain(mixins.iter().map(String::as_str)) {
            add_type(registry, name, &mut types)?;
        }
        if !types.iter().any(|node_type| node_type.name == "nt:base") {
            add_type(registry, "nt:base", &mut types)?;
        }
        Ok(Self { types })
    }

    /// Every type name the node is: each type and its supertypes.
    pub(crate) fn names(&self) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        for node_type in &self.types {
            names.insert(node_type.name.clone());
            names.extend(node_type.supertypes.iter().cloned());
        }
        names
    }

    /// `getDefinition(tree, property, false)`'s action for a property
    /// `name` of the given multiplicity; `None` when no definition matches,
    /// which Oak reports as a `ConstraintViolationException`.
    pub(crate) fn property_action(
        &self,
        path: &str,
        name: &str,
        multiple: bool,
    ) -> EditResult<Option<OnParentVersion>> {
        Ok(self
            .property_definition(path, name, multiple)?
            .map(|(action, _)| action))
    }

    /// [`Self::property_action`] with the matching definition's
    /// `jcr:defaultValues`, which a restore's `INITIALIZE` resets to.
    pub(crate) fn property_definition(
        &self,
        path: &str,
        name: &str,
        multiple: bool,
    ) -> EditResult<Option<(OnParentVersion, Option<PropertyState>)>> {
        let escaped = escaped_property_name(name);
        let matching = |definition: &NodeState<'_>| {
            strict_boolean(definition.property("jcr:multiple").ok().flatten().as_ref()) == multiple
        };
        for node_type in &self.types {
            let found = declared(
                node_type,
                &["rep:namedPropertyDefinitions", escaped],
                path,
                &matching,
            )?;
            if let Some(found) = single_definition(path, name, &found)? {
                return Ok(Some(found));
            }
        }
        for node_type in &self.types {
            let found = declared(
                node_type,
                &["rep:residualPropertyDefinitions"],
                path,
                &matching,
            )?;
            if let Some(found) = single_definition(path, name, &found)? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    /// `getDefinition(parent, child)`'s action for a child `name` whose
    /// effective type names are `child_types`; `None` when no definition
    /// matches.
    pub(crate) fn child_action(
        &self,
        path: &str,
        name: &str,
        child_types: &BTreeSet<String>,
    ) -> EditResult<Option<OnParentVersion>> {
        let name = strip_index(name);
        let matching = |definition: &NodeState<'_>| {
            let required = strict_names(
                definition
                    .property("jcr:requiredPrimaryTypes")
                    .ok()
                    .flatten()
                    .as_ref(),
            )
            .unwrap_or_else(|| vec!["nt:base".to_owned()]);
            required
                .iter()
                .all(|required| child_types.contains(required))
        };
        self.first_child_action(path, name, &matching)
    }

    /// `getDefinition(parent, name)`'s action — by name only, required
    /// types ignored — as `VersionEditor.isIgnoreOnOPV` asks it.
    pub(crate) fn child_action_by_name(
        &self,
        path: &str,
        name: &str,
    ) -> EditResult<Option<OnParentVersion>> {
        self.first_child_action(path, strip_index(name), &|_: &NodeState<'_>| true)
    }

    fn first_child_action(
        &self,
        path: &str,
        name: &str,
        matching: &dyn Fn(&NodeState<'_>) -> bool,
    ) -> EditResult<Option<OnParentVersion>> {
        for node_type in &self.types {
            let found = declared(
                node_type,
                &["rep:namedChildNodeDefinitions", name],
                path,
                matching,
            )?;
            if let Some(action) = single_action(path, name, &found)? {
                return Ok(Some(action));
            }
        }
        for node_type in &self.types {
            let found = declared(
                node_type,
                &["rep:residualChildNodeDefinitions"],
                path,
                matching,
            )?;
            if let Some(action) = single_action(path, name, &found)? {
                return Ok(Some(action));
            }
        }
        Ok(None)
    }
}

/// `EffectiveNodeTypeImpl.addNodeType`: the type, then its declared
/// supertypes depth first, each once.
fn add_type<'provider>(
    registry: &NodeTypeRegistry<'provider>,
    name: &str,
    types: &mut Vec<Rc<NodeType<'provider>>>,
) -> EditResult<()> {
    let mut pending = vec![name.to_owned()];
    while let Some(name) = pending.pop() {
        if types.iter().any(|node_type| node_type.name == name) {
            continue;
        }
        let Some(node_type) = registry.get(&name)? else {
            continue;
        };
        let declared = strict_names(node_type.type_node().property("jcr:supertypes")?.as_ref())
            .unwrap_or_default();
        types.push(node_type);
        pending.extend(declared.into_iter().rev());
    }
    Ok(())
}

/// The compiled name of a property definition (§5.1.1 of the content-edit
/// specification).
fn escaped_property_name(name: &str) -> &str {
    match name {
        "jcr:primaryType" => "rep:primaryType",
        "jcr:mixinTypes" => "rep:mixinTypes",
        "jcr:uuid" => "rep:uuid",
        other => other,
    }
}

/// A child name without its same-name-sibling index.
fn strip_index(name: &str) -> &str {
    match name.find('[') {
        Some(at) if name.ends_with(']') => &name[..at],
        _ => name,
    }
}

/// The definitions under `segments` of `node_type`'s compiled node that the
/// type declares and that `matching` accepts, in stored order.
fn declared<'provider>(
    node_type: &NodeType<'provider>,
    segments: &[&str],
    path: &str,
    matching: &dyn Fn(&NodeState<'_>) -> bool,
) -> EditResult<Vec<Definition<'provider>>> {
    let mut node = *node_type.type_node();
    for segment in segments {
        match node.child_node(segment)? {
            Some(child) => node = child,
            None => return Ok(Vec::new()),
        }
    }
    let mut found = Vec::new();
    for (_, definition) in node.child_node_entries()? {
        let declaring =
            strict_name(definition.property("rep:declaringNodeType")?.as_ref()).map(str::to_owned);
        if declaring.as_deref() != Some(node_type.name.as_str()) || !matching(&definition) {
            continue;
        }
        let action = action_of(&definition, path)?;
        found.push(Definition {
            node: definition,
            action,
        });
    }
    Ok(found)
}

/// `jcr:onParentVersion`, `COPY` when absent; an unknown word fails as
/// `OnParentVersionAction.valueFromName` does.
fn action_of(definition: &NodeState<'_>, path: &str) -> EditResult<OnParentVersion> {
    let Some(property) = definition.property("jcr:onParentVersion")? else {
        return Ok(OnParentVersion::Copy);
    };
    let text = match &property.values {
        crate::content::node::PropertyValues::Single(value) => {
            crate::writer::content_edit::node_types::value_text(value)
        }
        crate::content::node::PropertyValues::Multiple(values) => values
            .first()
            .map(crate::writer::content_edit::node_types::value_text)
            .unwrap_or_default(),
    };
    OnParentVersion::from_name(&text)
        .ok_or_else(|| lookup_failure(path, format!("unknown onParentVersion action {text}")))
}

/// [`single_action`] with the definition's `jcr:defaultValues`.
fn single_definition(
    path: &str,
    name: &str,
    found: &[Definition<'_>],
) -> EditResult<Option<(OnParentVersion, Option<PropertyState>)>> {
    let defaults = match found.first() {
        Some(first) => first.node.property("jcr:defaultValues")?,
        None => None,
    };
    Ok(single_action(path, name, found)?.map(|action| (action, defaults)))
}

/// The first of `found`'s actions, refusing a type that declares two
/// matching definitions with different actions (**R-version-opv**).
fn single_action(
    path: &str,
    name: &str,
    found: &[Definition<'_>],
) -> EditResult<Option<OnParentVersion>> {
    let Some(first) = found.first() else {
        return Ok(None);
    };
    if found
        .iter()
        .any(|definition| definition.action != first.action)
    {
        return Err(EditError::rule(
            "R-version-opv",
            path,
            format!(
                "two definitions of {name} declared by one type ({}) carry different \
                 onParentVersion actions; Oak's answer would depend on the registry's \
                 child order",
                first.node.record_identifier()
            ),
        ));
    }
    Ok(Some(first.action))
}
