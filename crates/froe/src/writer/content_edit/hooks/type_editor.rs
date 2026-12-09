//! `TypeEditor` (specification §5.1): the effective type of every changed
//! node, the property and child-node definitions its properties and
//! children must match, and the mandatory items it must keep.
//!
//! Value constraints of every type are evaluated as
//! `write-session-semantics.md` §9 specifies
//! ([`crate::writer::content_edit::session::constraints`]). A node without a
//! primary type is validated against the default `TypeEditor` writes for it
//! (§8.2), which the hook stage computes before it runs this check.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use crate::content::node::{NodeState, PropertyState, PropertyValues};
use crate::writer::content_edit::changes::NodeChange;
use crate::writer::content_edit::model::ContentPath;
use crate::writer::content_edit::node_types::{
    NodeType, NodeTypeRegistry, PropertyDefinition, property_key, type_name, value_text,
};
use crate::writer::content_edit::problem::{EditError, EditResult};
use crate::writer::content_edit::session::constraints::{ConstraintError, values_satisfy_with};
use crate::writer::content_edit::tree::DataStore;

fn violation(path: &ContentPath, code: u32, message: impl std::fmt::Display) -> EditError {
    EditError::rule(
        "TypeEditor",
        path.as_str(),
        format!("constraint {code}: {message}"),
    )
}

/// A node's primary type and mixins, resolved (`createEffectiveType`).
pub(crate) struct EffectiveType<'provider> {
    types: Vec<Rc<NodeType<'provider>>>,
}

impl<'provider> EffectiveType<'provider> {
    pub(crate) fn of(
        registry: &NodeTypeRegistry<'provider>,
        path: &ContentPath,
        primary: Option<&str>,
        mixins: &[String],
    ) -> EditResult<Self> {
        Self::resolve(registry, path, primary, mixins, None)
    }

    /// `createEffectiveType`, with the parent's default type for the
    /// node's name allowed to be abstract (OAK-1013).
    pub(crate) fn resolve(
        registry: &NodeTypeRegistry<'provider>,
        path: &ContentPath,
        primary: Option<&str>,
        mixins: &[String],
        default_type: Option<&str>,
    ) -> EditResult<Self> {
        let mut types = Vec::with_capacity(1 + mixins.len());
        let node_type = match primary {
            Some(primary) => registry.get(primary)?,
            None => None,
        };
        let Some(node_type) = node_type else {
            return Err(violation(
                path,
                1,
                format!(
                    "the primary type {} does not exist",
                    primary.unwrap_or("null")
                ),
            ));
        };
        if node_type.is_mixin {
            return Err(violation(
                path,
                2,
                format!("mixin type {} used as the primary type", node_type.name),
            ));
        }
        if node_type.is_abstract && default_type != Some(node_type.name.as_str()) {
            return Err(violation(
                path,
                2,
                format!("abstract type {} used as the primary type", node_type.name),
            ));
        }
        types.push(node_type);
        for mixin in mixins {
            let Some(node_type) = registry.get(mixin)? else {
                return Err(violation(
                    path,
                    5,
                    format!("the mixin type {mixin} does not exist"),
                ));
            };
            if !node_type.is_mixin {
                return Err(violation(path, 6, format!("{mixin} is not a mixin type")));
            }
            if node_type.is_abstract {
                return Err(violation(
                    path,
                    7,
                    format!("abstract type {mixin} used as a mixin"),
                ));
            }
            types.push(node_type);
        }
        Ok(Self { types })
    }

    pub(crate) fn is_node_type(&self, name: &str) -> bool {
        self.types
            .iter()
            .any(|node_type| node_type.is_node_type(name))
    }

    pub(crate) fn mandatory_child_nodes(&self) -> BTreeSet<String> {
        self.types
            .iter()
            .flat_map(|node_type| node_type.mandatory_child_nodes.iter().cloned())
            .collect()
    }

    fn mandatory_properties(&self) -> BTreeSet<String> {
        self.types
            .iter()
            .flat_map(|node_type| node_type.mandatory_properties.iter().cloned())
            .collect()
    }

    fn type_names(&self) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        for node_type in &self.types {
            names.insert(node_type.name.clone());
            names.extend(node_type.supertypes.iter().cloned());
        }
        names
    }

    fn direct_names(&self) -> String {
        let names: Vec<&str> = self
            .types
            .iter()
            .map(|node_type| node_type.name.as_str())
            .collect();
        format!("[{}]", names.join(", "))
    }

    /// `EffectiveType.getDefinition`.
    fn definition(&self, property: &PropertyState) -> EditResult<Option<PropertyDefinition>> {
        let multiple = matches!(property.values, PropertyValues::Multiple(_));
        let defined = property_key(property.property_type, multiple);
        let undefined = if multiple { "UNDEFINEDS" } else { "UNDEFINED" };
        for node_type in &self.types {
            let definitions = node_type.named_property_definitions(&property.name)?;
            for key in [defined.as_str(), undefined] {
                if let Some(definition) =
                    definitions.iter().find(|definition| definition.key == key)
                {
                    return Ok(Some(definition.clone()));
                }
            }
            if let Some(definition) = definitions.iter().find(|definition| definition.mandatory) {
                return Ok(Some(definition.clone()));
            }
        }
        for node_type in &self.types {
            let definitions = node_type.residual_property_definitions()?;
            for key in [defined.as_str(), undefined] {
                if let Some(definition) =
                    definitions.iter().find(|definition| definition.key == key)
                {
                    return Ok(Some(definition.clone()));
                }
            }
        }
        Ok(None)
    }

    /// `EffectiveType.isValidChildNode`.
    fn is_valid_child(&self, name_with_index: &str, child: &EffectiveType<'_>) -> EditResult<bool> {
        let (name, sns) = drop_index(name_with_index);
        let child_types = child.type_names();
        for node_type in &self.types {
            let definitions = node_type.named_child_definitions(name)?;
            for definition in &definitions {
                if child_types.contains(&definition.required_type)
                    && (!sns || definition.same_name_siblings)
                {
                    return Ok(true);
                }
            }
            if definitions.iter().any(|definition| definition.mandatory) {
                return Ok(false);
            }
        }
        for node_type in &self.types {
            for definition in node_type.residual_child_definitions()? {
                if child_types.contains(&definition.required_type)
                    && (!sns || definition.same_name_siblings)
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// The default types `EffectiveType.getDefaultType` could return for
    /// `name_with_index` when it iterates a definition list in an order froe
    /// does not know: the types are taken in order (primary, then mixins)
    /// and each type's named definitions before its residual ones — that
    /// much is fixed — and the first such list holding a matching
    /// definition with a default decides; its defaults, deduplicated, are
    /// the candidates. Empty when no definition supplies a default.
    pub(crate) fn default_type_candidates(&self, name_with_index: &str) -> EditResult<Vec<String>> {
        let (name, sns) = drop_index(name_with_index);
        for node_type in &self.types {
            for definitions in [
                node_type.named_child_definitions(name)?,
                node_type.residual_child_definitions()?,
            ] {
                let mut candidates = Vec::new();
                for definition in definitions {
                    if let Some(default) = definition.default_primary_type
                        && (!sns || definition.same_name_siblings)
                        && !candidates.contains(&default)
                    {
                        candidates.push(default);
                    }
                }
                if !candidates.is_empty() {
                    return Ok(candidates);
                }
            }
        }
        Ok(Vec::new())
    }

    /// `EffectiveType.getDefaultType`.
    pub(crate) fn default_type(&self, name_with_index: &str) -> EditResult<Option<String>> {
        let (name, sns) = drop_index(name_with_index);
        for node_type in &self.types {
            let mut definitions = node_type.named_child_definitions(name)?;
            definitions.extend(node_type.residual_child_definitions()?);
            for definition in definitions {
                if let Some(default) = definition.default_primary_type
                    && (!sns || definition.same_name_siblings)
                {
                    return Ok(Some(default));
                }
            }
        }
        Ok(None)
    }
}

/// A trailing same-name-sibling index dropped, and whether there was one.
fn drop_index(name: &str) -> (&str, bool) {
    if let Some(stripped) = name.strip_suffix(']')
        && let Some(open) = stripped.rfind('[')
        && stripped[open + 1..]
            .chars()
            .all(|character| character.is_ascii_digit())
        && open + 1 < stripped.len()
    {
        return (&name[..open], true);
    }
    (name, false)
}

/// `java.util.UUID.fromString`'s acceptance: at most 36 characters, five
/// dash-separated components, each a `Long.parseLong(…, 16)` that fits.
pub(crate) fn is_valid_uuid(text: &str) -> bool {
    if text.len() > 36 {
        return false;
    }
    let components: Vec<&str> = text.split('-').collect();
    components.len() == 5
        && components.iter().all(|component| {
            let (negative, digits) = match component.as_bytes().first() {
                Some(b'-') => (true, &component[1..]),
                Some(b'+') => (false, &component[1..]),
                _ => (false, *component),
            };
            !digits.is_empty()
                && digits
                    .chars()
                    .all(|character| character.is_ascii_hexdigit())
                && u128::from_str_radix(digits, 16).is_ok_and(|value| {
                    value
                        <= if negative {
                            1u128 << 63
                        } else {
                            (1u128 << 63) - 1
                        }
                })
        })
}

/// The checks of §5.1.3 for one reported node.
pub(crate) struct TypeEditor<'registry, 'provider> {
    registry: &'registry NodeTypeRegistry<'provider>,
    /// The default primary types written for reported nodes without one.
    defaults: &'registry BTreeMap<String, String>,
    /// The data store an external binary's length is read from.
    data_store: Option<&'registry DataStore>,
}

impl<'registry, 'provider> TypeEditor<'registry, 'provider> {
    pub(crate) fn new(
        registry: &'registry NodeTypeRegistry<'provider>,
        defaults: &'registry BTreeMap<String, String>,
    ) -> Self {
        Self {
            registry,
            defaults,
            data_store: None,
        }
    }

    /// This editor reading the length of an external binary from
    /// `data_store` when a `BINARY` range constraint needs it.
    pub(crate) fn with_data_store(mut self, data_store: Option<&'registry DataStore>) -> Self {
        self.data_store = data_store;
        self
    }

    /// The node's primary type as the commit leaves it: its own, or the
    /// default written for it.
    fn primary_of(&self, node: &NodeState<'_>, path: &ContentPath) -> EditResult<Option<String>> {
        Ok(node
            .template()?
            .primary_type
            .clone()
            .or_else(|| self.defaults.get(path.as_str()).cloned()))
    }

    fn effective_of(
        &self,
        node: &NodeState<'_>,
        path: &ContentPath,
        default_type: Option<&str>,
    ) -> EditResult<EffectiveType<'provider>> {
        let template = node.template()?;
        // Without a primary type (and no default written for it), Oak's
        // `createEffectiveType` fails with code 1, "The primary type null
        // does not exist".
        let primary = self.primary_of(node, path)?;
        EffectiveType::resolve(
            self.registry,
            path,
            primary.as_deref(),
            &template.mixin_types,
            default_type,
        )
    }

    pub(crate) fn check(
        &self,
        change: &NodeChange<'_>,
        parent: Option<&NodeState<'_>>,
    ) -> EditResult<()> {
        let Some(after) = &change.after else {
            return Ok(());
        };
        let path = &change.path;
        let name = path.name().unwrap_or("");
        let parent_effective = match parent {
            Some(parent) => {
                let parent_path = path.parent().unwrap_or_else(ContentPath::root);
                Some(self.effective_of(parent, &parent_path, None)?)
            }
            None => None,
        };
        let default_type = match &parent_effective {
            Some(parent) => parent.default_type(name)?,
            None => None,
        };
        let effective = self.effective_of(after, path, default_type.as_deref())?;
        let validate = match &change.before {
            None => true,
            Some(before) => {
                let after_primary = self.primary_of(after, path)?;
                let before = before.template()?;
                let after = after.template()?;
                let mut before_mixins = before.mixin_types.clone();
                let mut after_mixins = after.mixin_types.clone();
                before_mixins.sort();
                after_mixins.sort();
                before.primary_type != after_primary || before_mixins != after_mixins
            }
        };
        if validate {
            if let Some(parent) = &parent_effective
                && !parent.is_valid_child(name, &effective)?
            {
                return Err(violation(
                    path,
                    1,
                    format!(
                        "no matching definition found for child node {name} in {}",
                        parent.direct_names()
                    ),
                ));
            }
            return self.check_node_type_constraints(after, path, &effective);
        }
        let Some(before) = &change.before else {
            return Ok(());
        };
        let before_properties = before.properties()?;
        let after_properties = after.properties()?;
        for property in &after_properties {
            if !before_properties.iter().any(|old| old == property) {
                self.check_property(property, path, &effective)?;
            }
        }
        let mandatory = effective.mandatory_properties();
        for property in &before_properties {
            if mandatory.contains(&property.name)
                && !after_properties.iter().any(|new| new.name == property.name)
            {
                return Err(violation(
                    path,
                    22,
                    format!("mandatory property {} can not be removed", property.name),
                ));
            }
        }
        Ok(())
    }

    /// `checkNodeTypeConstraints`: the full validation of an added node or
    /// one whose types changed.
    fn check_node_type_constraints(
        &self,
        after: &NodeState<'_>,
        path: &ContentPath,
        effective: &EffectiveType<'provider>,
    ) -> EditResult<()> {
        // `enter` validates the after state the diff reported, not the
        // builder the default type went into: a node that only got its
        // `jcr:primaryType` from `TypeEditor` lacks it here (code 21),
        // as Oak 1.90.0 answers (task 1210, interop case I-8a).
        let mut mandatory = effective.mandatory_properties();
        for property in after.properties()? {
            mandatory.remove(&property.name);
            self.check_property(&property, path, effective)?;
        }
        if !mandatory.is_empty() {
            return Err(violation(
                path,
                21,
                format!(
                    "mandatory properties {mandatory:?} not found in a new node of type {}",
                    effective.direct_names()
                ),
            ));
        }
        let mut names: Vec<String> = after
            .child_node_entries()?
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        for child in effective.mandatory_child_nodes() {
            match names.iter().position(|name| *name == child) {
                Some(position) => {
                    names.remove(position);
                }
                None => {
                    return Err(violation(
                        path,
                        25,
                        format!(
                            "mandatory child node {child} not found in a new node of type {}",
                            effective.direct_names()
                        ),
                    ));
                }
            }
        }
        for name in names {
            if name.starts_with(':') {
                continue;
            }
            let Some(child) = after.child_node(&name)? else {
                continue;
            };
            let child_path = path.stored_child(&name);
            let default_type = effective.default_type(&name)?;
            // `checkNodeTypeConstraints` reads the child from the node's
            // after state, before any default is written for it: a child
            // without a primary type fails with code 1 here, reported or
            // not.
            let child_template = child.template()?;
            let child_effective = EffectiveType::resolve(
                self.registry,
                &child_path,
                child_template.primary_type.as_deref(),
                &child_template.mixin_types,
                default_type.as_deref(),
            )?;
            if !effective.is_valid_child(&name, &child_effective)? {
                return Err(violation(
                    &child_path,
                    25,
                    format!(
                        "unexpected child node {name} in {}",
                        effective.direct_names()
                    ),
                ));
            }
        }
        Ok(())
    }

    /// `checkPropertyTypeConstraints`.
    fn check_property(
        &self,
        property: &PropertyState,
        path: &ContentPath,
        effective: &EffectiveType<'provider>,
    ) -> EditResult<()> {
        if property.name.starts_with(':') {
            return Ok(());
        }
        let Some(definition) = effective.definition(property)? else {
            return Err(violation(
                path,
                4,
                format!(
                    "no matching property definition found for {}",
                    property.name
                ),
            ));
        };
        if property.name == "jcr:uuid" && effective.is_node_type("mix:referenceable") {
            let valid = match &property.values {
                PropertyValues::Single(value) => is_valid_uuid(&value_text(value)),
                PropertyValues::Multiple(values) => values
                    .first()
                    .is_some_and(|value| is_valid_uuid(&value_text(value))),
            };
            if !valid {
                return Err(violation(
                    path,
                    12,
                    "invalid UUID value in the jcr:uuid property",
                ));
            }
            return Ok(());
        }
        let required = definition
            .required_type
            .clone()
            .unwrap_or_else(|| "UNDEFINED".to_owned());
        if required.eq_ignore_ascii_case("undefined") {
            return Ok(());
        }
        if !required.eq_ignore_ascii_case(type_name(property.property_type)) {
            return Err(violation(
                path,
                55,
                format!(
                    "required property type {required} in {} does not match {}",
                    property.name,
                    type_name(property.property_type)
                ),
            ));
        }
        self.check_value_constraints(&definition, property, path)
    }

    /// `checkValueConstraints` (§9): passes when any constraint accepts
    /// any one value, as Oak's loop does.
    fn check_value_constraints(
        &self,
        definition: &PropertyDefinition,
        property: &PropertyState,
        path: &ContentPath,
    ) -> EditResult<()> {
        let constraints = definition.value_constraints.clone().unwrap_or_default();
        match values_satisfy_with(property, &constraints, self.data_store) {
            Ok(true) => Ok(()),
            Ok(false) => Err(violation(
                path,
                5,
                format!("value constraint violation in {}", property.name),
            )),
            Err(ConstraintError::Oak(details)) => Err(EditError::rule(
                "TypeEditor",
                path.as_str(),
                format!("{}: {details}", property.name),
            )),
            Err(ConstraintError::Unsupported(details)) => Err(EditError::rule(
                "R-type-constraint",
                path.as_str(),
                format!("{}: {details}", property.name),
            )),
            Err(ConstraintError::ExternalBlobStore(details)) => Err(EditError::rule(
                "R-external-blob-store",
                path.as_str(),
                format!("{}: {details}", property.name),
            )),
        }
    }
}
