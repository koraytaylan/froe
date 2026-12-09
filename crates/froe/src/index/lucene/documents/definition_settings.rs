//! Every setting conversion Oak's `LuceneIndexDefinition` makes while it is
//! built, in the order it makes them, so that a definition Oak cannot
//! build fails here with the exception Oak fails with.
//!
//! Oak builds the definition whenever it needs an editor or an index node:
//! `LuceneIndexEditorProvider.getIndexEditor` for a synchronous or hybrid
//! commit and for the async cycle's reindex, and the index tracker's load.
//! `IndexUpdate` catches an `IllegalStateException` out of
//! `getIndexEditor` and skips the definition; anything else fails the
//! commit or the cycle.
//! froe's readers ([`super::rules::IndexingRules::read`] and
//! [`super::rules::IndexingRules::read_rules_only`]) call [`check`] before
//! anything else, so Oak's exception is named ahead of any construct froe
//! itself refuses.
//!
//! The order is `oak-lucene` `LuceneIndexDefinition(root, defn, path)`:
//! `IndexDefinition.determineIndexFormatVersion(defn)`, then
//! `IndexDefinition`'s constructor (selection policy, `nodeTypeIndex`,
//! `blobSize`, `collectAggregates`, `testMode`, `collectIndexRules` with
//! each `IndexingRule` and `PropertyDefinition` constructor, then the
//! definition-level settings), then `LuceneIndexDefinition`'s own
//! (`saveDirectoryListing`, `maxFieldLength`, `analyzers`, `codec`).
//! See `docs/analysis/lucene-oak-documents.md` §1.3.
//!
//! Reads that cannot throw (`getString`, `getStrings`, `getNames`,
//! `getValue(Type.STRINGS)`) are left out. Two failures that are not
//! conversions stay where froe already raises them, after this pass: a
//! `PatternSyntaxException` from `valueRegex`, `queryFilterRegex` or a
//! property's `valuePattern`, and the function parser's.

use std::collections::BTreeSet;

use crate::content::node::{NodeState, PropertyValues};
use crate::content::property::PropertyType;
use crate::index::lucene::documents::config_util::Reader;
use crate::index::lucene::documents::rules::fold_case;
use crate::index::lucene::writer::{REGISTERED_CODEC_NAMES, SegmentCodec};
use crate::index::{IndexError, IndexResult, children_in_tree_order, strict_string};

/// Fails where building Oak's definition from `definition` fails.
///
/// # Errors
///
/// [`crate::index::IndexError::DefinitionRejected`] naming Oak's
/// exception; [`crate::index::IndexError::UnsupportedDefinition`] for a
/// binary-valued setting.
pub fn check(definition: &NodeState<'_>, definition_path: &str) -> IndexResult<()> {
    let outside = Reader::outside(definition_path);
    format_version(definition, outside)?;
    let reader = Reader::constructor(definition_path);
    reader.string(definition, "selectionPolicy")?;
    let node_type_index = reader.boolean(definition, "nodeTypeIndex", false)?;
    reader.int(definition, "blobSize", 0)?;
    if !node_type_index && let Some(aggregates) = definition.child_node("aggregates")? {
        // `collectAggregates` walks `getChildNodeEntries`, not the tree.
        for (_, aggregate) in aggregates.child_node_entries()? {
            reader.int(&aggregate, "reaggregateLimit", 0)?;
            for (_, include) in aggregate.child_node_entries()? {
                reader.boolean(&include, "relativeNode", false)?;
            }
        }
    }
    let rules = definition.child_node("indexRules")?;
    if rules.is_none() {
        // `createIndexRules`, for a definition in the old format; froe
        // refuses that format afterwards.
        reader.boolean(definition, "fulltextEnabled", true)?;
        reader.boolean(definition, "oak.experimental.storage", true)?;
    }
    reader.boolean(definition, "testMode", false)?;
    if let Some(rules) = rules {
        for (name, rule) in children_in_tree_order(&rules)? {
            indexing_rule(&name, &rule, node_type_index, reader)?;
        }
    }
    definition_level(definition, reader)?;
    lucene_level(definition, outside)
}

/// `IndexDefinition.determineIndexFormatVersion`, which runs before the
/// constructor's `try`.
fn format_version(definition: &NodeState<'_>, reader: Reader<'_>) -> IndexResult<()> {
    let declared = match definition.property("compatVersion")? {
        Some(property) => Some(property),
        None => definition.property(":version")?,
    };
    if let Some(property) = declared {
        // `IndexFormatVersion.getVersion(Math.toIntExact(getValue(LONG)))`.
        let version = reader.direct_int(definition, &property)?;
        if !matches!(version, 1 | 2) {
            return Err(reader.reject((
                "IllegalArgumentException",
                Some(format!("Unknown version : {version}")),
            )));
        }
        return Ok(());
    }
    if definition.child_node(":data")?.is_none() {
        // `determineVersionForFreshIndex`: `fulltext.getValue(BOOLEAN)`.
        if let Some(fulltext) = definition.property("fulltextEnabled")? {
            reader.direct_boolean(definition, &fulltext)?;
        }
        return Ok(());
    }
    reader.boolean(definition, "fulltextEnabled", true)?;
    Ok(())
}

/// `new IndexingRule(name, config)`.
fn indexing_rule(
    name: &str,
    rule: &NodeState<'_>,
    node_type_index: bool,
    reader: Reader<'_>,
) -> IndexResult<()> {
    reader.float(rule, "boost", 1.0)?;
    reader.boolean(rule, "inherited", true)?;
    let mut null_checked = false;
    if node_type_index {
        reader.boolean(rule, "sync", false)?;
    } else if let Some(properties) = rule.child_node("properties")? {
        // `collectPropConfigs`: a child whose name a previous definition's
        // `name` already claimed is skipped unread.
        let mut claimed = BTreeSet::new();
        for (child_name, child) in children_in_tree_order(&properties)? {
            if claimed.contains(&fold_case(&child_name)) {
                continue;
            }
            let read = property_definition(&child_name, &child, reader)?;
            if read.has_function {
                // A function definition has "no other options".
                continue;
            }
            null_checked |= read.null_check_enabled;
            if !read.is_regexp {
                claimed.insert(fold_case(&read.name));
            }
        }
    }
    reader.boolean(rule, "indexNodeName", false)?;
    if name == "nt:base" && null_checked {
        // `validateRuleDefinition`, inside the constructor's `try`.
        return Err(reader.reject((
            "IllegalStateException",
            Some(
                "nt:base based rule cannot have a PropertyDefinition with nullCheckEnabled"
                    .to_owned(),
            ),
        )));
    }
    Ok(())
}

/// What `collectPropConfigs` needs back from a property definition.
struct PropertyRead {
    name: String,
    is_regexp: bool,
    has_function: bool,
    null_check_enabled: bool,
}

/// `new PropertyDefinition(rule, nodeName, defn)`.
fn property_definition(
    node_name: &str,
    node: &NodeState<'_>,
    reader: Reader<'_>,
) -> IndexResult<PropertyRead> {
    let is_regexp = reader.boolean(node, "isRegexp", false)?;
    let name = reader
        .string(node, "name")?
        .unwrap_or_else(|| node_name.to_owned());
    reader.float(node, "boost", 1.0)?;
    reader.int(node, "weight", 0)?;
    reader.boolean(node, "dynamicBoost", false)?;
    let index = reader.boolean(node, "index", true)?;
    let if_indexed = |setting: &str, default: bool| -> IndexResult<bool> {
        if index {
            reader.boolean(node, setting, default)
        } else {
            Ok(false)
        }
    };
    if_indexed("useInExcerpt", false)?;
    if_indexed("nodeScopeIndex", false)?;
    if node.property("boost")?.is_none() {
        if_indexed("analyzed", false)?;
    }
    if_indexed("ordered", false)?;
    if node.property("type")?.is_some() && strict_string(node.property("type")?.as_ref()).is_none()
    {
        // `getPropertyType`: `defn.getString("type")` answers null for
        // anything but a single STRING, and `PropertyType.valueFromName`
        // dereferences it; only `IllegalArgumentException` is caught.
        return Err(reader.reject((
            "NullPointerException",
            Some("Cannot invoke \"String.equals(Object)\" because \"name\" is null".to_owned()),
        )));
    }
    for setting in ["useInSuggest", "useInSpellcheck", "useInSimilarity"] {
        if_indexed(setting, false)?;
    }
    if_indexed("similarityRerank", true)?;
    if_indexed("similarityTags", false)?;
    let null_check_enabled = if_indexed("nullCheckEnabled", false)?;
    if_indexed("notNullCheckEnabled", false)?;
    if_indexed("excludeFromAggregation", false)?;
    reader.int(node, "similaritySearchDenseVectorSize", 0)?;
    if_indexed("facets", false)?;
    let has_function = reader.string(node, "function")?.is_some();
    // `unique || sync`, then `sync || propertyIndex`: each short-circuits.
    let sync = if_indexed("unique", false)? || if_indexed("sync", false)?;
    if !sync {
        if_indexed("propertyIndex", false)?;
    }
    if null_check_enabled && is_regexp {
        // `PropertyDefinition.validate`, inside the constructor's `try`.
        return Err(reader.reject((
            "IllegalStateException",
            Some(
                "nullCheckEnabled can be set to true for property definition using regular \
                 expression"
                    .to_owned(),
            ),
        )));
    }
    Ok(PropertyRead {
        name,
        is_regexp,
        has_function,
        null_check_enabled,
    })
}

/// The rest of `IndexDefinition`'s constructor, after the rules.
fn definition_level(definition: &NodeState<'_>, reader: Reader<'_>) -> IndexResult<()> {
    reader.boolean(definition, "evaluatePathRestrictions", false)?;
    reader.string(definition, "valueRegex")?;
    reader.string(definition, "queryFilterRegex")?;
    reader.string(definition, "functionName")?;
    reader.long(definition, "entryCount", 0)?;
    reader.int(definition, "maxFieldLength", 0)?;
    reader.double(definition, "costPerEntry", 0.0)?;
    reader.double(definition, "costPerExecution", 0.0)?;
    let tika = definition.child_node("tika")?;
    if let Some(types) = match &tika {
        Some(tika) => tika.child_node("mimeTypes")?,
        None => None,
    } {
        // `buildMimeTypeMap`: `getValue(Type.STRING)` read directly.
        for (_, child) in types.child_node_entries()? {
            for (_, mapping) in child.child_node_entries()? {
                if let Some(mapped) = mapping.property("mappedType")? {
                    reader.direct_string(&mapping, &mapped)?;
                }
            }
        }
    }
    if let Some(tika) = &tika {
        reader.int(tika, "maxExtractLength", 0)?;
    }
    let suggestion = definition.child_node("suggestion")?;
    let suggestion_node = suggestion.as_ref().unwrap_or(definition);
    reader.int(suggestion_node, "suggestUpdateFrequencyMinutes", 0)?;
    reader.int(definition, "reindexCount", 0)?;
    reader.boolean(suggestion_node, "suggestAnalyzed", false)?;
    if let Some(facets) = definition.child_node("facets")? {
        // `SecureFacetConfiguration.getMode`: a single BOOLEAN is read as
        // one, anything else through `getValue(Type.STRING)` directly.
        let mode = match facets.property("secure")? {
            Some(secure)
                if secure.property_type == PropertyType::Boolean
                    && matches!(secure.values, PropertyValues::Single(_)) =>
            {
                None
            }
            Some(secure) => Some(reader.direct_string(&facets, &secure)?),
            None => None,
        };
        if mode.as_deref() == Some("statistical") {
            reader.int(&facets, "sampleSize", 0)?;
        }
        reader.int(&facets, "topChildren", 0)?;
    }
    reader.string(definition, "useIfExists")?;
    reader.boolean(definition, "deprecated", false)?;
    reader.boolean(definition, "dynamicBoostLite", false)?;
    Ok(())
}

/// `LuceneIndexDefinition`'s constructor after `super(...)`, outside the
/// `try`; `createCodec` reads `codec` unless the consumer JVM sets
/// `oak.lucene.compressing-codec`.
fn lucene_level(definition: &NodeState<'_>, reader: Reader<'_>) -> IndexResult<()> {
    reader.boolean(definition, "saveDirectoryListing", true)?;
    reader.int(definition, "maxFieldLength", 0)?;
    if let Some(analyzers) = definition.child_node("analyzers")? {
        // `collectAnalyzers` builds every child first — one that throws
        // fails the definition — then reads `indexOriginalTerm`.
        if let Some(node) =
            super::custom_analyzers::read_analyzers(definition, reader.definition_path)?
        {
            super::custom_analyzers::build_default(&node, reader.definition_path)?;
        }
        reader.boolean(&analyzers, "indexOriginalTerm", false)?;
    }
    if let Some(name) = reader.string(definition, "codec")? {
        codec_for_name(&name, reader.definition_path)?;
    }
    Ok(())
}

/// `Codec.forName(name)`, which `createCodec` calls for an explicit `codec`
/// (`NamedSPILoader.lookup` in Lucene 4.7.2).
///
/// # Errors
///
/// Its `IllegalArgumentException` for a name `oak-lucene`'s registration
/// does not carry, worded as Lucene words it, with the registered names in
/// the order the image's JVM lists them.
pub(crate) fn codec_for_name(name: &str, definition_path: &str) -> IndexResult<SegmentCodec> {
    SegmentCodec::registered(name).ok_or_else(|| IndexError::DefinitionRejected {
        definition_path: definition_path.to_owned(),
        exception: "IllegalArgumentException".to_owned(),
        details: format!(
            "A SPI class of type org.apache.lucene.codecs.Codec with name '{name}' does not \
             exist. You need to add the corresponding JAR file supporting this SPI to your \
             classpath.The current classpath supports the following names: [{}]",
            REGISTERED_CODEC_NAMES.join(", ")
        ),
    })
}
