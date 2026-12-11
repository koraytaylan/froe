//! The entry-count estimate of a Lucene plan, bit-exactly (QI §3.4,
//! QE §6.5.3): `FulltextIndexPlanner.estimatedEntryCount` and
//! `getMaxPossibleNumDocs`, in Java `int`, `long` and `double` arithmetic
//! as oak-search 1.90.0 writes it.
//!
//! `oak.fulltext.useActualEntryCount` is its default, `true`, in the image:
//! the compat branch (`estimatedEntryCount_Compat`) is never taken.
//! `improvedIsNullCost` is the feature toggle `FT_OAK-10532`, registered
//! disabled ([`Settings::improved_is_null_cost`]).
//!
//! [`Settings::improved_is_null_cost`]: crate::query::model::settings::Settings

use crate::query::model::filter::{Filter, PathRestriction, PropertyRestriction};

use super::statistics::{IndexStatistics, NULL_PROPS};

/// `estimatedEntryCount()` of `defaultPlan()`: the definition's
/// `entryCount` when it defines one, else `numDocs`.
pub(crate) fn default_entry_count(entry_count: Option<i64>, statistics: &IndexStatistics) -> i64 {
    entry_count.unwrap_or_else(|| i64::from(statistics.num_docs()))
}

/// One planned property: its key in `PlanResult.propDefns`, whether the
/// key is a relative restriction name (`relPropMapping` has it), and the
/// definition's `weight`.
pub(crate) struct PlannedProperty<'a> {
    /// The restriction name the definition was planned for.
    pub(crate) key: &'a str,
    /// `relPropMapping.containsKey(key)`.
    pub(crate) relative: bool,
    /// `pd.weight`.
    pub(crate) weight: i64,
}

/// `getMaxPossibleNumDocs(result.propDefns, filter)` (QI §3.4).
///
/// The properties are `propDefns`' entries; the result does not depend on
/// their order, as every branch only lowers a running minimum.
pub(crate) fn max_possible_num_docs<'a>(
    properties: impl IntoIterator<Item = PlannedProperty<'a>>,
    filter: &Filter,
    statistics: &IndexStatistics,
    evaluate_path_restrictions: bool,
    improved_is_null_cost: bool,
) -> i32 {
    let mut min_num_docs = statistics.num_docs();
    for property in properties {
        // `if (result.relPropMapping.containsKey(key)) key = getName(key)`.
        let key = if property.relative {
            property.key.rsplit('/').next().unwrap_or(property.key)
        } else {
            property.key
        };
        let restriction = filter.property_restriction(key);
        let field_name = if improved_is_null_cost
            && restriction.is_some_and(PropertyRestriction::is_null_restriction)
        {
            NULL_PROPS
        } else {
            key
        };
        let doc_count = statistics.doc_count_for(field_name);
        if doc_count == -1 {
            continue;
        }
        let mut weight = property.weight;
        if let Some(restriction) = restriction {
            if restriction.is_not_null_restriction()
                || (improved_is_null_cost && restriction.is_null_restriction())
            {
                weight = 1;
            } else if weight > 1 && !is_equality_restriction(restriction) {
                weight = weight.min(3);
            }
        }
        if weight > 1 {
            // `Math.ceil((double) docCntForField / weight)`: both operands
            // widened to `double`, exactly (an `int` and an `int` weight).
            #[expect(
                clippy::cast_precision_loss,
                reason = "Java widens the int weight to double; |weight| < 2^31 is exact"
            )]
            let scaled = (f64::from(doc_count) / weight as f64).ceil();
            if f64::from(min_num_docs) < scaled {
                continue;
            }
            // `(int) scaledDocCnt`: below `minNumDocs`, so in range.
            #[expect(
                clippy::cast_possible_truncation,
                reason = "Java's (int) cast of a value already below an int"
            )]
            {
                min_num_docs = scaled as i32;
            }
        } else if doc_count < min_num_docs {
            min_num_docs = doc_count;
        }
    }
    if evaluate_path_restrictions {
        match filter.path_restriction {
            PathRestriction::Exact | PathRestriction::Parent => min_num_docs = 1,
            PathRestriction::DirectChildren => min_num_docs /= 2,
            PathRestriction::NoRestriction => {}
            PathRestriction::AllChildren => {
                min_num_docs = java_int_of(f64::from(min_num_docs) * 0.9);
            }
        }
    }
    min_num_docs
}

/// `isEqualityRestriction(pr)`: `pr.first != null && pr.first == pr.last`,
/// a reference test only `EQUAL` with a value passes, as it alone sets
/// both bounds (`PropertyRestriction`'s type docs).
fn is_equality_restriction(restriction: &PropertyRestriction) -> bool {
    restriction.first.is_some() && restriction.last.is_some()
}

/// Java's `(int)` narrowing of a `double`: toward zero, `NaN` to `0`, and
/// saturating at the `int` range.
#[expect(
    clippy::cast_possible_truncation,
    reason = "Rust's float-to-int `as` is Java's (int) narrowing: toward zero, saturating, NaN to 0"
)]
fn java_int_of(value: f64) -> i32 {
    value as i32
}

/// `definition.getCostPerEntry() / costPerEntryFactor`, the factor being
/// `1 + sortOrder.size()` (`int`, widened to `double`).
pub(crate) fn cost_per_entry(definition_cost_per_entry: f64, sort_order_size: usize) -> f64 {
    let factor = 1 + i32::try_from(sort_order_size).unwrap_or(i32::MAX - 1);
    definition_cost_per_entry / f64::from(factor)
}
