//! `getSort(plan)` (QI §3.6.1): the Lucene `Sort` of a plan that serves
//! an order, over the `:dv` doc-values fields.

use super::{RequestPlan, RequestProperty};
use crate::index::lucene::search::scoring::searcher::{SortField, SortType};
use crate::query::QueryError;
use crate::query::model::index_api::{IndexPlan, OrderEntry};
use crate::query::model::values::PropertyType;
use crate::query::model::values::conversion::INDEX_OUT_OF_BOUNDS;

/// `IndexDefinition.NATIVE_SORT_ORDER`'s property: the score.
const NATIVE_SORT_PROPERTY: &str = "jcr:score";

/// `FieldNames.createDocValFieldName`.
fn doc_values_field(name: &str) -> String {
    format!(":dv{name}")
}

/// `removeNativeSort(sortOrder)`: the entries that are not `jcr:score`.
pub(crate) fn remove_native_sort(order: &[OrderEntry]) -> Vec<&OrderEntry> {
    order
        .iter()
        .filter(|entry| entry.property_name != NATIVE_SORT_PROPERTY)
        .collect()
}

/// `planResult.getOrderedProperty(index)`: `sortedProperties.get(index)`,
/// with `ArrayList`'s `IndexOutOfBoundsException` past its end.
///
/// # Errors
///
/// That exception.
pub(crate) fn ordered_property(
    plan_result: &dyn RequestPlan,
    index: usize,
) -> Result<&RequestProperty, QueryError> {
    let properties = plan_result.ordered_properties();
    properties.get(index).ok_or_else(|| {
        QueryError::new(
            INDEX_OUT_OF_BOUNDS,
            format!(
                "Index {index} out of bounds for length {}",
                properties.len()
            ),
        )
    })
}

/// `toLuceneSortType(oe, defn)`: the definition's type when defined, else
/// the entry's; LONG and DATE sort as `LONG`, DOUBLE as `DOUBLE`, every
/// other type (`UNDEFINED` included) as `STRING`.
fn sort_type(entry: &OrderEntry, definition: &RequestProperty) -> SortType {
    match definition.property_type.or(entry.property_type) {
        Some(PropertyType::Long | PropertyType::Date) => SortType::Long,
        Some(PropertyType::Double) => SortType::Double,
        _ => SortType::String,
    }
}

/// `getSort(plan)`: `None` without a sort order or when only `jcr:score`
/// entries are left (score order); else one `SortField(":dv" + name,
/// type, descending)` per remaining entry, the `i`th typed by
/// `getOrderedProperty(i)`.
///
/// # Errors
///
/// `getOrderedProperty`'s `IndexOutOfBoundsException` when the plan has
/// fewer ordered properties than entries.
pub(crate) fn sort(
    plan: &IndexPlan,
    plan_result: &dyn RequestPlan,
) -> Result<Option<Vec<SortField>>, QueryError> {
    let Some(order) = plan.sort_order.as_deref() else {
        return Ok(None);
    };
    if order.is_empty() {
        return Ok(None);
    }
    let mut fields = Vec::new();
    for (index, entry) in remove_native_sort(order).into_iter().enumerate() {
        let definition = ordered_property(plan_result, index)?;
        fields.push(SortField {
            // An ordered definition's name: no unpaired surrogate.
            field: doc_values_field(entry.property_name.lossy()),
            sort_type: sort_type(entry, definition),
            reverse: entry.descending,
        });
    }
    Ok((!fields.is_empty()).then_some(fields))
}
