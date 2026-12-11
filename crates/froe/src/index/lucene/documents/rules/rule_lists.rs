//! The lists `collectPropConfigs` fills beside a rule's definitions:
//! `syncProps`, `nullCheckEnabledProperties`,
//! `notNullCheckEnabledProperties` and `similarityProperties`.

use std::collections::BTreeMap;

use super::{PropertyDefinition, fold_case};
use crate::index::IndexError;
use crate::index::lucene::documents::relative_includes;

/// A synchronous `nodeTypeIndex` rule keeps a `:property-index` plan
/// 0010's reindex does not build.
pub(super) fn synchronous_node_type_rule(
    definition_path: &str,
    node_type_name: &str,
) -> IndexError {
    IndexError::UnsupportedDefinition {
        definition_path: definition_path.to_owned(),
        feature: format!(
            "the rule {node_type_name} of a nodeTypeIndex definition is synchronous, which Oak \
             keeps a :property-index for"
        ),
    }
}

/// `syncProps` of a `nodeTypeIndex` rule: `syncProps.add(pdpt);
/// syncProps.add(pdmixin);` when the rule is synchronous.
pub(super) fn node_type_sync_properties(
    properties: &BTreeMap<String, PropertyDefinition>,
    synchronous_rule: bool,
) -> Vec<PropertyDefinition> {
    if !synchronous_rule {
        return Vec::new();
    }
    [
        relative_includes::PRIMARY_TYPE,
        relative_includes::MIXIN_TYPES,
    ]
    .into_iter()
    .filter_map(|name| properties.get(&fold_case(name)).cloned())
    .collect()
}

/// `ensureNodeTypeIndexingIsConsistent(propDefns, syncProps)` after
/// `collectPropConfigs`' loop, returning `syncProps`: every definition
/// created outside a function with `sync`, in tree order, then the
/// `jcr:mixinTypes` definition the call added, whatever its `sync`.
pub(super) fn ensure_node_type_indexing(
    properties: &mut BTreeMap<String, PropertyDefinition>,
    created: &[PropertyDefinition],
) -> Vec<PropertyDefinition> {
    let mut sync_properties: Vec<PropertyDefinition> = created
        .iter()
        .filter(|definition| definition.sync)
        .cloned()
        .collect();
    let mixin_key = fold_case(relative_includes::MIXIN_TYPES);
    let had_mixin = properties.contains_key(&mixin_key);
    relative_includes::ensure_node_type_indexing_is_consistent(properties);
    if !had_mixin {
        sync_properties.extend(properties.get(&mixin_key).cloned());
    }
    sync_properties
}

/// `nullCheckEnabledProperties`, `notNullCheckEnabledProperties` and
/// `similarityProperties`, each in the order the definitions were created.
pub(super) fn created_lists(
    created: Vec<PropertyDefinition>,
) -> (
    Vec<PropertyDefinition>,
    Vec<PropertyDefinition>,
    Vec<PropertyDefinition>,
) {
    let similarity_properties = created
        .iter()
        .filter(|definition| definition.use_in_similarity)
        .cloned()
        .collect();
    let null_checked = created
        .iter()
        .filter(|definition| definition.null_check_enabled)
        .cloned()
        .collect();
    let not_null_checked = created
        .into_iter()
        .filter(|definition| definition.not_null_check_enabled)
        .collect();
    (null_checked, not_null_checked, similarity_properties)
}
