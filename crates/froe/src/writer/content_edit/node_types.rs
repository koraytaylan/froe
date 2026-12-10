//! The compiled node-type registry Oak keeps under
//! `/jcr:system/jcr:nodeTypes`, read the way `TypeEditor` and `TreeUtil`
//! read it (specification §5.1.1).
//!
//! Each type node carries its supertypes' definitions merged in, so one
//! type node answers for itself: `rep:supertypes`, `rep:primarySubtypes`,
//! `rep:mixinSubtypes`, `rep:mandatoryProperties`,
//! `rep:mandatoryChildNodes`, and the definitions under
//! `rep:namedPropertyDefinitions`, `rep:residualPropertyDefinitions`,
//! `rep:namedChildNodeDefinitions` and `rep:residualChildNodeDefinitions`.
//! Every flag is read strictly — a `jcr:isMixin` stored as anything but a
//! single `BOOLEAN` is false — because that is how Oak reads them.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use crate::content::node::{NodeState, PropertyState, PropertyValues};
use crate::content::property::{PropertyType, PropertyValue};
use crate::error::Result;
use crate::index::{strict_boolean, strict_name, strict_names};

/// One property definition, as `TypeRegistration` compiled it.
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors the compiled definition's boolean flags one to one"
)]
#[derive(Clone, Debug)]
pub(crate) struct PropertyDefinition {
    /// The definition's key: the required type's name, `S` appended when
    /// multiple (`STRING`, `STRINGS`, `UNDEFINED`, `BINARIES`, …).
    pub(crate) key: String,
    /// `jcr:requiredType`, read converting to a string.
    pub(crate) required_type: Option<String>,
    /// `jcr:multiple`.
    pub(crate) multiple: bool,
    /// `jcr:mandatory`.
    pub(crate) mandatory: bool,
    /// `jcr:autoCreated`.
    pub(crate) autocreated: bool,
    /// `jcr:protected`.
    pub(crate) protected: bool,
    /// `jcr:valueConstraints`, when present.
    pub(crate) value_constraints: Option<Vec<String>>,
    /// `jcr:defaultValues`, when present.
    pub(crate) default_values: Option<PropertyState>,
    /// `rep:declaringNodeType`: the type that declares the definition — the
    /// type holding it when the compiled definition does not say.
    pub(crate) declaring_type: String,
}

/// One child-node definition: one per required primary type.
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors the compiled definition's boolean flags one to one"
)]
#[derive(Clone, Debug)]
pub(crate) struct ChildDefinition {
    /// The required primary type the definition is keyed by.
    pub(crate) required_type: String,
    /// `jcr:defaultPrimaryType`.
    pub(crate) default_primary_type: Option<String>,
    /// `jcr:sameNameSiblings`.
    pub(crate) same_name_siblings: bool,
    /// `jcr:mandatory`.
    pub(crate) mandatory: bool,
    /// `jcr:autoCreated`.
    pub(crate) autocreated: bool,
    /// `jcr:protected`.
    pub(crate) protected: bool,
}

/// What a type node says about itself.
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors the compiled definition's boolean flags one to one"
)]
#[derive(Debug)]
pub(crate) struct NodeType<'provider> {
    /// The type's name.
    pub(crate) name: String,
    /// `jcr:isMixin`.
    pub(crate) is_mixin: bool,
    /// `jcr:isAbstract`.
    pub(crate) is_abstract: bool,
    /// `jcr:hasOrderableChildNodes`.
    pub(crate) orderable: bool,
    /// `rep:supertypes`: every supertype, transitively.
    pub(crate) supertypes: Vec<String>,
    /// `rep:primarySubtypes`.
    pub(crate) primary_subtypes: Vec<String>,
    /// `rep:mixinSubtypes`.
    pub(crate) mixin_subtypes: Vec<String>,
    /// `rep:mandatoryProperties`.
    pub(crate) mandatory_properties: Vec<String>,
    /// `rep:mandatoryChildNodes`.
    pub(crate) mandatory_child_nodes: Vec<String>,
    /// `rep:protectedProperties`: the names of protected named property
    /// definitions.
    pub(crate) protected_properties: Vec<String>,
    /// `rep:protectedChildNodes`: the names of protected named child-node
    /// definitions.
    pub(crate) protected_child_nodes: Vec<String>,
    /// `rep:hasProtectedResidualProperties`.
    pub(crate) has_protected_residual_properties: bool,
    /// `rep:hasProtectedResidualChildNodes`.
    pub(crate) has_protected_residual_child_nodes: bool,
    node: NodeState<'provider>,
    /// The order the in-memory registry iterates this type's definition
    /// lists, when it is that registry being read.
    definition_orders: Option<BTreeMap<String, Vec<String>>>,
}

/// The order `TypeRegistration`'s in-memory registry iterates each type's
/// definition lists (`write-registration-and-blobs.md` §3.4): by type
/// name, then by list — `rep:residualChildNodeDefinitions`,
/// `rep:namedChildNodeDefinitions/<name>`, `rep:residualPropertyDefinitions`
/// or `rep:namedPropertyDefinitions/<escaped name>` — the keys (required
/// types).
pub(crate) type DefinitionOrders = BTreeMap<String, BTreeMap<String, Vec<String>>>;

/// The named child-node definition list of `name`, as a
/// [`DefinitionOrders`] list.
pub(crate) fn named_children_list(name: &str) -> String {
    format!("rep:namedChildNodeDefinitions/{name}")
}

/// The residual child-node definition list, as a [`DefinitionOrders`] list.
pub(crate) const RESIDUAL_CHILDREN_LIST: &str = "rep:residualChildNodeDefinitions";

/// The named property definition list of the escaped name `escaped`, as a
/// [`DefinitionOrders`] list.
pub(crate) fn named_properties_list(escaped: &str) -> String {
    format!("rep:namedPropertyDefinitions/{escaped}")
}

/// The residual property definition list, as a [`DefinitionOrders`] list.
pub(crate) const RESIDUAL_PROPERTIES_LIST: &str = "rep:residualPropertyDefinitions";

impl<'provider> NodeType<'provider> {
    /// The compiled type node itself, which the version code reads its
    /// declared supertypes and definitions from (`write-versioning.md`
    /// §1.2).
    pub(crate) fn type_node(&self) -> &NodeState<'provider> {
        &self.node
    }

    /// Whether this type is `name` or has it as a supertype.
    pub(crate) fn is_node_type(&self, name: &str) -> bool {
        self.name == name || self.supertypes.iter().any(|supertype| supertype == name)
    }

    /// The named property definitions for `name` (`jcr:uuid` and the type
    /// properties under their escaped names), in stored order — or the
    /// in-memory registry's.
    pub(crate) fn named_property_definitions(&self, name: &str) -> Result<Vec<PropertyDefinition>> {
        let escaped = match name {
            "jcr:primaryType" => "rep:primaryType",
            "jcr:mixinTypes" => "rep:mixinTypes",
            "jcr:uuid" => "rep:uuid",
            other => other,
        };
        let definitions = match self.node.child_node("rep:namedPropertyDefinitions")? {
            Some(named) => match named.child_node(escaped)? {
                Some(definitions) => property_definitions(&definitions, &self.name)?,
                None => Vec::new(),
            },
            None => Vec::new(),
        };
        Ok(
            self.in_order(definitions, &named_properties_list(escaped), |definition| {
                &definition.key
            }),
        )
    }

    /// Every named property definition, by stored (unescaped) name.
    pub(crate) fn all_named_property_definitions(
        &self,
    ) -> Result<Vec<(String, Vec<PropertyDefinition>)>> {
        let Some(named) = self.node.child_node("rep:namedPropertyDefinitions")? else {
            return Ok(Vec::new());
        };
        let mut all = Vec::new();
        for (escaped, definitions) in named.child_node_entries()? {
            let name = match escaped.as_str() {
                "rep:primaryType" => "jcr:primaryType".to_owned(),
                "rep:mixinTypes" => "jcr:mixinTypes".to_owned(),
                "rep:uuid" => "jcr:uuid".to_owned(),
                _ => escaped,
            };
            all.push((name, property_definitions(&definitions, &self.name)?));
        }
        Ok(all)
    }

    /// The residual property definitions.
    pub(crate) fn residual_property_definitions(&self) -> Result<Vec<PropertyDefinition>> {
        let definitions = match self.node.child_node("rep:residualPropertyDefinitions")? {
            Some(residual) => property_definitions(&residual, &self.name)?,
            None => Vec::new(),
        };
        Ok(
            self.in_order(definitions, RESIDUAL_PROPERTIES_LIST, |definition| {
                &definition.key
            }),
        )
    }

    /// The named child-node definitions for `name`.
    pub(crate) fn named_child_definitions(&self, name: &str) -> Result<Vec<ChildDefinition>> {
        let definitions = match self.node.child_node("rep:namedChildNodeDefinitions")? {
            Some(named) => match named.child_node(name)? {
                Some(definitions) => child_definitions(&definitions)?,
                None => Vec::new(),
            },
            None => Vec::new(),
        };
        Ok(
            self.in_order(definitions, &named_children_list(name), |definition| {
                &definition.required_type
            }),
        )
    }

    /// `definitions` in the in-memory registry's order of `list`, when
    /// that is the registry read; in stored order otherwise.
    fn in_order<Definition>(
        &self,
        mut definitions: Vec<Definition>,
        list: &str,
        key: impl Fn(&Definition) -> &String,
    ) -> Vec<Definition> {
        if let Some(order) = self
            .definition_orders
            .as_ref()
            .and_then(|orders| orders.get(list))
        {
            definitions.sort_by_key(|definition| {
                order
                    .iter()
                    .position(|candidate| candidate == key(definition))
                    .unwrap_or(usize::MAX)
            });
        }
        definitions
    }

    /// Every named child-node definition, by child name.
    pub(crate) fn all_named_child_definitions(
        &self,
    ) -> Result<Vec<(String, Vec<ChildDefinition>)>> {
        let Some(named) = self.node.child_node("rep:namedChildNodeDefinitions")? else {
            return Ok(Vec::new());
        };
        let mut all = Vec::new();
        for (name, definitions) in named.child_node_entries()? {
            all.push((name, child_definitions(&definitions)?));
        }
        Ok(all)
    }

    /// The residual child-node definitions.
    pub(crate) fn residual_child_definitions(&self) -> Result<Vec<ChildDefinition>> {
        let definitions = match self.node.child_node("rep:residualChildNodeDefinitions")? {
            Some(residual) => child_definitions(&residual)?,
            None => Vec::new(),
        };
        Ok(
            self.in_order(definitions, RESIDUAL_CHILDREN_LIST, |definition| {
                &definition.required_type
            }),
        )
    }
}

fn single_text(property: Option<&PropertyState>) -> Option<String> {
    match property.map(|property| &property.values) {
        Some(PropertyValues::Single(value)) => Some(value_text(value)),
        _ => None,
    }
}

/// A value converted to its string form, as `getValue(STRING)` would.
pub(crate) fn value_text(value: &PropertyValue) -> String {
    match value {
        PropertyValue::String(text)
        | PropertyValue::Date(text)
        | PropertyValue::Name(text)
        | PropertyValue::Path(text)
        | PropertyValue::Reference(text)
        | PropertyValue::WeakReference(text)
        | PropertyValue::Uri(text)
        | PropertyValue::Decimal(text) => text.clone(),
        PropertyValue::Long(number) => number.to_string(),
        PropertyValue::Double(number) => crate::content::property::double_to_text(*number),
        PropertyValue::Boolean(truth) => truth.to_string(),
        PropertyValue::Binary(_) => String::new(),
    }
}

fn texts(property: Option<&PropertyState>) -> Option<Vec<String>> {
    let property = property?;
    Some(match &property.values {
        PropertyValues::Single(value) => vec![value_text(value)],
        PropertyValues::Multiple(values) => values.iter().map(value_text).collect(),
    })
}

fn property_definitions(
    definitions: &NodeState<'_>,
    owner: &str,
) -> Result<Vec<PropertyDefinition>> {
    let mut all = Vec::new();
    for (key, definition) in definitions.child_node_entries()? {
        all.push(PropertyDefinition {
            key,
            required_type: single_text(definition.property("jcr:requiredType")?.as_ref()),
            multiple: strict_boolean(definition.property("jcr:multiple")?.as_ref()),
            mandatory: strict_boolean(definition.property("jcr:mandatory")?.as_ref()),
            autocreated: strict_boolean(definition.property("jcr:autoCreated")?.as_ref()),
            protected: strict_boolean(definition.property("jcr:protected")?.as_ref()),
            value_constraints: texts(definition.property("jcr:valueConstraints")?.as_ref()),
            default_values: definition.property("jcr:defaultValues")?,
            declaring_type: strict_name(definition.property("rep:declaringNodeType")?.as_ref())
                .unwrap_or(owner)
                .to_owned(),
        });
    }
    Ok(all)
}

fn child_definitions(definitions: &NodeState<'_>) -> Result<Vec<ChildDefinition>> {
    let mut all = Vec::new();
    for (required_type, definition) in definitions.child_node_entries()? {
        all.push(ChildDefinition {
            required_type,
            default_primary_type: strict_name(
                definition.property("jcr:defaultPrimaryType")?.as_ref(),
            )
            .map(str::to_owned),
            same_name_siblings: strict_boolean(
                definition.property("jcr:sameNameSiblings")?.as_ref(),
            ),
            mandatory: strict_boolean(definition.property("jcr:mandatory")?.as_ref()),
            autocreated: strict_boolean(definition.property("jcr:autoCreated")?.as_ref()),
            protected: strict_boolean(definition.property("jcr:protected")?.as_ref()),
        });
    }
    Ok(all)
}

/// The registry of one content root, read lazily and cached by name.
pub(crate) struct NodeTypeRegistry<'provider> {
    types: Option<NodeState<'provider>>,
    cache: RefCell<HashMap<String, Option<Rc<NodeType<'provider>>>>>,
    /// The in-memory registry's definition orders, when it is that
    /// registry this one stands for.
    orders: Option<DefinitionOrders>,
}

impl<'provider> NodeTypeRegistry<'provider> {
    /// The registry under `content_root`'s `/jcr:system/jcr:nodeTypes`;
    /// empty when there is none.
    pub(crate) fn new(content_root: &NodeState<'provider>) -> Result<Self> {
        let types = match content_root.child_node("jcr:system")? {
            Some(system) => system.child_node("jcr:nodeTypes")?,
            None => None,
        };
        Ok(Self {
            types,
            cache: RefCell::new(HashMap::new()),
            orders: None,
        })
    }

    /// This registry, standing for the one `TypeRegistration.apply` has
    /// just rebuilt in memory: its definition lists iterate in `orders`.
    pub(crate) fn with_orders(self, orders: DefinitionOrders) -> Self {
        Self {
            orders: Some(orders),
            cache: RefCell::new(HashMap::new()),
            ..self
        }
    }

    /// The registry `TypeRegistration.apply` has just rebuilt in memory,
    /// whose content is the compiled registry under `content_root` and
    /// whose definition lists iterate in `orders`.
    pub(crate) fn in_memory(
        content_root: &NodeState<'provider>,
        orders: DefinitionOrders,
    ) -> Result<Self> {
        Ok(Self {
            orders: Some(orders),
            ..Self::new(content_root)?
        })
    }

    /// The type named `name`, if registered.
    pub(crate) fn get(&self, name: &str) -> Result<Option<Rc<NodeType<'provider>>>> {
        if let Some(cached) = self.cache.borrow().get(name) {
            return Ok(cached.clone());
        }
        let loaded = match &self.types {
            Some(types) => match types.child_node(name)? {
                Some(node) => {
                    let mut loaded = load(name, node)?;
                    loaded.definition_orders = self
                        .orders
                        .as_ref()
                        .map(|orders| orders.get(name).cloned().unwrap_or_default());
                    Some(Rc::new(loaded))
                }
                None => None,
            },
            None => None,
        };
        self.cache
            .borrow_mut()
            .insert(name.to_owned(), loaded.clone());
        Ok(loaded)
    }

    /// Whether a node of primary type `primary` gets `:childOrder` when
    /// `TreeUtil.addChild` creates it: the primary type's own flag, never
    /// a mixin's.
    pub(crate) fn primary_is_orderable(&self, primary: Option<&str>) -> Result<bool> {
        match primary {
            Some(primary) => Ok(self
                .get(primary)?
                .is_some_and(|node_type| node_type.orderable)),
            None => Ok(false),
        }
    }

    /// `NodeImpl.isOrderable`/`checkOrderableChildNodes`: the primary type
    /// or any mixin has orderable child nodes.
    pub(crate) fn effective_is_orderable(
        &self,
        primary: Option<&str>,
        mixins: &[String],
    ) -> Result<bool> {
        if self.primary_is_orderable(primary)? {
            return Ok(true);
        }
        for mixin in mixins {
            if self
                .get(mixin)?
                .is_some_and(|node_type| node_type.orderable)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn load<'provider>(name: &str, node: NodeState<'provider>) -> Result<NodeType<'provider>> {
    let names = |property: &str| -> Result<Vec<String>> {
        Ok(strict_names(node.property(property)?.as_ref()).unwrap_or_default())
    };
    Ok(NodeType {
        name: name.to_owned(),
        is_mixin: strict_boolean(node.property("jcr:isMixin")?.as_ref()),
        is_abstract: strict_boolean(node.property("jcr:isAbstract")?.as_ref()),
        orderable: strict_boolean(node.property("jcr:hasOrderableChildNodes")?.as_ref()),
        supertypes: names("rep:supertypes")?,
        primary_subtypes: names("rep:primarySubtypes")?,
        mixin_subtypes: names("rep:mixinSubtypes")?,
        mandatory_properties: names("rep:mandatoryProperties")?,
        mandatory_child_nodes: names("rep:mandatoryChildNodes")?,
        protected_properties: names("rep:protectedProperties")?,
        protected_child_nodes: names("rep:protectedChildNodes")?,
        has_protected_residual_properties: strict_boolean(
            node.property("rep:hasProtectedResidualProperties")?
                .as_ref(),
        ),
        has_protected_residual_child_nodes: strict_boolean(
            node.property("rep:hasProtectedResidualChildNodes")?
                .as_ref(),
        ),
        node,
        definition_orders: None,
    })
}

/// The definition key of a property: its type's name, `S` appended when
/// multiple, as `TypeEditor` looks it up.
pub(crate) fn property_key(property_type: PropertyType, multiple: bool) -> String {
    let base = type_name(property_type);
    match (property_type, multiple) {
        (PropertyType::Binary, true) => "BINARIES".to_owned(),
        (_, true) => format!("{base}S"),
        (_, false) => base.to_owned(),
    }
}

/// Oak's upper-case type name (`PropertyType.nameFromValue`).
pub(crate) fn type_name(property_type: PropertyType) -> &'static str {
    match property_type {
        PropertyType::String => "STRING",
        PropertyType::Binary => "BINARY",
        PropertyType::Long => "LONG",
        PropertyType::Double => "DOUBLE",
        PropertyType::Date => "DATE",
        PropertyType::Boolean => "BOOLEAN",
        PropertyType::Name => "NAME",
        PropertyType::Path => "PATH",
        PropertyType::Reference => "REFERENCE",
        PropertyType::WeakReference => "WEAKREFERENCE",
        PropertyType::Uri => "URI",
        PropertyType::Decimal => "DECIMAL",
    }
}
