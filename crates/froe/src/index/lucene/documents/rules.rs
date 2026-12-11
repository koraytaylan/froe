//! The indexing rules a definition declares, and the property definition a
//! name resolves to.
//!
//! `docs/analysis/lucene-oak-documents.md` §1 and §2, from
//! `oak-search`'s `IndexDefinition.IndexingRule` and `PropertyDefinition`
//! and from `oak-lucene`'s `LuceneIndexDefinition.createCodec`.
//!
//! This is the definition side of the document maker: which rule covers a
//! node, which property definition covers a name, and which definitions
//! froe reproduces at all.
//!
//! # What froe refuses
//!
//! A reindex that quietly writes fewer fields than Oak would is a query
//! that stops matching, so every construct this plan does not port is a
//! refusal that names itself — [`IndexError::UnsupportedDefinition`].

use std::collections::BTreeMap;

use crate::content::node::NodeState;
use crate::index::lucene::documents::aggregate::{self, Aggregate};
pub use crate::index::lucene::documents::applied_rule::{AppliedRule, RuleContext};
use crate::index::lucene::documents::config_util::{Reader, supported_types};
use crate::index::lucene::documents::definition_settings;
pub use crate::index::lucene::documents::format_version::{format_version, fresh_format_version};
use crate::index::lucene::documents::name_pattern::NamePattern;
use crate::index::lucene::documents::registered_types::registered_types;
use crate::index::lucene::documents::relative_includes::{self, RelativeInclude};
use crate::index::lucene::writer::SegmentCodec;
use crate::index::value_pattern::ValuePattern;
use crate::index::{
    IndexError, IndexResult, IndexWarning, children_in_tree_order, converting_strings, strict_name,
    strict_string,
};

/// `PropertyDefinition.DEFAULT_BOOST`.
pub const DEFAULT_BOOST: f32 = 1.0;

/// `FulltextIndexPlanner.DEFAULT_PROPERTY_WEIGHT`, which is a consumer-JVM
/// system property with this default. froe writes no weight into the
/// index, so the value only ever reaches a query planner froe does not
/// run; it is carried because a definition may state it.
pub const DEFAULT_PROPERTY_WEIGHT: i64 = 5;

/// `IndexFormatVersion.getDefault()`, V2: an analyzed field is
/// `full:<name>`.
pub const DEFAULT_FORMAT_VERSION: i64 = 2;

/// The name `OakCodec` registers under in `META-INF/services`, which is
/// what `Codec.forName` resolves an explicit `codec` property through.
pub const OAK_CODEC_NAME: &str = "oakCodec";

/// `FulltextIndexConstants.PROPDEF_PROP_NODE_NAME`.
pub const NODE_NAME_PROPERTY: &str = ":nodeName";

/// The codec `LuceneIndexDefinition.createCodec` resolves to, which is the
/// first question froe asks of a definition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodecVerdict {
    /// Fulltext-enabled with no explicit `codec`, or a `codec` naming
    /// `oakCodec`: the composition plan 0009 writes.
    OakCodec,
    /// An explicit `codec` property naming another registered codec, which
    /// `Codec.forName` resolved.
    Named(SegmentCodec),
    /// Neither: Lucene's own default.
    Lucene46,
}

impl CodecVerdict {
    /// Whether the verdict is `Lucene46Codec`: Lucene's default, or a
    /// `codec` property naming it (`Codec.forName` is case-sensitive).
    #[must_use]
    pub fn is_lucene46(&self) -> bool {
        self.segment_codec() == SegmentCodec::Lucene46
    }

    /// The codec the index writer is configured with.
    #[must_use]
    pub const fn segment_codec(&self) -> SegmentCodec {
        match self {
            Self::OakCodec => SegmentCodec::Oak,
            Self::Lucene46 => SegmentCodec::Lucene46,
            Self::Named(codec) => *codec,
        }
    }
}

/// Who reads a definition's rules, which decides what froe refuses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reading {
    /// Plan 0010's offline reindex, which refuses everything it does not
    /// build — the `sync` and `unique` definitions whose `:property-index`
    /// it does not write among them.
    Reindex,
    /// The synchronous editor of a `lucene` definition **without**
    /// `async`, inside a content edit (`write-index-lifecycle.md` §6.6).
    ///
    /// `LuceneIndexEditorProvider.getIndexEditor` creates a
    /// `PropertyIndexUpdateCallback` only on its `nrt`/`sync` branch, so
    /// here `sync` and `unique` do nothing but force `propertyIndex`, and a
    /// synchronous `nodeTypeIndex` rule nothing at all: the documents are
    /// the ones the same definition without them gets. A `compatVersion`
    /// of 1 is the V1 naming of the analyzed fields
    /// ([`IndexingRules::format_version`]), and two rules typing one
    /// ordered property differently are left to the writer, which refuses
    /// only the content that actually gives one `:dv` field two doc-value
    /// types.
    SynchronousEditor,
    /// The property callback of a hybrid definition (§6.5), which reads
    /// every property definition and builds no document.
    Callback,
}

/// One `indexRules/<type>` child.
#[allow(
    clippy::struct_excessive_bools,
    reason = "one field per property of Oak's own definition, which are genuinely independent flags"
)]
#[derive(Clone, Debug, PartialEq)]
pub struct IndexingRule {
    /// The child's name, which is the node type the rule covers.
    pub node_type_name: String,
    /// `inherited`, whose default is **true**: the rule then covers every
    /// registered subtype of its node type.
    pub inherited: bool,
    /// The node types the rule registers under, which is its own name and
    /// — when inherited — the subtypes the type registry records.
    registered_types: Vec<String>,
    /// `boost`, the rule's own.
    pub boost: f32,
    /// `includePropertyTypes`, as `config_util::supported_types` reads it:
    /// empty for every type.
    pub include_property_types: Vec<String>,
    /// The **definition's** `nodeTypeIndex` (`IndexDefinition.nodeTypeIndex`,
    /// which the inner `IndexingRule` reads), making every rule a pure
    /// node-type index over `jcr:primaryType` and `jcr:mixinTypes`.
    pub node_type_index: bool,
    /// `indexNodeName`, or a property definition named `:nodeName`.
    pub node_name_indexed: bool,
    /// The exactly-named property definitions, keyed by their name folded
    /// to lower case: Oak's own map is a `TreeMap` under
    /// `String.CASE_INSENSITIVE_ORDER`, and its values are what
    /// `propDefinitions` holds — in key order, not in stored order.
    pub properties: BTreeMap<String, PropertyDefinition>,
    /// The `isRegexp` ones, in stored order, which a name reaches only
    /// after every exact name has missed.
    pub patterns: Vec<(NamePattern, PropertyDefinition)>,
    /// The rule's node aggregates.
    pub aggregate: Aggregate,
    /// The rule's `propAggregate`, in Oak's tree order: one
    /// `PropertyInclude` per relative definition `collectPropConfigs`
    /// created — a later `put` replacing it or not — and, for the
    /// synchronous editor, a `function`'s `FunctionInclude`s.
    pub relative_includes: Vec<RelativeInclude>,
    /// `nullCheckEnabledProperties`: every definition `collectPropConfigs`
    /// created with `nullCheckEnabled`, in tree order — one a later `put`
    /// replaced in [`Self::properties`] included.
    pub null_checked: Vec<PropertyDefinition>,
    /// `notNullCheckEnabledProperties`, likewise.
    pub not_null_checked: Vec<PropertyDefinition>,
    /// `functionRestrictions`: the `function` definitions, in tree order,
    /// which `collectPropConfigs` keeps out of every other list.
    pub function_restrictions: Vec<PropertyDefinition>,
    /// `getSimilarityProperties()`: every definition `collectPropConfigs`
    /// created with `useInSimilarity`, in tree order — one a later `put`
    /// replaced in [`Self::properties`] included — which the query's
    /// `rep:similar` reads (plan 0013, task 1363).
    pub similarity_properties: Vec<PropertyDefinition>,
    /// `syncProps`, in Oak's order (`rule_lists`): one a later `put`
    /// replaced in [`Self::properties`] included. Some rule's being
    /// non-empty is `IndexDefinition.hasSyncPropertyDefinitions()`.
    pub sync_properties: Vec<PropertyDefinition>,
    /// `aggregate.hasNodeAggregates() || hasAnyFullTextEnabledProperty()`,
    /// which is what selects `oakCodec`.
    pub fulltext_enabled: bool,
    /// `aggregate.hasNodeAggregates() || anyNodeScopeIndexedProperty()`.
    pub node_fulltext_indexed: bool,
    /// `areAlMatchingNodeByTypeIndexed`: whether **every** node the rule
    /// covers is indexed, which is what lets an otherwise empty document
    /// be written at all.
    pub indexes_all_nodes_of_matching_type: bool,
}

impl IndexingRule {
    /// The property definition a name resolves to, or `None` when the rule
    /// indexes nothing under it.
    ///
    /// `IndexingRule.getConfig`: the exact map first, case-insensitively,
    /// then the patterns in order. **A hidden name goes through the
    /// patterns too** — Oak's own comment calls that bug compatibility,
    /// and it is why `:nodeName` reaches a catch-all pattern.
    ///
    /// # Errors
    ///
    /// [`IndexError::NamePatternFailed`] where a pattern the name reaches
    /// fails to match as Java's would (see [`NamePattern::matches`]).
    pub fn config_of(
        &self,
        property_name: &str,
    ) -> Result<Option<&PropertyDefinition>, IndexError> {
        if let Some(definition) = self.properties.get(&fold_case(property_name)) {
            return Ok(Some(definition));
        }
        for (pattern, definition) in &self.patterns {
            if pattern.matches(property_name)? {
                return Ok(Some(definition));
            }
        }
        Ok(None)
    }

    /// Whether the rule registers under a node type name, which is Oak's
    /// `ntReg.isNodeType(name, rule.getNodeTypeName())`.
    #[must_use]
    pub fn registers_under(&self, node_type_name: &str) -> bool {
        self.registered_types
            .iter()
            .any(|registered| registered == node_type_name)
    }

    /// Every property definition the rule holds, exact and patterned.
    pub fn definitions(&self) -> impl Iterator<Item = &PropertyDefinition> {
        self.properties
            .values()
            .chain(self.patterns.iter().map(|(_, definition)| definition))
    }
}

/// One `properties/<name>` child of a rule.
#[allow(
    clippy::struct_excessive_bools,
    reason = "one field per property of Oak's own definition, which are genuinely independent flags"
)]
#[derive(Clone, Debug, PartialEq)]
pub struct PropertyDefinition {
    /// The child node's own name, which is what the operator sees.
    pub node_name: String,
    /// `name`, defaulting to the child's name — the property this
    /// definition covers, or the pattern text when `isRegexp`.
    pub name: String,
    /// `isRegexp`.
    pub is_regexp: bool,
    /// Whether the name holds a `/`, which makes it a relative property
    /// and an aggregate include besides.
    pub relative: bool,
    /// The path elements above a relative name.
    pub ancestors: Vec<String>,
    /// `index`, whose default is true — and whose falsity forces every
    /// other flag below to false, whatever the definition says.
    pub index: bool,
    /// `propertyIndex`, which `sync` forces on.
    pub property_index: bool,
    /// `analyzed`, which an explicit `boost` forces on.
    pub analyzed: bool,
    /// `nodeScopeIndex`.
    pub node_scope_index: bool,
    /// `ordered`.
    pub ordered: bool,
    /// `useInExcerpt`, which is what stores the field.
    pub use_in_excerpt: bool,
    /// `useInSuggest`.
    pub use_in_suggest: bool,
    /// `useInSpellcheck`.
    pub use_in_spellcheck: bool,
    /// `facets`.
    pub facet: bool,
    /// `nullCheckEnabled`.
    pub null_check_enabled: bool,
    /// `notNullCheckEnabled`.
    pub not_null_check_enabled: bool,
    /// `excludeFromAggregation`.
    pub exclude_from_aggregation: bool,
    /// `boost`.
    pub boost: f32,
    /// `weight`.
    pub weight: i64,
    /// `oak.experimental.includePropertyTypes` on the definition itself,
    /// empty for its default of **all** of them.
    ///
    /// Oak gates the typed fields and the analyzed field with this list
    /// and the per-property fulltext loop with the **rule's**, which is a
    /// different list with a different default — §3.3.
    pub included_property_types: Vec<String>,
    /// `type`, the declared property type, which the ordered doc value
    /// takes whatever the property's own type is.
    pub declared_type: Option<String>,
    /// `unique`, which forces `sync` on.
    pub unique: bool,
    /// `sync`.
    pub sync: bool,
    /// The composed value restriction.
    pub value_pattern: ValuePattern,
    /// `dynamicBoost`, read whether or not the definition is indexed.
    pub dynamic_boost: bool,
    /// `useInSimilarity`.
    pub use_in_similarity: bool,
    /// `similarityRerank`, read only when indexed, `true` by default: a
    /// similarity value is also stored as `simbin:<name>`'s bytes.
    pub similarity_rerank: bool,
    /// `similarityTags`.
    pub similarity_tags: bool,
    /// `function`, in the Polish notation `FunctionIndexProcessor` parses
    /// it into (`function*lower*@name`): the definition is then a function
    /// restriction, and its fields are named by this text.
    pub function: Option<String>,
}

impl PropertyDefinition {
    /// `PropertyDefinition.fulltextEnabled`, which is **not** the same as
    /// "takes part in fulltext": `useInSuggest` and `useInSpellcheck` are
    /// not in it.
    #[must_use]
    pub const fn fulltext_enabled(&self) -> bool {
        self.index && (self.analyzed || self.node_scope_index)
    }
}

/// A compiled definition-level `valueRegex`, equal to another by its
/// source text.
#[derive(Clone, Debug)]
pub struct ValueRegex(pub crate::regex::Pattern);

impl PartialEq for ValueRegex {
    fn eq(&self, other: &Self) -> bool {
        self.0.as_str() == other.0.as_str()
    }
}

/// Every rule of one definition, with the definition-level settings the
/// document maker also consults.
#[allow(
    clippy::struct_excessive_bools,
    reason = "one field per property of Oak's own definition, which are genuinely independent flags"
)]
#[derive(Clone, Debug, PartialEq)]
pub struct IndexingRules {
    /// The rules, in the order `indexRules` yields its children.
    pub rules: Vec<IndexingRule>,
    /// Every `aggregates/<type>` child, as its own map keyed by the type
    /// it is declared under.
    ///
    /// A rule carries the one its own node type names, which is what
    /// selects `oakCodec` and what the walk starts from. This list is the
    /// **re-aggregation's** lookup, and it is a different question: Oak's
    /// `IndexDefinition.getAggregate(String)` is a plain map lookup, so an
    /// aggregate declared for a type no `indexRules` child covers is
    /// entered all the same, and a node covered by a rule through *type
    /// inheritance* does not inherit that rule's aggregate.
    pub aggregates: Vec<Aggregate>,
    /// The `analyzers` node, when it declares an analyzer: every child
    /// built when the definition was read, the `default` one indexing.
    pub analyzers: Option<crate::index::lucene::analysis::custom::AnalyzerNode>,
    /// `codec`'s verdict.
    pub codec: CodecVerdict,
    /// `analyzers/@indexOriginalTerm`.
    pub index_original_term: bool,
    /// `suggestion/@suggestAnalyzed`, falling back to the definition root.
    pub suggest_analyzed: bool,
    /// `evaluatePathRestrictions`, which routes `:ancestors`.
    pub evaluate_path_restrictions: bool,
    /// `dynamicBoostLite`, whose default — the consumer JVM's
    /// `oak.search.dynamicBoostLite` list naming the definition's `type` —
    /// is empty, so false: when true, `dynamicBoost` writes nothing.
    pub dynamic_boost_lite: bool,
    /// `indexSimilarityBinaries` and `indexSimilarityStrings`, as
    /// `IndexDefinition.getSimilarityDefaultValue` reads them: true when
    /// absent, and otherwise whether one of the setting's values is the
    /// definition's `type`.
    pub index_similarity: (bool, bool),
    /// `maxFieldLength`, as stored; `None` for the default.
    pub maximum_field_length: Option<i64>,
    /// `valueRegex`, compiled: the substring gate of the per-property
    /// fulltext loop.
    pub value_regex: Option<ValueRegex>,
    /// Whether a `tika` child was present. Nothing is read from it, and an
    /// operator wants to know that froe saw it.
    pub has_tika_configuration: bool,
    /// `IndexDefinition.getVersion()`: 1 names an analyzed field by the
    /// bare property name, 2 and later `full:<name>`
    /// (`LuceneDocumentMaker.constructAnalyzedPropertyName`).
    pub format_version: i64,
}

/// Folds a name the way Oak's `String.CASE_INSENSITIVE_ORDER` does for the
/// names a definition holds.
pub(crate) fn fold_case(name: &str) -> String {
    name.to_lowercase()
}

// ---------------------------------------------------------- the reading

mod property_reading;
mod rule_lists;

use rule_lists::{
    created_lists, ensure_node_type_indexing, node_type_sync_properties, synchronous_node_type_rule,
};

impl IndexingRule {
    /// Reads one `indexRules/<type>` child. [`Reading::Reindex`] refuses
    /// the `sync` and `unique` property definitions whose `:property-index`
    /// plan 0010 does not build; the synchronous editor, which keeps none,
    /// and a hybrid definition's property callback read them.
    ///
    /// # Errors
    ///
    /// Propagates the reads, and refuses a rule this plan does not port.
    pub fn read(
        definition_path: &str,
        node_type_name: &str,
        node: &NodeState<'_>,
        context: RuleContext<'_, '_>,
        reading: Reading,
        warnings: &mut Vec<IndexWarning>,
    ) -> IndexResult<Self> {
        let RuleContext {
            content_root,
            aggregates,
            node_type_index,
        } = context;
        let reader = Reader::constructor(definition_path);
        let inherited = reader.boolean(node, "inherited", true)?;
        let mut properties: BTreeMap<String, PropertyDefinition> = BTreeMap::new();
        let mut patterns = Vec::new();
        let mut relative_includes = Vec::new();
        let mut created = Vec::new();
        let mut function_restrictions = Vec::new();
        let mut synchronous_rule = false;
        if node_type_index {
            // `collectPropConfigs` under the **definition's** `nodeTypeIndex`:
            // `createNodeTypeDefinition` for both type properties, `sync`
            // the rule's own, and every `properties` child ignored.
            let sync = reader.boolean(node, "sync", false)?;
            if reading == Reading::Reindex && sync {
                return Err(synchronous_node_type_rule(definition_path, node_type_name));
            }
            relative_includes::add_node_type_definitions(&mut properties, sync);
            synchronous_rule = sync;
        } else if let Some(property_node) = node.child_node("properties")? {
            for (name, child) in children_in_tree_order(&property_node)? {
                if properties.contains_key(&fold_case(&name)) {
                    // `collectPropConfigs` guards on the **child's** name
                    // against a map keyed by each definition's `name`, and
                    // creates nothing when it hits — so a second child
                    // whose own name a previous definition already claimed
                    // is skipped whole, refusals included.
                    continue;
                }
                let collected = (
                    &mut properties,
                    &mut patterns,
                    &mut relative_includes,
                    &mut created,
                );
                if reading == Reading::Callback {
                    relative_includes::read_for_callback(
                        definition_path,
                        (&name, &child),
                        collected,
                        warnings,
                    )?;
                } else if let Some(restriction) = relative_includes::read_for_documents(
                    (definition_path, node_type_name),
                    (&name, &child),
                    collected,
                    reading == Reading::Reindex,
                    warnings,
                )? {
                    function_restrictions.push(restriction);
                }
            }
        }
        let sync_properties = if node_type_index {
            node_type_sync_properties(&properties, synchronous_rule)
        } else {
            ensure_node_type_indexing(&mut properties, &created)
        };
        let aggregate = aggregate::for_node_type(aggregates, node_type_name).clone();
        let fulltext_enabled = aggregate.has_node_aggregates()
            || properties
                .values()
                .chain(patterns.iter().map(|(_, definition)| definition))
                .any(PropertyDefinition::fulltext_enabled);
        let node_fulltext_indexed = aggregate.has_node_aggregates()
            || properties
                .values()
                .chain(patterns.iter().map(|(_, definition)| definition))
                .any(|definition| definition.node_scope_index);
        let (null_checked, not_null_checked, similarity_properties) = created_lists(created);
        let node_name_indexed = reader.boolean(node, "indexNodeName", false)?
            || properties
                .values()
                .any(|definition| definition.name == NODE_NAME_PROPERTY);
        let mut rule = Self {
            node_type_name: node_type_name.to_owned(),
            inherited,
            registered_types: registered_types(content_root, node_type_name, inherited)?,
            boost: reader.float(node, "boost", DEFAULT_BOOST)?,
            include_property_types: supported_types(
                node.property("includePropertyTypes")?.as_ref(),
            ),
            node_type_index,
            node_name_indexed,
            properties,
            patterns,
            aggregate,
            relative_includes,
            null_checked,
            not_null_checked,
            function_restrictions,
            similarity_properties,
            sync_properties,
            fulltext_enabled,
            node_fulltext_indexed,
            indexes_all_nodes_of_matching_type: false,
        };
        rule.validate(definition_path)?;
        rule.indexes_all_nodes_of_matching_type = rule.all_nodes_indexed(node_fulltext_indexed)?;
        Ok(rule)
    }

    /// `areAlMatchingNodeByTypeIndexed`, for a rule whose combined
    /// aggregate gives `nodeFullTextIndexed`:
    ///
    /// ```java
    /// if (nodeTypeIndex) return true;
    /// if (nodeFullTextIndexed) return true;
    /// for (PropertyDefinition pd : nullCheckEnabledProperties) if (!pd.relative) return true;
    /// return getConfig(JcrConstants.JCR_PRIMARYTYPE) != null;
    /// ```
    ///
    /// `jcr:primaryType` is on every node, so a rule that indexes it — by
    /// name, or through a pattern `getConfig` reaches — covers every node
    /// it applies to; so does a non-relative `nullCheckEnabled` property,
    /// which OAK-1085 is about.
    fn all_nodes_indexed(&self, node_fulltext_indexed: bool) -> IndexResult<bool> {
        Ok(self.node_type_index
            || node_fulltext_indexed
            || self
                .null_checked
                .iter()
                .any(|definition| !definition.relative)
            || self.config_of(relative_includes::PRIMARY_TYPE)?.is_some())
    }

    /// `IndexingRule.validateRuleDefinition`, which throws rather than
    /// warning: Oak cannot load such a definition at all.
    fn validate(&self, definition_path: &str) -> IndexResult<()> {
        if self.node_type_name == "nt:base" && !self.null_checked.is_empty() {
            return Err(IndexError::DefinitionRejected {
                definition_path: definition_path.to_owned(),
                exception: "IllegalStateException".to_owned(),
                details: "nt:base based rule cannot have a PropertyDefinition with \
                          nullCheckEnabled"
                    .to_owned(),
            });
        }
        Ok(())
    }
}

impl IndexingRules {
    /// Reads every rule of one definition, with the definition-level
    /// settings the document maker consults.
    ///
    /// # Errors
    ///
    /// Refuses, by name, a definition this plan does not reproduce: an
    /// old-format definition
    /// with no `indexRules`, a `compatVersion` of 1, a `maxFieldLength` of
    /// zero, a consumer-registered analyzer, and every construct
    /// [`PropertyDefinition::read`] and [`IndexingRule::read`] refuse.
    pub fn read(
        definition: &NodeState<'_>,
        definition_path: &str,
        content_root: &NodeState<'_>,
        warnings: &mut Vec<IndexWarning>,
    ) -> IndexResult<Self> {
        Self::read_as(
            definition,
            definition_path,
            content_root,
            Reading::Reindex,
            warnings,
        )
    }

    /// [`Self::read`] for the synchronous editor of a `lucene` definition
    /// without `async` inside a content edit ([`Reading::SynchronousEditor`]):
    /// the `sync` and `unique` definitions, a synchronous `nodeTypeIndex`
    /// rule and a `compatVersion` of 1 are read rather than refused, and
    /// the format version is the one `IndexDefinition` determines for an
    /// incremental commit ([`format_version`]).
    ///
    /// # Errors
    ///
    /// As [`Self::read`], less what this reading accepts.
    pub fn read_for_synchronous_editor(
        definition: &NodeState<'_>,
        definition_path: &str,
        content_root: &NodeState<'_>,
        warnings: &mut Vec<IndexWarning>,
    ) -> IndexResult<Self> {
        Self::read_as(
            definition,
            definition_path,
            content_root,
            Reading::SynchronousEditor,
            warnings,
        )
    }

    /// [`Self::read_for_synchronous_editor`] with the `indexRules` node
    /// given rather than read from `definition`: the query planner's
    /// reading of an old-format definition, whose rules Oak's
    /// `IndexDefinition` constructor synthesizes in memory
    /// (`createIndexRules`, [`super::old_format`]) and reads as it reads
    /// stored ones, the definition itself unchanged.
    ///
    /// # Errors
    ///
    /// As [`Self::read_for_synchronous_editor`].
    pub fn read_with_index_rules(
        definition: &NodeState<'_>,
        index_rules: &NodeState<'_>,
        definition_path: &str,
        content_root: &NodeState<'_>,
        warnings: &mut Vec<IndexWarning>,
    ) -> IndexResult<Self> {
        Self::read_from(
            definition,
            Some(index_rules),
            definition_path,
            content_root,
            Reading::SynchronousEditor,
            warnings,
        )
    }

    fn read_as(
        definition: &NodeState<'_>,
        definition_path: &str,
        content_root: &NodeState<'_>,
        reading: Reading,
        warnings: &mut Vec<IndexWarning>,
    ) -> IndexResult<Self> {
        Self::read_from(
            definition,
            None,
            definition_path,
            content_root,
            reading,
            warnings,
        )
    }

    fn read_from(
        definition: &NodeState<'_>,
        index_rules: Option<&NodeState<'_>>,
        definition_path: &str,
        content_root: &NodeState<'_>,
        reading: Reading,
        warnings: &mut Vec<IndexWarning>,
    ) -> IndexResult<Self> {
        let reader = Reader::constructor(definition_path);
        let outside = Reader::outside(definition_path);
        let refuse = |feature: String| IndexError::UnsupportedDefinition {
            definition_path: definition_path.to_owned(),
            feature,
        };
        // Every conversion Oak's `LuceneIndexDefinition` makes, first: a
        // definition Oak cannot build fails with Oak's exception ahead of
        // anything froe refuses.
        definition_settings::check(definition, definition_path)?;
        let compat_version = outside.long(definition, "compatVersion", 2)?;
        let format_version = if reading == Reading::SynchronousEditor {
            format_version(definition, definition_path)?
        } else if compat_version < 2 {
            return Err(refuse(format!(
                "compatVersion {compat_version} names its analyzed fields without the `full:` \
                 prefix, which plan 0010's reindex does not write"
            )));
        } else {
            DEFAULT_FORMAT_VERSION
        };
        let (rules, aggregates) = Self::read_rule_list(
            definition,
            index_rules,
            definition_path,
            content_root,
            reading,
            warnings,
        )?;
        let fulltext_enabled = rules.iter().any(|rule| rule.fulltext_enabled);
        // `getOptionalValue(definition, "codec", null)`.
        let codec = codec_verdict(
            outside.string(definition, "codec")?.as_deref(),
            fulltext_enabled,
            definition_path,
        )?;
        // A definition-level regular expression, applied with
        // `Matcher.find` to each fulltext value and to the node name, and
        // compiled once when the definition is built: a pattern Java cannot
        // compile fails that build. `ConfigUtil.getOptionalValue(defn,
        // "valueRegex", "")` reads it, so a single value of another type is
        // its text (a `5L` compiles `5`, measured in the pinned image) and
        // a multi-valued one is the `IllegalStateException` the
        // constructor pass above already raised.
        let value_regex = match reader.string(definition, "valueRegex")? {
            Some(pattern) => Some(ValueRegex(
                crate::regex::Pattern::compile(&pattern).map_err(|error| {
                    IndexError::ValuePatternFailed {
                        definition_path: definition_path.to_owned(),
                        pattern: pattern.clone(),
                        reason: error.to_string(),
                    }
                })?,
            )),
            None => None,
        };
        let maximum_field_length = match definition.property("maxFieldLength")? {
            Some(_) => Some(i64::from(outside.int(definition, "maxFieldLength", 0)?)),
            None => None,
        };
        // Zero empties every analyzed field — `LimitTokenCountFilter` pulls
        // nothing — which the analysis chain reproduces; the synchronous
        // editor builds it as Oak does, and plan 0010's reindex keeps its
        // refusal.
        if maximum_field_length == Some(0) && reading != Reading::SynchronousEditor {
            return Err(refuse(
                "maxFieldLength is zero, which leaves every analyzed field empty in 4.7.2 rather \
                 than being an error Oak reports"
                    .to_owned(),
            ));
        }
        let analyzers = super::custom_analyzers::read_analyzers(definition, definition_path)?;
        let index_original_term = match definition.child_node("analyzers")? {
            None => false,
            Some(analyzers) => reader.boolean(&analyzers, "indexOriginalTerm", false)?,
        };
        // `suggestion/@suggestAnalyzed`, falling back to the definition
        // root, which is where older definitions carry it.
        let suggest_analyzed = match definition.child_node("suggestion")? {
            Some(suggestion) if suggestion.property("suggestAnalyzed")?.is_some() => {
                reader.boolean(&suggestion, "suggestAnalyzed", false)?
            }
            _ => reader.boolean(definition, "suggestAnalyzed", false)?,
        };
        let rules = Self {
            rules,
            aggregates,
            analyzers,
            codec,
            index_original_term,
            suggest_analyzed,
            evaluate_path_restrictions: reader.boolean(
                definition,
                "evaluatePathRestrictions",
                false,
            )?,
            dynamic_boost_lite: reader.boolean(definition, "dynamicBoostLite", false)?,
            index_similarity: (
                similarity_default(definition, "indexSimilarityBinaries")?,
                similarity_default(definition, "indexSimilarityStrings")?,
            ),
            maximum_field_length,
            has_tika_configuration: definition.child_node("tika")?.is_some(),
            value_regex,
            format_version,
        };
        if reading == Reading::Reindex {
            rules.refuse_conflicting_doc_value_types(definition_path)?;
        }
        Ok(rules)
    }

    /// The rules and aggregates alone, without the definition-level checks
    /// only the document maker needs: what Oak's property-index callback of
    /// a hybrid definition consults (`write-index-lifecycle.md` §6.5).
    ///
    /// # Errors
    ///
    /// An old-format definition with no `indexRules`, and every construct
    /// [`PropertyDefinition::read`] and [`IndexingRule::read`] refuse.
    pub fn read_rules_only(
        definition: &NodeState<'_>,
        definition_path: &str,
        content_root: &NodeState<'_>,
        warnings: &mut Vec<IndexWarning>,
    ) -> IndexResult<Self> {
        definition_settings::check(definition, definition_path)?;
        let (rules, aggregates) = Self::read_rule_list(
            definition,
            None,
            definition_path,
            content_root,
            Reading::Callback,
            warnings,
        )?;
        Ok(Self {
            rules,
            aggregates,
            analyzers: None,
            codec: CodecVerdict::Lucene46,
            index_original_term: false,
            suggest_analyzed: false,
            evaluate_path_restrictions: false,
            dynamic_boost_lite: false,
            index_similarity: (true, true),
            maximum_field_length: None,
            has_tika_configuration: false,
            value_regex: None,
            format_version: DEFAULT_FORMAT_VERSION,
        })
    }

    /// `indexRules`, in tree order, and `aggregates`.
    fn read_rule_list(
        definition: &NodeState<'_>,
        index_rules: Option<&NodeState<'_>>,
        definition_path: &str,
        content_root: &NodeState<'_>,
        reading: Reading,
        warnings: &mut Vec<IndexWarning>,
    ) -> IndexResult<(Vec<IndexingRule>, Vec<Aggregate>)> {
        let stored = match index_rules {
            Some(given) => Some(*given),
            None => definition.child_node("indexRules")?,
        };
        let Some(rule_node) = stored else {
            return Err(IndexError::UnsupportedDefinition {
                definition_path: definition_path.to_owned(),
                feature:
                    "it carries no indexRules, so Oak synthesizes version-1 rules from the flat \
                 includePropertyNames"
                        .to_owned(),
            });
        };
        // `this.nodeTypeIndex = getOptionalValue(defn, PROP_INDEX_NODE_TYPE, false);
        //  this.aggregates = nodeTypeIndex ? Map.of() : collectAggregates(defn);`
        let node_type_index =
            Reader::constructor(definition_path).boolean(definition, "nodeTypeIndex", false)?;
        let aggregates = if node_type_index {
            Vec::new()
        } else {
            aggregate::read_aggregates(definition, definition_path)?
        };
        let mut rules = Vec::new();
        for (node_type_name, node) in children_in_tree_order(&rule_node)? {
            rules.push(IndexingRule::read(
                definition_path,
                &node_type_name,
                &node,
                RuleContext {
                    content_root,
                    aggregates: &aggregates,
                    node_type_index,
                },
                reading,
                warnings,
            )?);
        }
        Ok((rules, aggregates))
    }

    /// The rule that applies to a node, which is Oak's
    /// `getApplicableIndexingRule(NodeState)`: the **primary type first**,
    /// then the mixins in order, and within each the first rule registered
    /// under that name — a rule's own registration covering its subtypes
    /// when it is `inherited`.
    ///
    /// What applies is `new IndexingRule(rule, ntName)` for the name it was
    /// found under, whose aggregate is that **name's**: see
    /// [`AppliedRule`].
    ///
    /// # Errors
    ///
    /// Propagates the node-type reads.
    pub fn applicable_rule(&self, node: &NodeState<'_>) -> IndexResult<Option<AppliedRule<'_>>> {
        // `IndexDefinition.getPrimaryTypeName`: a `NAME`, else a `STRING`,
        // else `nt:base`; the mixins through `getValue(NAMES)`.
        let primary_property = node.property(relative_includes::PRIMARY_TYPE)?;
        let primary = strict_name(primary_property.as_ref())
            .or_else(|| strict_string(primary_property.as_ref()))
            .unwrap_or("nt:base")
            .to_owned();
        let mixins = converting_strings(node.property(relative_includes::MIXIN_TYPES)?.as_ref());
        for name in std::iter::once(primary).chain(mixins) {
            if let Some(rule) = self.rules.iter().find(|rule| rule.registers_under(&name)) {
                return Ok(Some(AppliedRule::new(rule, &self.aggregates, &name)));
            }
        }
        Ok(None)
    }

    /// `getApplicableIndexingRule(ConfigUtil.getPrimaryTypeName(state))`:
    /// the **primary type alone**, which is how the document maker finds
    /// the rule covering an aggregated node.
    ///
    /// # Errors
    ///
    /// Propagates the node-type read.
    pub fn rule_for_primary_type(
        &self,
        node: &NodeState<'_>,
    ) -> IndexResult<Option<&IndexingRule>> {
        let primary = aggregate::primary_type_of(node)?;
        Ok(self
            .rules
            .iter()
            .find(|rule| rule.registers_under(&primary)))
    }

    /// Two rules typing one property differently produce one field name
    /// with two doc-value types. Oak's writer refuses the change and its
    /// editor drops the later documents, which document depending on the
    /// traversal order; froe refuses the definition at load instead.
    ///
    /// **A recorded departure**: Oak indexes such a definition and loses
    /// documents, where froe indexes none of it.
    fn refuse_conflicting_doc_value_types(&self, definition_path: &str) -> IndexResult<()> {
        let mut seen: BTreeMap<&str, (&str, &str)> = BTreeMap::new();
        for rule in &self.rules {
            for definition in rule.definitions() {
                if !definition.ordered {
                    continue;
                }
                let declared = definition.declared_type.as_deref().unwrap_or("UNDEFINED");
                if let Some((first_rule, first_type)) = seen.get(definition.name.as_str())
                    && *first_type != declared
                {
                    return Err(IndexError::UnsupportedDefinition {
                        definition_path: definition_path.to_owned(),
                        feature: format!(
                            "the ordered property {} is typed {first_type} by rule {first_rule} \
                             and {declared} by rule {}, which gives one doc-value field two types",
                            definition.name, rule.node_type_name
                        ),
                    });
                }
                seen.insert(
                    definition.name.as_str(),
                    (rule.node_type_name.as_str(), declared),
                );
            }
        }
        Ok(())
    }
}

/// `IndexDefinition.getSimilarityDefaultValue`:
///
/// ```java
/// return defn.getProperty(propertyKey) == null
///     || (defn.getProperty(TYPE_PROPERTY_NAME) != null
///         && isPresent(defn.getProperty(TYPE_PROPERTY_NAME).getValue(Type.STRING),
///                      defn.getProperty(propertyKey).getValue(Type.STRINGS).iterator()));
/// ```
fn similarity_default(definition: &NodeState<'_>, name: &str) -> IndexResult<bool> {
    let Some(setting) = definition.property(name)? else {
        return Ok(true);
    };
    let Some(index_type) = definition.property("type")? else {
        return Ok(false);
    };
    let index_type = crate::index::converting_strings(Some(&index_type));
    Ok(index_type.len() == 1
        && crate::index::converting_strings(Some(&setting)).contains(&index_type[0]))
}

/// `LuceneIndexDefinition.createCodec`'s choice: an explicit `codec`
/// through `Codec.forName`, else `oakCodec` for a fulltext-enabled
/// definition, else none — Lucene's default. Every codec the image
/// registers is either written or fails as Lucene's writer fails with it,
/// so nothing here is a refusal.
///
/// # Errors
///
/// `Codec.forName`'s `IllegalArgumentException` for a name nothing
/// registers, which [`definition_settings::check`] has already raised in
/// Oak's order.
fn codec_verdict(
    named: Option<&str>,
    fulltext_enabled: bool,
    definition_path: &str,
) -> IndexResult<CodecVerdict> {
    Ok(match named {
        // AEM's own definitions name `oakCodec` outright.
        Some(OAK_CODEC_NAME) => CodecVerdict::OakCodec,
        Some(name) => {
            CodecVerdict::Named(definition_settings::codec_for_name(name, definition_path)?)
        }
        None if fulltext_enabled => CodecVerdict::OakCodec,
        None => CodecVerdict::Lucene46,
    })
}
