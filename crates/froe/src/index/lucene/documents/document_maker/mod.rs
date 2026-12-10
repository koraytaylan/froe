//! Oak's document maker: from a node state to the exact set of fields.
//!
//! `docs/analysis/lucene-oak-documents.md` §3, from
//! `FulltextDocumentMaker.makeDocument` with `LuceneDocumentMaker`
//! supplying the Lucene half of each branch.
//!
//! # The order is the specification
//!
//! Field order fixes positions, offsets and the stored-field sequence, so
//! §3.10's list is what a reproduction has to match, not a detail of it:
//! `:path`; then per property in the node state's own order, and then the
//! synthetic `:nodeName` — the ordered doc value, the typed fields, and
//! per value `full:<name>`, `:suggest`, `:spellcheck`, `:fulltext`, then
//! the facet field; then the aggregates, the markers, the node name, the
//! node name's `:fulltext` value, `:ancestors` and `:depth`; then the
//! facet build pass re-emits everything with the facet-derived fields
//! first; and the merged `:suggest` is last of all.

use std::collections::BTreeSet;

use crate::content::node::{NodeState, PropertyState, PropertyValues};
use crate::content::{PropertyType, PropertyValue};
use crate::index::lucene::analysis::numeric::{
    NumericTerm, date_to_long, double_terms, integer_terms, long_terms,
};
use crate::index::lucene::analysis::{Analyzer, AnalyzerSettings, TokenStreamResult, field_names};
use crate::index::lucene::codec::postings::IndexOptions;
use crate::index::lucene::documents::binaries::BinaryTextPolicy;
use crate::index::lucene::documents::extraction::BinaryGate;
use crate::index::lucene::documents::facets::FacetDimension;
use crate::index::lucene::documents::rules::{
    AppliedRule, IndexingRule, IndexingRules, PropertyDefinition,
};
use crate::index::lucene::writer::{DocValue, Document, Field, StoredValue, Token};
use crate::index::{IndexError, IndexResult};

mod aggregation;
mod binary_text;

use binary_text::binary_gate;
pub use binary_text::inversion_failure;
mod conversions;
mod dynamic_boost;
mod facet_build;
mod function;
mod ordered;
mod similarity;
mod update_check;
pub use update_check::DocumentOutcome;

use facet_build::build_facets;

/// `FieldNames.PATH`.
const PATH_FIELD: &str = ":path";
/// `FieldNames.FULLTEXT`.
const FULLTEXT_FIELD: &str = ":fulltext";
/// `FieldNames.NODE_NAME`.
const NODE_NAME_FIELD: &str = ":nodeName";
/// `FieldNames.NULL_PROPS`.
const NULL_PROPERTIES_FIELD: &str = ":nullProps";
/// `FieldNames.NOT_NULL_PROPS`.
const NOT_NULL_PROPERTIES_FIELD: &str = ":notNullProps";
/// `FieldNames.PATH_DEPTH`.
const DEPTH_FIELD: &str = ":depth";
/// `FieldNames.ANALYZED_FIELD_PREFIX`.
const ANALYZED_PREFIX: &str = "full:";
/// `FieldNames.FULLTEXT_RELATIVE_NODE`.
const RELATIVE_NODE_PREFIX: &str = "fullnode:";
/// `FieldNames.createDocValFieldName`'s prefix.
const DOC_VALUE_PREFIX: &str = ":dv";

/// `IndexDefinition.STRING_PROPERTY_MAX_LENGTH`, the only length guard Oak
/// applies — and to sorted doc values alone.
const STRING_DOC_VALUE_MAXIMUM_LENGTH: usize = 32_766;

/// `LuceneDocumentMaker.getTruncatedBytesRef`: a sorted doc value's UTF-8
/// bytes, cut so that no character is split.
///
/// ```java
/// BytesRef ref = new BytesRef(value);
/// if (ref.length <= maxLength) return ref;
/// int i = maxLength - 1;
/// while ((ref.bytes[i] & 0xC0) == 0x80) i--;   // step off a continuation byte
/// if    ((ref.bytes[i] & 0xC0) == 0xC0) i--;   // and off the lead byte it belongs to
/// byte[] copy = Arrays.copyOf(ref.bytes, i + 1);
/// ```
///
/// The length test is over **bytes**, and the walk back is why a cut that
/// lands inside a character keeps one character less than it could:
/// measured against the pinned image with `abcdefg` followed by three
/// `é`, a limit of 8 keeps 7 bytes, a limit of **9** keeps 7 as well —
/// the lead byte is stepped off even though its character would have fit
/// — and a limit of 10 keeps 9.
fn truncated_doc_value(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    if bytes.len() <= STRING_DOC_VALUE_MAXIMUM_LENGTH {
        return bytes.to_vec();
    }
    let mut at = STRING_DOC_VALUE_MAXIMUM_LENGTH - 1;
    while bytes[at] & 0b1100_0000 == 0b1000_0000 {
        let Some(previous) = at.checked_sub(1) else {
            return Vec::new();
        };
        at = previous;
    }
    if bytes[at] & 0b1100_0000 == 0b1100_0000 {
        // Oak keeps `i + 1` bytes, so stepping off the first byte keeps
        // none at all.
        let Some(previous) = at.checked_sub(1) else {
            return Vec::new();
        };
        at = previous;
    }
    bytes[..=at].to_vec()
}

/// One node's document, and what the facet configuration learned making
/// it.
#[derive(Clone, Debug)]
pub struct MadeDocument {
    /// The document, in field order.
    pub document: Document,
    /// The facet dimensions this node indexed, for the configuration that
    /// persists into the visible definition.
    pub facet_dimensions: Vec<FacetDimension>,
}

/// Oak's document maker over one definition.
pub struct DocumentMaker<'definition> {
    definition_path: &'definition str,
    rules: &'definition IndexingRules,
    analyzer: Analyzer,
    binaries: BinaryTextPolicy,
}

impl<'definition> DocumentMaker<'definition> {
    /// The writer's analyzer for this definition.
    #[must_use]
    pub const fn analyzer(&self) -> &Analyzer {
        &self.analyzer
    }

    /// A maker over one definition's rules, with the binary-text policy it
    /// will ask for every binary property — which Oak's own maker likewise
    /// receives at construction.
    #[must_use]
    pub fn new(
        definition_path: &'definition str,
        rules: &'definition IndexingRules,
        binaries: BinaryTextPolicy,
    ) -> Self {
        let analyzer = Analyzer::new(AnalyzerSettings {
            maximum_field_length: rules.maximum_field_length.map_or_else(
                || Some(crate::index::lucene::analysis::DEFAULT_MAXIMUM_FIELD_LENGTH),
                |length| usize::try_from(length).ok(),
            ),
            index_original_term: rules.index_original_term,
            evaluate_path_restrictions: rules.evaluate_path_restrictions,
            suggest_analyzed: rules.suggest_analyzed,
        })
        .with_similarity_fields(similarity::similarity_fields(rules));
        // Read when the rules were, so its construction already succeeded.
        let analyzer = match rules.analyzers.as_ref().map(|node| {
            crate::index::lucene::documents::custom_analyzers::build_default(node, definition_path)
        }) {
            Some(Ok(Some(default))) => analyzer.with_custom_default(default),
            _ => analyzer,
        };
        Self {
            definition_path,
            rules,
            analyzer,
            binaries,
        }
    }

    /// Whether `DefaultIndexWriter.updateDocument` leaves `document`
    /// unwritten: it holds `:path` alone and the definition has a
    /// `valueRegex`.
    ///
    /// ```java
    /// boolean containsOnlyPath = FieldNames.PATH.equals(fieldName) && !f.hasNext();
    /// boolean isPropertyRegexMatchingEnabled = definition.getPropertyRegex() != null;
    /// if (reindex) { if (containsOnlyPath && isPropertyRegexMatchingEnabled) return; addDocument(doc); }
    /// else if (containsOnlyPath && isPropertyRegexMatchingEnabled) deleteDocuments(newPathTerm(path));
    /// else updateDocument(newPathTerm(path), doc);
    /// ```
    ///
    /// A reindex skips the document and an incremental commit deletes the
    /// path's term instead — and the editor counts it as indexed either
    /// way, because `addOrUpdate` returned `true` before the writer looked.
    #[must_use]
    pub fn path_only_under_value_regex(&self, document: &Document) -> bool {
        self.rules.value_regex.is_some()
            && matches!(document.fields.as_slice(), [only] if only.name == PATH_FIELD)
    }

    /// The document for one node, or `None` when the node contributed
    /// nothing — which is Oak's `dirty` flag, and the reason a node under
    /// a rule that does not index every node of its type produces no
    /// document at all.
    ///
    /// # Errors
    ///
    /// [`IndexError::UnparseableDate`] for a `DATE` value Jackrabbit's own
    /// parser refuses, which is the one refusal this stage raises: Oak's
    /// own path throws there and fails the commit.
    pub fn make(
        &self,
        node: &NodeState<'_>,
        path: &str,
        rule: &AppliedRule<'_>,
    ) -> IndexResult<Option<MadeDocument>> {
        let mut state = self.fields_before_the_update_check(node, path, rule)?;
        Self::add_node_name_field(path, rule, &mut state);
        // The empty-document check, which stands **between** the node-name
        // field and everything below it: a rule that does not index every
        // node of its type produces no document for a node that
        // contributed nothing.
        if !rule.indexes_all_nodes_of_matching_type && !state.dirty {
            return Ok(None);
        }
        self.index_node_name(path, rule, &mut state)?;
        if self.rules.evaluate_path_restrictions {
            self.index_ancestors(path, &mut state);
        }
        // What an analyzer threw rides in the fields it threw in: Lucene
        // inverts the document only once Oak's maker returned it, so it
        // comes after every failure of the maker, and in the order the
        // writer inverts the fields (`index::lucene::writer::Inversion`).
        Ok(Some(self.finalize(state)))
    }
}

/// The document as it is being built, with the two flags Oak's maker
/// carries beside it.
struct DocumentState {
    fields: Vec<Field>,
    /// Oak's `dirty`: whether anything worth a document was added.
    dirty: bool,
    /// Whether a facet field was added, which selects the build pass.
    facet: bool,
    /// The `:dv` names already present, because a duplicate is dropped
    /// rather than overwritten.
    doc_value_names: BTreeSet<String>,
    /// The facet dimensions seen.
    dimensions: Vec<FacetDimension>,
    /// The `:suggest` values, which finalization merges into one field.
    suggest_values: Vec<String>,
    /// The node's own path, for the refusals that name it.
    path: String,
}

impl DocumentState {
    fn new(path: &str) -> Self {
        Self {
            fields: Vec::new(),
            dirty: false,
            facet: false,
            doc_value_names: BTreeSet::new(),
            dimensions: Vec::new(),
            suggest_values: Vec::new(),
            path: path.to_owned(),
        }
    }

    fn add(&mut self, field: Field) {
        self.fields.push(field);
    }

    /// Adds a field and marks the document worth writing.
    fn add_dirty(&mut self, field: Field) {
        self.fields.push(field);
        self.dirty = true;
    }
}

// ------------------------------------------------------- the field kinds

/// `IndexHelper.NOT_TOKENIZED`: `jcr:uuid` plus
/// `UserConstants.USER_PROPERTY_NAMES` and `GROUP_PROPERTY_NAMES`, read
/// out of the pinned image rather than from the constant declarations,
/// because the two collections are assembled from named constants across
/// two interfaces.
///
/// Sorted, so a lookup is a binary search and a reader can see the set is
/// complete.
const NOT_TOKENIZED: [&str; 7] = [
    "jcr:uuid",
    "rep:authorizableId",
    "rep:disabled",
    "rep:impersonators",
    "rep:members",
    "rep:password",
    "rep:principalName",
];

/// `PropertyDefinition.skipTokenization`:
///
/// ```java
/// public boolean skipTokenization(String propertyName) {
///     if (isRegexp && IndexHelper.skipTokenization(propertyName)) {
///         return true;
///     }
///     return !analyzed;
/// }
/// ```
///
/// The name list applies to a **regular-expression** definition alone: a
/// definition that names `jcr:uuid` outright and marks it `analyzed`
/// tokenizes it. The `!analyzed` arm is unreachable from the one caller,
/// which is inside the `analyzed` branch.
fn skip_tokenization(property_name: &str, definition: &PropertyDefinition) -> bool {
    definition.is_regexp && NOT_TOKENIZED.binary_search(&property_name).is_ok()
}

/// Lucene's `StringField`: untokenized, `DOCS_ONLY`, norms omitted.
fn string_field(name: &str, value: &str, stored: bool) -> Field {
    let mut field = Field::indexed(
        name,
        IndexOptions::Documents,
        vec![Token::new(
            value.as_bytes().to_vec(),
            1,
            0,
            value.len() as i32,
        )],
    );
    field.omit_norms = true;
    field.final_offset = value.len() as i32;
    if stored {
        field.stored = Some(StoredValue::Text(value.to_owned()));
    }
    field
}

/// Lucene's `TextField`: tokenized, positions, **norms kept**. Oak uses it
/// for `:fulltext`, `fullnode:<path>` and `:ancestors`.
pub(super) fn text_field(name: &str, analyzed: &TokenStreamResult, stored: Option<&str>) -> Field {
    let mut field = tokenized(
        name,
        IndexOptions::DocumentsAndFrequenciesAndPositions,
        analyzed,
    );
    field.omit_norms = false;
    if let Some(value) = stored {
        field.stored = Some(StoredValue::Text(value.to_owned()));
    }
    field
}

/// `FieldFactory.OAK_TYPE` and `OAK_TYPE_NOT_STORED`: tokenized, **norms
/// omitted**, and offsets exactly when the field is stored. Oak uses them
/// for `full:<name>`, `:suggest` and `:spellcheck`.
fn oak_text_field(name: &str, analyzed: &TokenStreamResult, stored: Option<&str>) -> Field {
    let options = if stored.is_some() {
        IndexOptions::DocumentsAndFrequenciesAndPositionsAndOffsets
    } else {
        IndexOptions::DocumentsAndFrequenciesAndPositions
    };
    let mut field = tokenized(name, options, analyzed);
    field.omit_norms = true;
    if let Some(value) = stored {
        field.stored = Some(StoredValue::Text(value.to_owned()));
    }
    field
}

/// A field over an analyzed value, carrying the stream's own end state.
fn tokenized(name: &str, options: IndexOptions, analyzed: &TokenStreamResult) -> Field {
    let mut field = Field::indexed(
        name,
        options,
        analyzed
            .tokens
            .iter()
            .map(|token| Token {
                bytes: token.term.as_bytes().to_vec(),
                position_increment: token.position_increment,
                start_offset: token.start_offset,
                end_offset: token.end_offset,
                payload: token.payload.clone(),
            })
            .collect(),
    );
    field.final_position_increment = analyzed.final_position_increment;
    field.final_offset = analyzed.final_offset;
    field.failure.clone_from(&analyzed.failure);
    field
}

/// A numeric field: every shift level of the trie at one position,
/// `DOCS_ONLY`, norms omitted.
fn numeric_field(name: &str, terms: Vec<NumericTerm>) -> Field {
    let mut field = Field::indexed(
        name,
        IndexOptions::Documents,
        terms
            .into_iter()
            .map(|term| Token::new(term.bytes, term.position_increment as i32, 0, 0))
            .collect(),
    );
    field.omit_norms = true;
    field.final_offset = 0;
    field
}

/// A field carrying a doc value and nothing else.
fn doc_value_field(name: &str, value: DocValue) -> Field {
    Field {
        name: name.to_owned(),
        options: IndexOptions::Documents,
        indexed: false,
        tokens: Vec::new(),
        final_position_increment: 0,
        final_offset: 0,
        failure: None,
        stored: None,
        doc_value: Some(value),
        omit_norms: true,
        boost: 1.0,
    }
}

// ----------------------------------------------------------- the branches

impl DocumentMaker<'_> {
    /// §3.3: the node's own properties in the order the node state yields
    /// them, then the synthetic `:nodeName`.
    fn index_properties(
        &self,
        node: &NodeState<'_>,
        path: &str,
        rule: &IndexingRule,
        state: &mut DocumentState,
    ) -> IndexResult<()> {
        let gate = binary_gate(node)?;
        let name = path.rsplit('/').next().unwrap_or(path).to_owned();
        let node_name_property = PropertyState {
            name: NODE_NAME_FIELD.to_owned(),
            property_type: PropertyType::String,
            values: PropertyValues::Single(PropertyValue::String(name)),
        };
        let mut properties = node.properties()?;
        properties.push(node_name_property);
        for property in &properties {
            // `isVisible` is `charAt(0) != ':'`, and the one exception is
            // the property the maker itself added.
            if property.name.starts_with(':') && property.name != NODE_NAME_FIELD {
                continue;
            }
            let Some(definition) = rule.config_of(&property.name)? else {
                continue;
            };
            if !definition.index {
                continue;
            }
            if definition.ordered {
                self.index_ordered(node.provider(), property, definition, state)?;
            }
            self.index_property(node, property, definition, rule, &gate, state)?;
        }
        Ok(())
    }

    /// §3.3's `indexProperty`: the typed fields, then the per-value
    /// analyzed, suggest, spellcheck and fulltext loop, then the facet.
    ///
    /// `root` is the node state Oak hands `indexProperty`: the document's
    /// own, however deep a property include's property lives — which is
    /// where `dynamicBoost` starts its walk.
    fn index_property(
        &self,
        root: &NodeState<'_>,
        property: &PropertyState,
        definition: &PropertyDefinition,
        rule: &IndexingRule,
        gate: &BinaryGate,
        state: &mut DocumentState,
    ) -> IndexResult<()> {
        // Two lists, and they are not the same one. The **rule's** gates
        // the binary branch and the per-property loop —
        // `includeTypeForFullText` — and the **definition's own**, whose
        // default is every type, gates the typed fields and the analyzed
        // field inside that loop. §3.3.
        let included_type = includes_property_type(&rule.include_property_types, property);
        let included_by_definition =
            includes_property_type(&definition.included_property_types, property);
        // `if (BINARY && pd.useInSimilarity)` comes first, and takes the
        // property whatever the type lists say.
        if property.property_type == PropertyType::Binary && definition.use_in_similarity {
            return self.index_similarity_binary(root.provider(), property, definition, state);
        }
        // `else if (Type.BINARY.tag() == tag && includeTypeForFullText)`: the
        // binary branch, whatever the definition's own flags — a binary
        // the rule's type list leaves out takes the branch below instead.
        if property.property_type == PropertyType::Binary && included_type {
            return self.index_binary(root.provider(), property, gate, &[FULLTEXT_FIELD], state);
        }
        if definition.property_index && included_by_definition {
            self.index_typed(root.provider(), property, definition, state)?;
        }
        if !self.rules.dynamic_boost_lite && definition.dynamic_boost {
            Self::index_dynamic_boost(root, &property.name, state)?;
        }
        if definition.fulltext_enabled() && included_type {
            for value in values_of(property) {
                let Some(text) = value.as_text() else {
                    continue;
                };
                // The definition's `valueRegex` first, then the property's
                // own value pattern: either one's failure
                // fails the commit, so the order is Oak's.
                if !self.passes_value_regex(&text)? || !self.includes_value(&text, definition)? {
                    continue;
                }
                if definition.analyzed && included_by_definition {
                    self.index_analyzed(&property.name, &text, definition, state);
                }
                if definition.use_in_suggest {
                    Self::index_suggest(&text, state);
                }
                if definition.use_in_spellcheck {
                    self.index_spellcheck(&text, state);
                }
                if definition.node_scope_index {
                    self.index_fulltext(FULLTEXT_FIELD, &text, None, state);
                    if definition.use_in_similarity {
                        self.index_similarity_string(definition, &text, state);
                    }
                }
                state.dirty = true;
            }
        }
        if definition.facet {
            Self::index_facet(root.provider(), property, definition, state)?;
        }
        if definition.similarity_tags {
            self.index_similarity_tag(root.provider(), property, state)?;
        }
        Ok(())
    }
}

impl DocumentMaker<'_> {
    /// §3.6: one typed field per value that passes the property form of
    /// the inclusion test, under the property's own name.
    fn index_typed(
        &self,
        provider: &dyn crate::content::provider::SegmentProvider,
        property: &PropertyState,
        definition: &PropertyDefinition,
        state: &mut DocumentState,
    ) -> IndexResult<()> {
        for value in values_of(property) {
            if !self.includes_property_value(property, value, definition)? {
                continue;
            }
            let field = match property.property_type {
                PropertyType::Long => value
                    .as_text()
                    .and_then(|text| text.parse::<i64>().ok())
                    .map(|number| numeric_field(&property.name, long_terms(number))),
                PropertyType::Date => Some(numeric_field(
                    &property.name,
                    long_terms(Self::date_value(value, &property.name, &state.path)?),
                )),
                PropertyType::Double => value
                    .as_text()
                    .and_then(|text| text.parse::<f64>().ok())
                    .map(|number| numeric_field(&property.name, double_terms(number))),
                // 1.90.0's `indexTypedProperty` has no binary arm: a
                // binary is `getValue(Type.STRING, i)`, its record read as
                // a string.
                PropertyType::Binary => Some(string_field(
                    &property.name,
                    &conversions::text_or_failure(provider, (&state.path, &property.name), value)?,
                    false,
                )),
                _ => value
                    .as_text()
                    .map(|text| string_field(&property.name, &text, false)),
            };
            if let Some(field) = field {
                state.add_dirty(field);
            }
        }
        Ok(())
    }

    /// `full:<name>`, analyzed, stored exactly when `useInExcerpt` — unless
    /// the name is one `skipTokenization` refuses to tokenize.
    ///
    /// `LuceneDocumentMaker.indexAnalyzedProperty` passes
    /// `!pd.skipTokenization(pname)` as `newPropertyField`'s `tokenized`
    /// flag, and that factory ignores its `stored` argument entirely when
    /// the flag is false:
    ///
    /// ```java
    /// public static Field newPropertyField(String name, String value, boolean tokenized, boolean stored) {
    ///     if (tokenized) return new OakTextField(name, value, stored);
    ///     return new StringField(name, value, Field.Store.NO);
    /// }
    /// ```
    ///
    /// So such a name yields one untokenized `DOCS_ONLY` term of the whole
    /// value, unstored whatever `useInExcerpt` says — §3.3.
    fn index_analyzed(
        &self,
        property_name: &str,
        value: &str,
        definition: &PropertyDefinition,
        state: &mut DocumentState,
    ) {
        // `constructAnalyzedPropertyName`: V1 uses the bare name.
        let name = analyzed_name(property_name, self.rules.format_version);
        if skip_tokenization(property_name, definition) {
            state.add_dirty(string_field(&name, value, false));
            return;
        }
        let analyzed = self.analyzer.tokens(&name, value);
        // **No boost.** `indexAnalyzedProperty` passes the value and the
        // two flags to `newPropertyField` and nothing else, and the field
        // it builds is `FieldFactory.OAK_TYPE`, which omits norms — so
        // Lucene's own `Field.setBoost` would throw on it. The one place
        // Oak sets a property definition's boost is the aggregate value
        // below, whose `TextField` keeps norms. §3.2 and §4.
        state.add_dirty(oak_text_field(
            &name,
            &analyzed,
            definition.use_in_excerpt.then_some(value),
        ));
    }

    /// `:suggest`, which the writer configuration analyzes with the
    /// suggest helper's newline tokenizer unless `suggestAnalyzed`.
    fn index_suggest(value: &str, state: &mut DocumentState) {
        state.suggest_values.push(value.to_owned());
        state.dirty = true;
    }

    /// `:spellcheck`, which it analyzes with Oak's own analyzer under a
    /// shingle filter.
    fn index_spellcheck(&self, value: &str, state: &mut DocumentState) {
        let analyzed = self.analyzer.tokens(field_names::SPELLCHECK, value);
        state.add_dirty(oak_text_field(field_names::SPELLCHECK, &analyzed, None));
    }

    /// `:fulltext`, or `fullnode:<path>` for a relative-node aggregate.
    /// Stored only for binary text, which is the one caller that passes a
    /// value to store.
    fn index_fulltext(
        &self,
        name: &str,
        value: &str,
        stored: Option<&str>,
        state: &mut DocumentState,
    ) {
        let analyzed = self.analyzer.tokens(name, value);
        state.add_dirty(text_field(name, &analyzed, stored));
    }

    /// §6: a binary's text, which is **stored** where a `nodeScopeIndex`
    /// value is not: `newBinary`'s list for the property, each value
    /// indexed under every name of `names`.
    fn index_binary(
        &self,
        provider: &dyn crate::SegmentProvider,
        property: &PropertyState,
        gate: &BinaryGate,
        names: &[&str],
        state: &mut DocumentState,
    ) -> IndexResult<()> {
        let texts = self
            .binaries
            .property_texts(provider, &property.name, &property.values, gate)
            .map_err(|refusal| IndexError::Refused {
                path: format!("{}/{}", state.path.trim_end_matches('/'), property.name),
                rule: refusal.rule,
                reason: refusal.reason,
            })?;
        for text in &texts {
            // A Java string: a write limit may have left a lone surrogate,
            // which the analyzer sees as Java does and the stored field
            // writes as `UnicodeUtil.UTF16toUTF8` does — U+FFFD.
            let stored = String::from_utf16_lossy(text);
            // The same field set an aggregated *text* value takes, a
            // `relativeNode` include's `fullnode:<path>` beside
            // `:fulltext` rather than instead of it.
            for name in names {
                let analyzed = self.analyzer.tokens_units(name, text);
                state.add_dirty(text_field(name, &analyzed, Some(&stored)));
            }
        }
        // Oak's binary branch marks the document dirty whatever the
        // extraction returned, so a node whose only indexable property is
        // an unextractable binary still yields a document.
        state.dirty = true;
        Ok(())
    }
}

/// `includePropertyType`, over whichever of the two lists the caller is
/// asking about: an empty one is Oak's "every type", which is what both
/// default to when the property is absent.
pub(super) fn includes_property_type(names: &[String], property: &PropertyState) -> bool {
    names.is_empty()
        || names
            .iter()
            .any(|name| type_of_name(name) == Some(property.property_type))
}

/// Oak's `Type.fromString` for the names a `type` property carries.
fn type_of_name(name: &str) -> Option<PropertyType> {
    match name {
        "String" => Some(PropertyType::String),
        "Binary" => Some(PropertyType::Binary),
        "Long" => Some(PropertyType::Long),
        "Double" => Some(PropertyType::Double),
        "Date" => Some(PropertyType::Date),
        "Boolean" => Some(PropertyType::Boolean),
        "Name" => Some(PropertyType::Name),
        "Path" => Some(PropertyType::Path),
        "Reference" => Some(PropertyType::Reference),
        "WeakReference" => Some(PropertyType::WeakReference),
        "URI" => Some(PropertyType::Uri),
        "Decimal" => Some(PropertyType::Decimal),
        _ => None,
    }
}

/// `PropertyDefinition.getType()`: the declared `type`, `STRING` when the
/// definition declares none (`isTypeDefined()` false). The ordered doc
/// value and the facet test this tag rather than the property's own.
fn declared_type(definition: &PropertyDefinition) -> PropertyType {
    definition
        .declared_type
        .as_deref()
        .and_then(type_of_name)
        .unwrap_or(PropertyType::String)
}

/// Every value of a property, single or multiple.
fn values_of(property: &PropertyState) -> &[PropertyValue] {
    match &property.values {
        PropertyValues::Single(value) => std::slice::from_ref(value),
        PropertyValues::Multiple(values) => values,
    }
}

impl DocumentMaker<'_> {
    /// §3.8: `:nullProps` for every `nullCheckEnabled` property the node
    /// lacks — the definitions in the order `collectPropConfigs` created
    /// them.
    fn index_null_markers(
        node: &NodeState<'_>,
        rule: &IndexingRule,
        state: &mut DocumentState,
    ) -> IndexResult<()> {
        for definition in &rule.null_checked {
            // `isPropertyNull`: a relative property whose intermediate
            // node does not exist is **not** null — measured in the pinned
            // image, `jcr:content/foo` adds no marker to a node without
            // `jcr:content` and one to a node whose `jcr:content` lacks
            // `foo`.
            let Some(owner) = property_node(node, definition)? else {
                continue;
            };
            if owner.property(leaf_name(definition))?.is_none() {
                state.add_dirty(string_field(NULL_PROPERTIES_FIELD, &definition.name, false));
            }
        }
        Ok(())
    }

    /// §3.8: `:notNullProps` for every `notNullCheckEnabled` property the
    /// node has, after the function restrictions.
    fn index_not_null_markers(
        node: &NodeState<'_>,
        rule: &IndexingRule,
        state: &mut DocumentState,
    ) -> IndexResult<()> {
        for definition in &rule.not_null_checked {
            if property_for(node, definition)?.is_some() {
                state.add_dirty(string_field(
                    NOT_NULL_PROPERTIES_FIELD,
                    &definition.name,
                    false,
                ));
            }
        }
        Ok(())
    }

    /// §3.7: the node name's own `:fulltext` value, which the
    /// definition-level `valueRegex` gates as it gates a property value:
    ///
    /// ```java
    /// Pattern propertyRegex = definition.getPropertyRegex();
    /// boolean shouldAdd = propertyRegex == null || propertyRegex.matcher(nodeName).find();
    /// if (shouldAdd) indexFulltextValue(document, nodeName);
    /// ```
    ///
    /// Measured in the pinned image: under `valueRegex = hello`, the node
    /// `other` adds no name value and `say-hello` adds its own.
    fn index_node_name(
        &self,
        path: &str,
        rule: &AppliedRule<'_>,
        state: &mut DocumentState,
    ) -> IndexResult<()> {
        let name = path.rsplit('/').next().unwrap_or(path);
        if rule.fulltext_enabled && self.passes_value_regex(name)? {
            self.index_fulltext(FULLTEXT_FIELD, name, None, state);
        }
        Ok(())
    }

    /// `addNodeNameField`, which runs **before** the empty-document check
    /// and forces the document dirty: a node under a rule that indexes the
    /// node name yields a document even with nothing else in it.
    fn add_node_name_field(path: &str, rule: &IndexingRule, state: &mut DocumentState) {
        if !rule.node_name_indexed {
            return;
        }
        let name = path.rsplit('/').next().unwrap_or(path);
        // Everything up to and including the first colon is stripped, so
        // `jcr:content` yields the term `content` while the node name's
        // own `:fulltext` value keeps `jcr:content`.
        let value = name.split_once(':').map_or(name, |(_, rest)| rest);
        state.add_dirty(string_field(NODE_NAME_FIELD, value, false));
    }

    /// §3.8's last branch: `:ancestors` over the node's **parent** path
    /// and `:depth` over its own.
    fn index_ancestors(&self, path: &str, state: &mut DocumentState) {
        let parent = parent_path_of(path);
        let analyzed = self.analyzer.tokens(field_names::ANCESTORS, &parent);
        state.add(text_field(field_names::ANCESTORS, &analyzed, None));
        let depth = i32::try_from(path.split('/').filter(|step| !step.is_empty()).count())
            .unwrap_or(i32::MAX);
        state.add(numeric_field(DEPTH_FIELD, integer_terms(depth)));
    }

    /// §3.9: the facet build pass, then the merged `:suggest`.
    ///
    /// `finalizeDoc` ignores the dirty flag — the two early returns above
    /// are the only ones — so a rule that indexes every node of its type
    /// writes a document holding `:path` and the node name alone.
    fn finalize(&self, state: DocumentState) -> MadeDocument {
        let DocumentState {
            fields,
            facet,
            dimensions,
            suggest_values,
            ..
        } = state;
        let mut fields = if facet { build_facets(fields) } else { fields };
        // LUCENE-5833: every `:suggest` value is joined with a newline and
        // analyzed once, so the field is the document's last and the
        // suggest tokenizer splits the values apart again.
        if !suggest_values.is_empty() {
            let joined = suggest_values.join("\n");
            let analyzed = self.analyzer.tokens(field_names::SUGGEST, &joined);
            fields.push(oak_text_field(field_names::SUGGEST, &analyzed, None));
        }
        MadeDocument {
            document: Document { fields },
            facet_dimensions: dimensions,
        }
    }
}

/// `FulltextDocumentMaker.getPropertyNode`: the node a definition's
/// property lives on, through its ancestors when the name is relative, or
/// `None` when an intermediate node does not exist.
fn property_node<'node>(
    node: &NodeState<'node>,
    definition: &PropertyDefinition,
) -> IndexResult<Option<NodeState<'node>>> {
    let mut current = *node;
    for ancestor in &definition.ancestors {
        let Some(child) = current.child_node(ancestor)? else {
            return Ok(None);
        };
        current = child;
    }
    Ok(Some(current))
}

/// `PropertyDefinition.nonRelativeName`.
fn leaf_name(definition: &PropertyDefinition) -> &str {
    definition
        .name
        .rsplit('/')
        .next()
        .unwrap_or(&definition.name)
}

/// The property a definition names, through its ancestors when the name
/// is relative — walking the subtree rather than looking a slash-bearing
/// name up as a property. A missing intermediate node is no property.
fn property_for(
    node: &NodeState<'_>,
    definition: &PropertyDefinition,
) -> IndexResult<Option<PropertyState>> {
    match property_node(node, definition)? {
        Some(owner) => Ok(owner.property(leaf_name(definition))?),
        None => Ok(None),
    }
}

/// Oak's `PathUtils.getParentPath`.
fn parent_path_of(path: &str) -> String {
    match path.rfind('/') {
        Some(0) => "/".to_owned(),
        Some(at) => path[..at].to_owned(),
        None => String::new(),
    }
}

/// `constructAnalyzedPropertyName`: `full:` before the name from V2.
fn analyzed_name(property_name: &str, format_version: i64) -> String {
    if format_version >= crate::index::lucene::documents::rules::DEFAULT_FORMAT_VERSION {
        format!("{ANALYZED_PREFIX}{property_name}")
    } else {
        property_name.to_owned()
    }
}

impl DocumentMaker<'_> {
    /// §3.4's **property form**: a binary and a match-all pattern are
    /// included outright, and every other value is matched as a string.
    fn includes_property_value(
        &self,
        property: &PropertyState,
        value: &PropertyValue,
        definition: &PropertyDefinition,
    ) -> IndexResult<bool> {
        if property.property_type == PropertyType::Binary {
            return Ok(true);
        }
        if definition.value_pattern.matches_all() {
            return Ok(true);
        }
        match value.as_text() {
            Some(text) => self.includes_value(&text, definition),
            None => Ok(false),
        }
    }

    /// §3.4's **bare form**, which is the same pattern over a value that
    /// is already a string. A match Java cannot finish fails the document
    /// the way Oak's commit fails.
    fn includes_value(&self, value: &str, definition: &PropertyDefinition) -> IndexResult<bool> {
        definition
            .value_pattern
            .matches(value, self.definition_path)
    }

    /// The definition-level `valueRegex`, applied with `Matcher.find` — a
    /// substring match — inside the per-property fulltext loop alone
    /// (`lucene-oak-documents.md` §3.4).
    fn passes_value_regex(&self, value: &str) -> IndexResult<bool> {
        let Some(crate::index::lucene::documents::rules::ValueRegex(pattern)) =
            &self.rules.value_regex
        else {
            return Ok(true);
        };
        pattern
            .find(value)
            .map_err(|error| IndexError::ValuePatternFailed {
                definition_path: self.definition_path.to_owned(),
                pattern: pattern.as_str().to_owned(),
                reason: error.to_string(),
            })
    }

    /// The epoch millisecond of a `DATE` value, which is the one refusal
    /// this stage raises.
    fn date_value(value: &PropertyValue, property_name: &str, path: &str) -> IndexResult<i64> {
        let text = value.as_text().unwrap_or_default();
        date_to_long(&text).map_err(|_| IndexError::UnparseableDate {
            value: format!("{path}@{property_name} = {text:?}"),
        })
    }
}
