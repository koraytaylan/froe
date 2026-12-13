//! `useInSimilarity`: the `sim:<name>` and `simbin:<name>` fields.
//!
//! `oak-search` 1.90.0 `FulltextDocumentMaker.indexProperty` takes a
//! **binary** `useInSimilarity` property before every other branch — the
//! fulltext binary branch included — and, when `indexSimilarityBinaries`
//! holds, reads its blob whole; a string value reaches
//! `indexSimilarityStrings` from inside the per-value loop, under
//! `nodeScopeIndex`, when `indexSimilarityStrings` holds. Both catch every
//! exception and log it.
//!
//! `oak-lucene` 1.90.0 `FieldFactory`: `sim:<name>` is a stored `TextField`
//! of the value — for a binary, `SimSearchUtils.toDoubleString`, its
//! big-endian doubles in `Double.toString` joined by a space — which the
//! writer configuration analyzes with `LSHAnalyzer`; with
//! `similarityRerank` (the default) `simbin:<name>` is a `StoredField` of
//! the bytes — the blob's, or for a string `SimSearchUtils.toByteArray`
//! of its comma-separated `Double.parseDouble`s. The name is the property
//! definition's own (a pattern's text, for a regular-expression one).

use crate::content::node::{PropertyState, PropertyValues};
use crate::content::property::double_to_text;
use crate::content::{BinaryValue, PropertyValue};
use crate::index::lucene::documents::rules::{IndexingRules, PropertyDefinition};
use crate::index::lucene::writer::{Field, StoredValue};
use crate::index::{IndexError, IndexResult};

use super::{DocumentMaker, DocumentState, text_field};

/// `FieldNames.SIMILARITY_PREFIX`.
const SIMILARITY_PREFIX: &str = "sim:";
/// `FieldNames.SIMILARITY_BINARY_PREFIX`.
const SIMILARITY_BINARY_PREFIX: &str = "simbin:";

/// The fields `IndexWriterUtils` gives `LSHAnalyzer`: `sim:<name>` of every
/// `useInSimilarity` property definition of every defined rule.
pub(super) fn similarity_fields(rules: &IndexingRules) -> Vec<String> {
    let mut names = Vec::new();
    for rule in &rules.rules {
        let definitions = rule
            .properties
            .values()
            .chain(rule.patterns.iter().map(|(_, definition)| definition));
        for definition in definitions {
            if definition.use_in_similarity {
                names.push(format!("{SIMILARITY_PREFIX}{}", definition.name));
            }
        }
    }
    names
}

impl DocumentMaker<'_> {
    /// `indexSimilarityBinaries`, for a binary `useInSimilarity` property:
    /// whether the document became dirty.
    pub(super) fn index_similarity_binary(
        &self,
        provider: &dyn crate::content::provider::SegmentProvider,
        property: &PropertyState,
        definition: &PropertyDefinition,
        state: &mut DocumentState,
    ) -> IndexResult<()> {
        if !self.rules.index_similarity.0 {
            return Ok(());
        }
        // `getValue(Type.BINARY)` of an array throws, and the branch's
        // `catch` drops it.
        let PropertyValues::Single(PropertyValue::Binary(binary)) = &property.values else {
            return Ok(());
        };
        let bytes = match binary {
            BinaryValue::Inline {
                record_identifier, ..
            } => crate::content::value::read_binary_content(provider, *record_identifier)?,
            BinaryValue::External { blob_identifier } => {
                return Err(IndexError::Record(
                    crate::Error::ExternalBinaryContentUnavailable {
                        blob_identifier: blob_identifier.clone(),
                    },
                ));
            }
        };
        let text = bytes
            .as_chunks::<8>()
            .0
            .iter()
            .map(|chunk| double_to_text(f64::from_be_bytes(*chunk)))
            .collect::<Vec<_>>()
            .join(" ");
        self.add_similarity_field(definition, &text, state);
        if definition.similarity_rerank {
            state.add(binary_similarity_field(definition, bytes));
        }
        state.dirty = true;
        Ok(())
    }

    /// `indexSimilarityStrings`, for one value of the per-value loop.
    pub(super) fn index_similarity_string(
        &self,
        definition: &PropertyDefinition,
        value: &str,
        state: &mut DocumentState,
    ) {
        if !self.rules.index_similarity.1 {
            return;
        }
        self.add_similarity_field(definition, value, state);
        if definition.similarity_rerank
            && let Some(bytes) = doubles_of(value)
        {
            state.add(binary_similarity_field(definition, bytes));
        }
    }

    fn add_similarity_field(
        &self,
        definition: &PropertyDefinition,
        value: &str,
        state: &mut DocumentState,
    ) {
        let name = format!("{SIMILARITY_PREFIX}{}", definition.name);
        let analyzed = self.analyzer.tokens(&name, value);
        state.add(text_field(&name, &analyzed, Some(value)));
    }
}

/// `new StoredField("simbin:" + name, bytes)`.
fn binary_similarity_field(definition: &PropertyDefinition, bytes: Vec<u8>) -> Field {
    Field::stored(
        format!("{SIMILARITY_BINARY_PREFIX}{}", definition.name),
        StoredValue::Binary(bytes),
    )
}

/// `SimSearchUtils.toByteArray(String)`: `value.split(",")`, each through
/// `Double.parseDouble`, as big-endian doubles — `None` where a part
/// throws `NumberFormatException`.
fn doubles_of(value: &str) -> Option<Vec<u8>> {
    let mut parts: Vec<&str> = value.split(',').collect();
    // `String.split` drops trailing empty strings, unless every part is
    // empty and the input was too.
    if !value.is_empty() {
        while parts.last().is_some_and(|part| part.is_empty()) {
            parts.pop();
        }
    }
    let mut bytes = Vec::with_capacity(parts.len() * 8);
    for part in parts {
        bytes.extend_from_slice(&crate::java::parse_java_double(part)?.to_be_bytes());
    }
    Some(bytes)
}
