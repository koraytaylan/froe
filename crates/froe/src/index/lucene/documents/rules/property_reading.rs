//! [`PropertyDefinition`]'s reading: one `properties/<name>` child, in the
//! order Oak's own `PropertyDefinition` constructor reads it.

use super::{DEFAULT_BOOST, DEFAULT_PROPERTY_WEIGHT, PropertyDefinition};
use crate::content::node::NodeState;
use crate::index::lucene::documents::config_util::{Reader, supported_types};
use crate::index::lucene::documents::name_pattern::{ancestors_of, is_relative_property};
use crate::index::value_pattern::ValuePattern;
use crate::index::{IndexError, IndexResult, IndexWarning, strict_string};

impl PropertyDefinition {
    /// Reads one `properties/<name>` child, in the order Oak's own
    /// constructor reads it — the order matters, because `index` gates
    /// almost everything after it and `boost` forces `analyzed` on.
    ///
    /// # Errors
    ///
    /// Propagates the property reads, and refuses a construct this plan
    /// does not port.
    pub fn read(
        definition_path: &str,
        node_name: &str,
        node: &NodeState<'_>,
        warnings: &mut Vec<IndexWarning>,
    ) -> IndexResult<Self> {
        for unsupported in [
            "function",
            "dynamicBoost",
            "useInSimilarity",
            "similarityTags",
        ] {
            if node.property(unsupported)?.is_some() {
                return Err(IndexError::UnsupportedDefinition {
                    definition_path: definition_path.to_owned(),
                    feature: format!("the property definition {node_name} sets {unsupported}"),
                });
            }
        }
        Self::read_unrestricted(definition_path, node_name, node, warnings)
    }

    /// [`Self::read`] as the synchronous editor of a definition without
    /// `async` reads it: `function`, `dynamicBoost`, `useInSimilarity` and
    /// `similarityTags` are all built there.
    ///
    /// # Errors
    ///
    /// As [`Self::read_unrestricted`].
    pub fn read_for_synchronous_editor(
        definition_path: &str,
        node_name: &str,
        node: &NodeState<'_>,
        warnings: &mut Vec<IndexWarning>,
    ) -> IndexResult<Self> {
        Self::read_unrestricted(definition_path, node_name, node, warnings)
    }

    /// [`Self::read`] without its refusals of what only a document carries
    /// (`function`, `dynamicBoost`, `useInSimilarity`, `similarityTags`),
    /// which is what the synchronous editor's callback reads.
    ///
    /// # Errors
    ///
    /// Propagates the property reads; [`IndexError::DefinitionRejected`]
    /// and [`IndexError::ValuePatternFailed`] where Oak's own constructor
    /// throws.
    pub fn read_unrestricted(
        definition_path: &str,
        node_name: &str,
        node: &NodeState<'_>,
        warnings: &mut Vec<IndexWarning>,
    ) -> IndexResult<Self> {
        let reader = Reader::constructor(definition_path);
        let is_regexp = reader.boolean(node, "isRegexp", false)?;
        // `getNamePropertyValue`: `getValue(Type.STRING)`, converting.
        let name = reader
            .string(node, "name")?
            .unwrap_or_else(|| node_name.to_owned());
        let relative = is_relative_property(&name);
        let boost = reader.float(node, "boost", DEFAULT_BOOST)?;
        let weight = reader.long(node, "weight", DEFAULT_PROPERTY_WEIGHT)?;
        // `getOptionalValue`, not `…IfIndexed`: an unindexed definition
        // keeps it.
        let dynamic_boost = reader.boolean(node, "dynamicBoost", false)?;
        let index = reader.boolean(node, "index", true)?;
        // Everything below is `getOptionalValueIfIndexed`: an unindexed
        // definition reads as false however it is written.
        let if_indexed = |name: &str, default: bool| -> IndexResult<bool> {
            if index {
                reader.boolean(node, name, default)
            } else {
                Ok(false)
            }
        };
        // An explicit boost means the field MUST be analyzed, whatever
        // `analyzed` says.
        let analyzed = if node.property("boost")?.is_some() {
            true
        } else {
            if_indexed("analyzed", false)?
        };
        let unique = if_indexed("unique", false)?;
        let sync = unique || if_indexed("sync", false)?;
        let null_check_enabled = if_indexed("nullCheckEnabled", false)?;
        if null_check_enabled && is_regexp {
            // `PropertyDefinition.validate` throws, so Oak cannot load the
            // definition at all.
            return Err(IndexError::DefinitionRejected {
                definition_path: definition_path.to_owned(),
                exception: "IllegalStateException".to_owned(),
                details: format!(
                    "nullCheckEnabled can be set to true for property definition using regular \
                     expression (the property definition {node_name})"
                ),
            });
        }
        let value_pattern = ValuePattern::from_definition(node, definition_path, warnings)?;
        if let Some(error) = value_pattern.compile_error() {
            // `ValuePattern`'s constructor compiles unguarded, so Oak cannot
            // build the definition: `PatternSyntaxException`.
            return Err(IndexError::ValuePatternFailed {
                definition_path: definition_path.to_owned(),
                pattern: value_pattern
                    .regular_expression()
                    .unwrap_or_default()
                    .to_owned(),
                reason: error.to_string(),
            });
        }
        Ok(Self {
            node_name: node_name.to_owned(),
            ancestors: ancestors_of(&name),
            name,
            is_regexp,
            relative,
            index,
            property_index: sync || if_indexed("propertyIndex", false)?,
            analyzed,
            node_scope_index: if_indexed("nodeScopeIndex", false)?,
            ordered: if_indexed("ordered", false)?,
            use_in_excerpt: if_indexed("useInExcerpt", false)?,
            use_in_suggest: if_indexed("useInSuggest", false)?,
            use_in_spellcheck: if_indexed("useInSpellcheck", false)?,
            facet: if_indexed("facets", false)?,
            null_check_enabled,
            not_null_check_enabled: if_indexed("notNullCheckEnabled", false)?,
            exclude_from_aggregation: if_indexed("excludeFromAggregation", false)?,
            boost,
            weight,
            declared_type: strict_string(node.property("type")?.as_ref()).map(str::to_owned),
            // `PropertyDefinition.includedPropertyTypes`, which is the
            // definition's **own** `oak.experimental.includePropertyTypes`
            // with a default of every type — not the rule's list, and not
            // the index definition's.
            included_property_types: supported_types(
                node.property("oak.experimental.includePropertyTypes")?
                    .as_ref(),
            ),
            unique,
            sync,
            value_pattern,
            dynamic_boost,
            use_in_similarity: if_indexed("useInSimilarity", false)?,
            similarity_rerank: if_indexed("similarityRerank", true)?,
            similarity_tags: if_indexed("similarityTags", false)?,
            // `convertToPolishNotation(getOptionalValue(defn, "function",
            // null))`, which the rule's reading fills in: its parse throws
            // where the definition's reading does not.
            function: None,
        })
    }
}
