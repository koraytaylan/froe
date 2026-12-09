//! §3.5: the ordered doc value, under `:dv<name>`.
//!
//! `oak-search` 1.90.0 `FulltextDocumentMaker.addTypedOrderedFields` and
//! `oak-lucene` `LuceneDocumentMaker.indexTypeOrderedFields`:
//!
//! ```java
//! if (property.getType().isArray()) { log.warn(…); return false; }
//! int tag = property.getType().tag();
//! int idxDefinedTag = pd.getType();          // STRING when `type` is not set
//! if (tag != idxDefinedTag) tag = idxDefinedTag;
//! try {
//!     if (tag == LONG)         f = new NumericDocValuesField(name, property.getValue(Type.LONG));
//!     else if (tag == DATE)    f = new NumericDocValuesField(name, FieldFactory.dateToLong(property.getValue(Type.DATE)));
//!     else if (tag == DOUBLE)  f = new DoubleDocValuesField(name, property.getValue(Type.DOUBLE));
//!     else if (tag == BOOLEAN) f = new SortedDocValuesField(name, new BytesRef(property.getValue(Type.BOOLEAN).toString()));
//!     else if (tag == STRING)  f = new SortedDocValuesField(name, getTruncatedBytesRef(…, property.getValue(Type.STRING), …));
//!     if (f != null && includePropertyValue(property, 0, pd)) {
//!         if (doc.getField(f.name()) == null) { doc.add(f); fieldAdded = true; }
//!     }
//! } catch (Exception e) { /* logged */ }
//! ```
//!
//! The type is the **declared** one, `STRING` when the definition declares
//! none — `PropertyDefinition.getType()` returns `PropertyType.STRING` when
//! `isTypeDefined()` is false — and the value is converted to it; whatever
//! the conversion throws is caught, and no field is added.

use super::conversions::{self, Thrown};
use super::type_of_name;
use super::{DOC_VALUE_PREFIX, DocumentMaker, DocumentState, doc_value_field, truncated_doc_value};
use crate::content::PropertyType;
use crate::content::node::{PropertyState, PropertyValues};
use crate::content::provider::SegmentProvider;
use crate::index::IndexResult;
use crate::index::lucene::analysis::numeric::date_to_long;
use crate::index::lucene::documents::rules::PropertyDefinition;
use crate::index::lucene::writer::DocValue;

impl DocumentMaker<'_> {
    /// The ordered doc value of `property`, under `:dv` and the
    /// property's name.
    pub(super) fn index_ordered(
        &self,
        provider: &dyn SegmentProvider,
        property: &PropertyState,
        definition: &PropertyDefinition,
        state: &mut DocumentState,
    ) -> IndexResult<()> {
        let PropertyValues::Single(value) = &property.values else {
            // Ordered doc values are single-valued: Oak warns and adds
            // nothing at all, the typed and analyzed fields unaffected.
            return Ok(());
        };
        let declared = definition
            .declared_type
            .as_deref()
            .and_then(type_of_name)
            .unwrap_or(PropertyType::String);
        let converted = match declared {
            PropertyType::Long => conversions::long(provider, value)?.map(DocValue::Numeric),
            PropertyType::Date => conversions::text(provider, value)?.and_then(|text| {
                date_to_long(&text)
                    .map(DocValue::Numeric)
                    .map_err(|_| Thrown::Other)
            }),
            // The doc value is the **raw bits**, where the indexed term is
            // the sortable long.
            PropertyType::Double => conversions::double(provider, value)?
                .map(|number| DocValue::Numeric(number.to_bits().cast_signed())),
            PropertyType::Boolean => conversions::boolean(provider, value)?
                .map(|flag| DocValue::Sorted(flag.to_string().into_bytes())),
            PropertyType::String => conversions::text(provider, value)?
                .map(|text| DocValue::Sorted(truncated_doc_value(&text))),
            _ => return Ok(()),
        };
        let Ok(doc_value) = converted else {
            return Ok(());
        };
        if !self.includes_property_value(property, value, definition)? {
            return Ok(());
        }
        let name = format!("{DOC_VALUE_PREFIX}{}", property.name);
        if state.doc_value_names.contains(&name) {
            // `if (doc.getField(f.name()) == null)`: a duplicate is
            // dropped, not overwritten.
            return Ok(());
        }
        state.doc_value_names.insert(name.clone());
        state.add_dirty(doc_value_field(&name, doc_value));
        Ok(())
    }
}
