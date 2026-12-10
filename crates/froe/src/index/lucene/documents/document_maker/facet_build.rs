//! Facet values: what `indexFacets` adds while the document is made,
//! parked as placeholder fields, then turned into their three fields by
//! the build pass (`lucene-oak-documents.md` §5).

use crate::content::PropertyType;
use crate::content::node::{PropertyState, PropertyValues};
use crate::content::provider::SegmentProvider;
use crate::index::IndexResult;
use crate::index::lucene::documents::facets::{FacetDimension, FacetValue, facet_field_name};
use crate::index::lucene::documents::rules::PropertyDefinition;
use crate::java_hash::JavaHashMap;

use super::{
    DocValue, DocumentMaker, DocumentState, Field, StoredValue, conversions, declared_type,
    doc_value_field, string_field, values_of,
};

impl DocumentMaker<'_> {
    /// §5.1: `FulltextDocumentMaker.indexFacets` and
    /// `LuceneDocumentMaker.indexFacetProperty`.
    ///
    /// ```java
    /// int tag = property.getType().tag();
    /// int idxDefinedTag = pd.getType();          // STRING when `type` is not set
    /// if (tag != idxDefinedTag) tag = idxDefinedTag;
    /// getFacetsConfig().setIndexFieldName(pname, facetFieldName);
    /// try {
    ///     if (tag == Type.STRINGS.tag() && property.isArray()) {
    ///         getFacetsConfig().setMultiValued(pname, true);
    ///         for (String value : property.getValue(Type.STRINGS))
    ///             if (value != null && !value.isEmpty()) doc.add(new SortedSetDocValuesFacetField(pname, value));
    ///         fieldAdded = true;
    ///     } else if (tag == Type.STRING.tag()) {
    ///         String value = property.getValue(Type.STRING);
    ///         if (!value.isEmpty()) { doc.add(…); fieldAdded = true; }
    ///     }
    /// } catch (Throwable e) { /* logged */ }
    /// ```
    ///
    /// The tag tested is the **declared** type's, `STRING` when the
    /// definition declares none, so an undeclared facet over a `LONG`,
    /// `BOOLEAN` or any other type is its values read as strings — and a
    /// declared non-string type adds no field at all, while the
    /// configuration still learns the dimension. `getValue(Type.STRINGS)`
    /// reads the whole list before the loop, so a value that throws (an
    /// external binary read as a string) adds none of the property's
    /// values. The array arm marks the document dirty even when every
    /// value was empty, the single arm only when it added its value.
    /// Measured in the pinned image: an undeclared facet over `5L` adds
    /// `n␟5`, over `[1L, 2L]` adds both and is multi-valued, one declared
    /// `Long` adds nothing, and `["", ""]` or `[]` alone still yield a
    /// document.
    pub(super) fn index_facet(
        provider: &dyn SegmentProvider,
        property: &PropertyState,
        definition: &PropertyDefinition,
        state: &mut DocumentState,
    ) -> IndexResult<()> {
        let string_tagged = declared_type(definition) == PropertyType::String;
        let array = matches!(property.values, PropertyValues::Multiple(_));
        // `setIndexFieldName` comes first, and `setMultiValued` before the
        // values are read: neither depends on what the conversion throws.
        state.dimensions.push(FacetDimension {
            name: property.name.clone(),
            multi_valued: string_tagged && array,
        });
        if !string_tagged {
            return Ok(());
        }
        let mut texts = Vec::new();
        for value in values_of(property) {
            match conversions::text(provider, value)? {
                Ok(text) => texts.push(text),
                // Caught as a `Throwable`: nothing of the property added.
                Err(_) => return Ok(()),
            }
        }
        let mut added = false;
        for text in texts {
            if text.is_empty() {
                continue;
            }
            state.add(pending_facet_field(
                &property.name,
                FacetValue {
                    dimension: property.name.clone(),
                    label: text,
                },
            ));
            added = true;
        }
        if added {
            state.facet = true;
        }
        if array || added {
            state.dirty = true;
        }
        Ok(())
    }
}

/// A facet value, parked under its dimension until the build pass turns
/// it into three fields. Oak's own `SortedSetDocValuesFacetField` is the
/// same placeholder.
fn pending_facet_field(property_name: &str, value: FacetValue) -> Field {
    let mut field = Field::stored(
        format!("{FACET_PENDING_PREFIX}{property_name}"),
        StoredValue::Text(value.label),
    );
    field.indexed = false;
    field
}

/// The name a parked facet value carries, which no document ever holds:
/// the build pass replaces every one of them.
const FACET_PENDING_PREFIX: &str = "\u{0}facet:";

/// §5.2: `FacetsConfig.build`, which re-emits the document with the
/// facet-derived fields first and the rest after, in their original
/// order.
///
/// The facet fields are collated into a `HashMap<String, List<…>>` keyed
/// by each dimension's index field name, `<dimension>_facet`, and
/// `processSSDVFacetFields` walks that map's entry set — so the
/// dimensions come out in **Java hash order**, each dimension's values in
/// the order they were added. Measured in the pinned image: dimensions
/// `zeta`, `alpha`, `m`, `beta`, `x1`, `jcr:title`, `tags` are emitted as
/// `beta`, `tags`, `alpha`, `x1`, `jcr:title`, `zeta`, `m`. The order
/// fixes the field numbers in `.fnm`.
pub(super) fn build_facets(fields: Vec<Field>) -> Vec<Field> {
    let mut by_field: JavaHashMap<Vec<FacetValue>> = JavaHashMap::new();
    let mut rest = Vec::new();
    for field in fields {
        let Some(property_name) = field.name.strip_prefix(FACET_PENDING_PREFIX) else {
            rest.push(field);
            continue;
        };
        let Some(StoredValue::Text(label)) = field.stored else {
            continue;
        };
        let value = FacetValue {
            dimension: property_name.to_owned(),
            label,
        };
        let index_field = facet_field_name(property_name);
        match by_field.get_mut(&index_field) {
            Some(values) => values.push(value),
            None => {
                by_field.insert(index_field, vec![value]);
            }
        }
    }
    let mut facet_fields = Vec::new();
    for (index_field, values) in by_field.iter() {
        for value in values {
            // There is no path only for an empty component, which the
            // maker already skipped.
            let Some(path) = value.to_path() else {
                continue;
            };
            facet_fields.push(doc_value_field(
                index_field,
                DocValue::SortedSet(vec![path.clone().into_bytes()]),
            ));
            facet_fields.push(string_field(index_field, &path, false));
            facet_fields.push(string_field(index_field, &value.dimension, false));
        }
    }
    facet_fields.extend(rest);
    facet_fields
}
