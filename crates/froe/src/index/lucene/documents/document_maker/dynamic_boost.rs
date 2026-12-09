//! `dynamicBoost`, and `similarityTags`: the two per-property branches of
//! `indexProperty` that write fields named by something other than the
//! property.
//!
//! `oak-search` 1.90.0 `FulltextDocumentMaker.indexDynamicBoost(doc,
//! propertyName, nodeName, nodeState)`, called inside `indexProperty`'s
//! last branch when `!definition.isDynamicBoostLiteEnabled() &&
//! pd.dynamicBoost`, wrapped in `catch (Exception e)` that logs:
//!
//! ```java
//! NodeState propertyNode = nodeState;
//! String parentName = PathUtils.getParentPath(propertyName);
//! for (String c : PathUtils.elements(parentName)) propertyNode = propertyNode.getChildNode(c);
//! for (String childNodeName : propertyNode.getChildNodeNames()) {
//!     NodeState dynaTag = propertyNode.getChildNode(childNodeName);
//!     PropertyState p = dynaTag.getProperty("name");
//!     if (p == null || p.isArray()) continue;
//!     String dynaTagValue = p.getValue(Type.STRING);
//!     p = dynaTag.getProperty("confidence");
//!     if (p == null || p.isArray()) continue;
//!     double dynaTagConfidence;
//!     try { dynaTagConfidence = p.getValue(Type.DOUBLE); }
//!     catch (NumberFormatException e) { continue; }
//!     if (!Double.isFinite(dynaTagConfidence)) continue;
//!     if (indexDynamicBoost(doc, parentName, nodeName, dynaTagValue, dynaTagConfidence)) added = true;
//! }
//! ```
//!
//! and `oak-lucene` 1.90.0 `LuceneDocumentMaker.indexDynamicBoost(doc,
//! parent, nodeName, value, confidence)`:
//!
//! ```java
//! List<String> tokens = new ArrayList<>(Arrays.asList(value.replaceAll("\\\\", "").split("[:/]")));
//! if (tokens.size() > 1) tokens.add(value);
//! for (String token : tokens) {
//!     if (!token.isEmpty()) {
//!         AugmentedField f = new AugmentedField(parent + "/" + token.toLowerCase(), confidence);
//!         if (doc.getField(f.name()) == null) { doc.add(f); added = true; }
//!     }
//! }
//! ```
//!
//! An `AugmentedField` is indexed, untokenized, `DOCS_ONLY`, unstored,
//! norms kept, value `"1"`, boost `(float) confidence`. Any other exception
//! out of the loop — a tag name that is an external binary, a confidence
//! that is an unparseable `DATE` — ends it, the fields added so far kept.

use super::conversions::{self, Thrown};
use super::{DocumentMaker, DocumentState, text_field};
use crate::content::node::{NodeState, PropertyState, PropertyValues};
use crate::content::provider::SegmentProvider;
use crate::index::lucene::codec::postings::IndexOptions;
use crate::index::lucene::writer::{Field, Token};
use crate::index::{IndexError, IndexResult};

/// `FulltextDocumentMaker.DYNAMIC_BOOST_TAG_NAME`.
const TAG_NAME: &str = "name";
/// `FulltextDocumentMaker.DYNAMIC_BOOST_TAG_CONFIDENCE`.
const TAG_CONFIDENCE: &str = "confidence";
/// `FieldNames.SIMILARITY_TAGS`.
const SIMILARITY_TAGS_FIELD: &str = "simtags";

impl DocumentMaker<'_> {
    /// `indexDynamicBoost` for one property, from `root` — the node state
    /// `indexProperty` was handed.
    pub(super) fn index_dynamic_boost(
        root: &NodeState<'_>,
        property_name: &str,
        state: &mut DocumentState,
    ) -> IndexResult<()> {
        let provider = root.provider();
        let parent = match property_name.rfind('/') {
            Some(at) => &property_name[..at],
            None => "",
        };
        let mut node = *root;
        for element in parent.split('/').filter(|element| !element.is_empty()) {
            match node.child_node(element)? {
                Some(child) => node = child,
                // `getChildNode` of a missing child is a non-existent
                // state, which has no children.
                None => return Ok(()),
            }
        }
        for (_, tag) in node.child_node_entries()? {
            let Some(value) = single(tag.property(TAG_NAME)?) else {
                continue;
            };
            let Ok(value) = conversions::text(provider, &value)? else {
                break;
            };
            let Some(confidence) = single(tag.property(TAG_CONFIDENCE)?) else {
                continue;
            };
            let confidence = match conversions::double(provider, &confidence)? {
                Ok(confidence) => confidence,
                Err(Thrown::NumberFormat) => continue,
                Err(Thrown::Other) => break,
            };
            if !confidence.is_finite() {
                continue;
            }
            add_augmented_fields(parent, &value, confidence, state);
        }
        Ok(())
    }

    /// `indexSimilarityTag`: the property's single value as a stored,
    /// analyzed `simtags` field.
    ///
    /// ```java
    /// doc.add(new TextField(FieldNames.SIMILARITY_TAGS, property.getValue(Type.STRING), Field.Store.YES));
    /// return true;
    /// ```
    ///
    /// `getValue(Type.STRING)` of a multi-valued property fails
    /// `Validate.checkState(type.isArray())` with an
    /// `IllegalStateException` nothing catches.
    pub(super) fn index_similarity_tag(
        &self,
        provider: &dyn SegmentProvider,
        property: &PropertyState,
        state: &mut DocumentState,
    ) -> IndexResult<()> {
        let PropertyValues::Single(value) = &property.values else {
            return Err(IndexError::DocumentFailed {
                path: state.path.clone(),
                exception: "IllegalStateException".to_owned(),
                details: format!(
                    "the similarityTags property {} is multi-valued and is read as one value",
                    property.name
                ),
            });
        };
        let text = conversions::text_or_failure(provider, (&state.path, &property.name), value)?;
        let analyzed = self.analyzer.tokens(SIMILARITY_TAGS_FIELD, &text);
        state.add_dirty(text_field(SIMILARITY_TAGS_FIELD, &analyzed, Some(&text)));
        Ok(())
    }
}

/// A single-valued property's value; `None` for an absent or array one.
fn single(property: Option<PropertyState>) -> Option<crate::content::PropertyValue> {
    match property?.values {
        PropertyValues::Single(value) => Some(value),
        PropertyValues::Multiple(_) => None,
    }
}

/// `LuceneDocumentMaker.indexDynamicBoost(doc, parent, nodeName, value,
/// confidence)`.
fn add_augmented_fields(parent: &str, value: &str, confidence: f64, state: &mut DocumentState) {
    let mut tokens = split_on_separators(&value.replace('\\', ""));
    if tokens.len() > 1 {
        // The actual name, which is not among the tokens.
        tokens.push(value.to_owned());
    }
    for token in tokens {
        if token.is_empty() {
            continue;
        }
        let name = format!("{parent}/{}", token.to_lowercase());
        if state.fields.iter().any(|field| field.name == name) {
            continue;
        }
        state.add_dirty(augmented_field(name, confidence));
    }
}

/// `String.split("[:/]")`: no match gives the whole text; a match at the
/// start gives a leading empty string; trailing empty strings are dropped.
fn split_on_separators(text: &str) -> Vec<String> {
    if !text.contains([':', '/']) {
        return vec![text.to_owned()];
    }
    let mut parts: Vec<String> = text.split([':', '/']).map(str::to_owned).collect();
    while parts.last().is_some_and(String::is_empty) {
        parts.pop();
    }
    parts
}

/// `LuceneDocumentMaker.AugmentedField`.
fn augmented_field(name: String, confidence: f64) -> Field {
    let mut field = Field::indexed(
        name,
        IndexOptions::Documents,
        vec![Token {
            bytes: b"1".to_vec(),
            position_increment: 1,
            start_offset: 0,
            end_offset: 1,
        }],
    );
    field.omit_norms = false;
    field.final_offset = 1;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "Field.setBoost((float) weight): Java's narrowing rounds to nearest as `as` does"
    )]
    {
        field.boost = confidence as f32;
    }
    field
}

#[cfg(test)]
mod tests {
    use super::split_on_separators;

    #[test]
    fn the_split_follows_java_string_split() {
        assert_eq!(split_on_separators("plain"), ["plain"]);
        assert_eq!(split_on_separators(""), [""]);
        assert_eq!(split_on_separators("a:b/c"), ["a", "b", "c"]);
        assert_eq!(split_on_separators(":a"), ["", "a"]);
        assert_eq!(split_on_separators("a::"), ["a"]);
        assert_eq!(split_on_separators("a:/b"), ["a", "", "b"]);
        let none: [&str; 0] = [];
        assert_eq!(split_on_separators(":/"), none);
    }
}
