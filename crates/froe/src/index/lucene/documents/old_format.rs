//! The indexing rules Oak synthesizes for a definition in the old format —
//! one without an `indexRules` child.
//!
//! `oak-search` 1.90.0, `IndexDefinition.createIndexRules`: the flat
//! `declaringNodeTypes`, `includePropertyNames`, `excludePropertyNames`
//! and `orderedProps`, with `fulltextEnabled` and
//! `oak.experimental.storage`, become one rule per declaring type, every
//! rule holding the same `properties` list. `updateDefinition` then writes
//! that `indexRules` node into the definition in the same commit
//! (`write-index-lifecycle.md` §6.6), so what this module computes is
//! persisted — order included:
//!
//! * the four multi-valued settings are read through
//!   `Set.copyOf(SetUtils.toSet(getValue(STRINGS)))`, whose iteration order
//!   is salted per JVM (`java_hash::immutable_set`); the rule order and the
//!   `indexRules` `:childOrder` are that order;
//! * the property names are collected into a `HashSet` — the includes, the
//!   lower-cased excludes, the ordered names, then every leaf child of the
//!   definition's `properties` node not already present — and listed in
//!   that set's iteration order, the catch-all `^[^\/]*$` appended when the
//!   definition is fulltext-enabled and names no include;
//! * a relative name and the catch-all are given the node name `prop<i>`,
//!   `i` counting those two kinds alone; every other name is its own node
//!   name;
//! * each property node gets `name` and the flags of its kind, and then
//!   **every** property of the definition's `properties/<name>` node (a
//!   relative name walks one element per step) is copied over them — the
//!   node's own `jcr:primaryType` and `name` included.

use crate::content::node::{NodeState, PropertyState};
use crate::index::lucene::documents::config_util::Reader;
use crate::index::lucene::documents::name_pattern::is_relative_property;
use crate::index::{IndexResult, converting_strings};
use crate::java_hash::JavaHashSet;
use crate::java_hash::immutable_set;

/// `FulltextIndexConstants.REGEX_ALL_PROPS`.
pub const ALL_PROPERTIES: &str = "^[^\\/]*$";

/// `JcrConstants.NT_BASE`.
const NODE_TYPE_BASE: &str = "nt:base";

/// The properties `IndexDefinition.updateDefinition` removes from the
/// definition when it writes the synthesized rules, in its order.
pub const REMOVED_PROPERTIES: [&str; 5] = [
    "declaringNodeTypes",
    "includePropertyNames",
    "excludePropertyNames",
    "orderedProps",
    "fulltextEnabled",
];

/// `FulltextIndexConstants.PROP_NODE`, the child `updateDefinition`
/// removes.
pub const PROPERTIES_CHILD: &str = "properties";

/// The `indexRules` node `createIndexRules` builds.
#[derive(Clone, Debug)]
pub struct OldFormatRules<'provider> {
    /// One rule per declaring type, in the immutable set's order — which is
    /// also the `:childOrder` of `indexRules`.
    pub node_types: Vec<String>,
    /// The definition's own `includePropertyTypes`, copied onto every rule
    /// as it is stored; `None` writes the `STRING` `all`.
    pub include_property_types: Option<PropertyState>,
    /// The property nodes every rule's `properties` holds, in order — which
    /// is also that node's `:childOrder`.
    pub properties: Vec<SynthesizedProperty<'provider>>,
}

/// One synthesized `properties/<node name>` child.
#[derive(Clone, Debug)]
pub struct SynthesizedProperty<'provider> {
    /// The child's name.
    pub node_name: String,
    /// The `name` property: the property name or pattern it covers.
    pub name: String,
    /// The `BOOLEAN` settings of its kind, in the order Oak sets them.
    pub settings: Vec<(&'static str, bool)>,
    /// The definition's `properties/<name>` node whose every property is
    /// copied over the synthesized ones.
    pub copied_from: Option<NodeState<'provider>>,
}

impl OldFormatRules<'_> {
    /// Whether a rule for `node_type` carries `inherited = false`: every
    /// rule but `nt:base`'s does.
    #[must_use]
    pub fn is_not_inherited(node_type: &str) -> bool {
        node_type != NODE_TYPE_BASE
    }
}

/// `IndexDefinition.createIndexRules(defn)`.
///
/// # Errors
///
/// Propagates the reads; a `fulltextEnabled` or `oak.experimental.storage`
/// that `ConfigUtil.getOptionalValue` cannot read as one `BOOLEAN` is the
/// `IllegalStateException` the definition's constructor rethrows.
pub fn create_index_rules<'provider>(
    definition: &NodeState<'provider>,
    definition_path: &str,
) -> IndexResult<OldFormatRules<'provider>> {
    let reader = Reader::constructor(definition_path);
    let declaring_node_types = multi_property(definition, "declaringNodeTypes")?;
    let includes = multi_property(definition, "includePropertyNames")?;
    let excludes = lower_cased(&multi_property(definition, "excludePropertyNames")?);
    let ordered = multi_property(definition, "orderedProps")?;
    let fulltext_enabled = reader.boolean(definition, "fulltextEnabled", true)?;
    let storage_enabled = reader.boolean(definition, "oak.experimental.storage", true)?;
    let properties_node = definition.child_node(PROPERTIES_CHILD)?;

    let node_types = if declaring_node_types.is_empty() {
        vec![NODE_TYPE_BASE.to_owned()]
    } else {
        declaring_node_types
    };

    let mut names = JavaHashSet::new();
    for name in includes.iter().chain(&excludes).chain(&ordered) {
        names.insert(name.clone());
    }
    if let Some(properties_node) = &properties_node {
        for (child_name, child) in properties_node.child_node_entries()? {
            if !names.contains(&child_name) && child.child_node_entries()?.is_empty() {
                names.insert(child_name);
            }
        }
    }
    let mut property_names: Vec<String> = names.iter().map(str::to_owned).collect();
    if fulltext_enabled && includes.is_empty() {
        property_names.push(ALL_PROPERTIES.to_owned());
    }

    let mut properties = Vec::with_capacity(property_names.len());
    let mut generated = 0_usize;
    for name in property_names {
        let include_all = name == ALL_PROPERTIES;
        let node_name = if include_all || is_relative_property(&name) {
            let node_name = format!("prop{generated}");
            generated += 1;
            node_name
        } else {
            name.clone()
        };
        let mut settings = Vec::new();
        if excludes.contains(&name) {
            settings.push(("index", false));
        } else if fulltext_enabled {
            settings.push(("analyzed", true));
            settings.push(("nodeScopeIndex", true));
            settings.push(("useInExcerpt", storage_enabled));
            settings.push(("propertyIndex", false));
        } else {
            settings.push(("propertyIndex", true));
            if ordered.contains(&name) {
                settings.push(("ordered", true));
            }
        }
        let copied_from = if include_all {
            settings.push(("isRegexp", true));
            None
        } else {
            property_definition_node(properties_node.as_ref(), &name)?
        };
        properties.push(SynthesizedProperty {
            node_name,
            name,
            settings,
            copied_from,
        });
    }

    Ok(OldFormatRules {
        node_types,
        include_property_types: definition.property("includePropertyTypes")?,
        properties,
    })
}

/// `getMultiProperty`: `Set.copyOf(SetUtils.toSet(getValue(STRINGS)))`,
/// in the salt-0 iteration order.
fn multi_property(definition: &NodeState<'_>, name: &str) -> IndexResult<Vec<String>> {
    let values = converting_strings(definition.property(name)?.as_ref());
    let mut set = JavaHashSet::new();
    for value in values {
        set.insert(value);
    }
    Ok(immutable_set::copy_of(&set))
}

/// `toLowerCase(Set)`: each value lower-cased in `Locale.ENGLISH` into a
/// `HashSet`, then `Set.copyOf`.
fn lower_cased(values: &[String]) -> Vec<String> {
    let mut set = JavaHashSet::new();
    for value in values {
        set.insert(value.to_lowercase());
    }
    immutable_set::copy_of(&set)
}

/// `getPropDefnNode`: `properties/<name>`, or for a relative name the walk
/// down `properties` one element at a time.
fn property_definition_node<'provider>(
    properties_node: Option<&NodeState<'provider>>,
    name: &str,
) -> IndexResult<Option<NodeState<'provider>>> {
    let Some(properties_node) = properties_node else {
        return Ok(None);
    };
    if !is_relative_property(name) {
        return Ok(properties_node.child_node(name)?);
    }
    let mut node = *properties_node;
    for element in name.split('/') {
        match node.child_node(element)? {
            Some(child) => node = child,
            None => return Ok(None),
        }
    }
    Ok(Some(node))
}
