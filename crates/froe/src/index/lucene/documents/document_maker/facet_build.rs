//! Facet values: parked as placeholder fields while the document is
//! made, then turned into their three fields by the build pass
//! (`lucene-oak-documents.md` §5.2).

use crate::index::lucene::documents::facets::{FacetValue, facet_field_name};

use super::{DocValue, Field, StoredValue, doc_value_field, string_field};

/// A facet value, parked under its dimension until the build pass turns
/// it into three fields. Oak's own `SortedSetDocValuesFacetField` is the
/// same placeholder.
pub(super) fn pending_facet_field(property_name: &str, value: FacetValue) -> Field {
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

/// §5.2: the build pass re-emits the document with the facet-derived
/// fields first and the rest after, in their original order.
pub(super) fn build_facets(fields: Vec<Field>) -> Vec<Field> {
    let mut facet_fields = Vec::new();
    let mut rest = Vec::new();
    for field in fields {
        let Some(property_name) = field.name.strip_prefix(FACET_PENDING_PREFIX) else {
            rest.push(field);
            continue;
        };
        let Some(StoredValue::Text(label)) = field.stored else {
            continue;
        };
        let index_field = facet_field_name(property_name);
        let value = FacetValue {
            dimension: property_name.to_owned(),
            label,
        };
        // There is no path only for an empty component, which the maker
        // already skipped.
        let Some(path) = value.to_path() else {
            continue;
        };
        facet_fields.push(doc_value_field(
            &index_field,
            DocValue::SortedSet(vec![path.clone().into_bytes()]),
        ));
        facet_fields.push(string_field(&index_field, &path, false));
        facet_fields.push(string_field(&index_field, &value.dimension, false));
    }
    facet_fields.extend(rest);
    facet_fields
}
