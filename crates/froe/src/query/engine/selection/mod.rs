//! Index selection: the plans each offered index gives a selector's
//! filter, the skip rule, advanced plans, traversal last and Oak's tie
//! order, the cheapest candidate, and the join order; with `EXPLAIN` and
//! `MEASURE` in its `explain` child.
//!
//! QE §3.2, §5 (§5.1–§5.5) and §8.1 specify the selection, and QE §10 and
//! QL §12.5 the plan text. Task 1332 `select-plans-and-order-joins` of
//! plan 0013 fills this module; task 1334 `explain-and-measure` fills
//! `explain`.
//!
//! The code ports `oak-core` `query/QueryImpl.java`
//! (`getBestSelectorExecutionPlan`, `scaleEntryCount`, `getSortOrder`,
//! `canSortByIndex`, `verifyNotPotentiallySlow`) and the operands'
//! `getFunction`/`getOrderEntry` (`query/ast/*Impl.java`) of Apache
//! Jackrabbit Oak 1.90.0, read at the tag, each cited at its site.
//!
//! * [`best_plan`] — one selector's plan over the offered indexes, then
//!   traversal (QE §5.1–§5.5);
//! * [`join`] — the source tree, the greedy inner-join order (QE §3.2) and
//!   nested-loop execution with outer joins (QE §8.1);
//! * [`row`] — the row view evaluation reads: each selector's current
//!   index row over the store's session tree (QE §4.5, §9);
//! * `explain` — the plan texts and measure rows (task 1334).
//!
//! **Deviation (SCOPE):** the traversal failure text names `froe query`
//! as its caller where Oak names a Java stack frame (QL §16).

#![allow(
    dead_code,
    reason = "run-the-engine (task 1338) prepares, selects and executes through this module"
)]

pub(crate) mod explain;
pub(crate) mod join;
pub(crate) mod row;

use crate::query::QueryError;
use crate::query::engine::normalise::{OakNames, normalize_property_name};
use crate::query::indexes::traversal::TraversingIndex;
use crate::query::model::ast::{DynamicOperand, Ordering, Traversal};
use crate::query::model::filter::{Filter, PathRestriction};
use crate::query::model::index_api::{IndexPlan, OrderEntry, QueryContext, QueryIndex};
use crate::query::model::settings::Settings;
use crate::query::model::values::{JavaText, PropertyType};
use crate::query::model::values::conversion::{ILLEGAL_ARGUMENT, NULL_POINTER};

/// `QueryConstants.FUNCTION_RESTRICTION_PREFIX`.
pub(crate) const FUNCTION_RESTRICTION_PREFIX: &str = "function*";

/// `JoinConditionImpl.SPECIAL_PATH_PREFIX`: a join's placeholder path.
const SPECIAL_PATH_PREFIX: &str = "//";

/// How close two minimum costs must be for the skip rule to keep looking
/// (QE §5.1).
const SAME_MINIMUM_COST: f64 = 0.00001;

/// `IndexUtils.getCaller(settings.getIgnoredClassNamesInCallTrace())` in
/// the image: the ignored-class list is empty unless the inactive
/// `QueryEngineSettingsService` or JMX sets it (QE §1.2), and an empty list
/// answers this text, not a stack frame (QE §5.5).
const CALLER: &str = "(<function not configured>)";

/// The index a selector's plan runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChosenIndex {
    /// The offered index at this position of the list given to
    /// [`best_plan`] (the provider's order, before sorting).
    Offered(usize),
    /// `TraversingIndex`.
    Traversal,
}

/// `SelectorExecutionPlan`: the index a selector runs, its plan and the
/// cost that chose it.
pub(crate) struct SelectorExecutionPlan {
    /// The selector, numbered in `QueryImpl.selectors` order.
    pub(crate) selector: usize,
    /// `getIndex()`.
    pub(crate) index: ChosenIndex,
    /// The plan: an advanced index's `IndexPlan`, or the one plan of a
    /// simple index (its `getCost` in [`IndexPlan::simple_cost`]) that
    /// carries the preparing filter.
    pub(crate) plan: IndexPlan,
    /// `getEstimatedCost()`.
    pub(crate) cost: f64,
}

impl SelectorExecutionPlan {
    /// `getIndexPlan() != null`: the plan came from an
    /// `AdvancedQueryIndex` (QE §3.4, §10.1).
    pub(crate) fn is_advanced(&self) -> bool {
        self.plan.simple_cost.is_none()
    }
}

/// What [`best_plan`] answers: the plan, and the value
/// `getBestSelectorExecutionPlan` leaves in the query's
/// `potentiallySlowTraversalQuery` (QE §5.5).
pub(crate) struct Selection {
    /// The plan.
    pub(crate) plan: SelectorExecutionPlan,
    /// No index answered, and traversal of this filter is potentially slow.
    pub(crate) potentially_slow: bool,
}

/// The tie-break's `p.getPlanName().compareTo(…)` when the challenging
/// plan's name is `null` (probed in the image,
/// `tests/fixtures/query-engine/`).
const CHALLENGER_NAME_NULL: &str = "Cannot invoke \"String.compareTo(String)\" because the \
     return value of \"org.apache.jackrabbit.oak.spi.query.QueryIndex$IndexPlan.getPlanName()\" \
     is null";

/// `String.compareTo(null)` inside the JDK when the best plan's name is
/// `null` (probed in the image).
const BEST_NAME_NULL: &str = "Cannot read field \"value\" because \"anotherString\" is null";

/// `p.getPlanName().compareTo(bestPlan.getPlanName()) < 0`: whether the
/// challenging advanced plan of the same cost wins the tie. A plan name
/// of `""` is Java's `null` (a compatVersion 1 `LuceneIndex` plan, the
/// only advanced plan without a name: [`IndexPlan::plan_name`] cannot hold
/// `null`), which throws Oak's `NullPointerException`.
fn wins_tie(challenger: &IndexPlan, best: &IndexPlan) -> Result<bool, QueryError> {
    if challenger.plan_name.is_empty() {
        return Err(QueryError::new(NULL_POINTER, CHALLENGER_NAME_NULL));
    }
    if best.plan_name.is_empty() {
        return Err(QueryError::new(NULL_POINTER, BEST_NAME_NULL));
    }
    Ok(compare_utf16(&challenger.plan_name, &best.plan_name).is_lt())
}

/// `saturatedAdd(offset.orElse(0), limit.orElse(Long.MAX_VALUE))`: the most
/// entries a plan needs to read (QE §5.1).
pub(crate) fn max_entry_count(offset: Option<i64>, limit: Option<i64>) -> i64 {
    offset
        .unwrap_or(0)
        .saturating_add(limit.unwrap_or(i64::MAX))
}

/// `getBestSelectorExecutionPlan(rootState, filter, indexProvider, true)`
/// (QE §5.1–§5.5): the offered `indexes` (in the provider's order) are
/// stably sorted by minimum cost and asked in turn, stopping once a
/// minimum cost exceeds the best cost; then traversal, taken when it is
/// cheaper or when nothing else had a finite cost.
///
/// `selector` is the filter's selector, numbered in `QueryImpl.selectors`
/// order; `sort_order` is [`sort_order`] of the query's orderings for it
/// (passed to the indexes as an empty list when `None`); `max_entry_count`
/// is [`max_entry_count`].
///
/// # Errors
///
/// What an index raises while planning, a counter that cannot be read, or
/// the tie-break's `NullPointerException` ([`wins_tie`]).
pub(crate) fn best_plan(
    selector: usize,
    indexes: &[&dyn QueryIndex],
    filter: &Filter,
    sort_order: Option<&[OrderEntry]>,
    max_entry_count: i64,
    cx: &QueryContext<'_>,
) -> Result<Selection, QueryError> {
    // `sorted(MINIMAL_COST_ORDERING)`: a stable sort.
    let mut order: Vec<usize> = (0..indexes.len()).collect();
    order.sort_by(|&a, &b| {
        indexes[a]
            .minimum_cost()
            .total_cmp(&indexes[b].minimum_cost())
    });
    let mut best_cost = f64::INFINITY;
    // The best index (its position) and its plan; Oak's `bestPlan` is the
    // plan only when it is advanced.
    let mut best: Option<(usize, IndexPlan)> = None;
    for position in order {
        let index = indexes[position];
        let minimum_cost = index.minimum_cost();
        if minimum_cost > best_cost {
            // `bestIndex` is set whenever `bestCost` is finite.
            let best_minimum = best
                .as_ref()
                .map_or(f64::NAN, |(at, _)| indexes[*at].minimum_cost());
            if (minimum_cost - best_minimum).abs() >= SAME_MINIMUM_COST {
                break;
            }
        }
        let plans = index.plans(filter, sort_order.unwrap_or(&[]), cx)?;
        for plan in plans {
            if let Some(cost) = plan.simple_cost {
                // `index.getCost(filter, rootState)`.
                if cost < best_cost {
                    best_cost = cost;
                    best = Some((position, plan));
                }
                continue;
            }
            let cost = advanced_cost(&plan, filter, sort_order, max_entry_count, cx)?;
            #[expect(clippy::float_cmp, reason = "Java's `c == bestCost`")]
            let wins = cost < best_cost
                || (cost == best_cost
                    && match &best {
                        Some((_, best_plan)) if best_plan.simple_cost.is_none() => {
                            wins_tie(&plan, best_plan)?
                        }
                        _ => false,
                    });
            if wins {
                best_cost = cost;
                best = Some((position, plan));
            }
        }
    }
    let mut potentially_slow = best.is_none();
    // Traversal last (QE §5.3): `cost < bestCost || bestCost == +∞`.
    let traversal_cost = TraversingIndex::cost(filter, &cx.root)?;
    if traversal_cost < best_cost || best_cost == f64::INFINITY {
        best_cost = traversal_cost;
        if potentially_slow {
            potentially_slow = TraversingIndex::is_potentially_slow(filter);
        }
        let mut plan = IndexPlan::new("traverse".to_owned(), filter.clone());
        plan.simple_cost = Some(traversal_cost);
        return Ok(Selection {
            plan: SelectorExecutionPlan {
                selector,
                index: ChosenIndex::Traversal,
                plan,
                cost: best_cost,
            },
            potentially_slow,
        });
    }
    let (position, plan) = best.unwrap_or_else(|| unreachable!("a finite cost has an index"));
    Ok(Selection {
        plan: SelectorExecutionPlan {
            selector,
            index: ChosenIndex::Offered(position),
            plan,
            cost: best_cost,
        },
        potentially_slow,
    })
}

/// An advanced plan's cost (QE §5.2): `costPerExecution + entryCount ×
/// costPerEntry`, the entry count scaled by the path's share of the tree
/// and capped by `offset + limit` unless the plan cannot serve the
/// ordering it was asked for.
fn advanced_cost(
    plan: &IndexPlan,
    filter: &Filter,
    sort_order: Option<&[OrderEntry]>,
    max_entry_count: i64,
    cx: &QueryContext<'_>,
) -> Result<f64, QueryError> {
    let mut entry_count = plan.estimated_entry_count;
    if plan.supports_path_restriction {
        entry_count = scale_entry_count(&cx.root, filter, entry_count)?;
    }
    if sort_order.is_none() || plan.sort_order.is_some() {
        entry_count = entry_count.min(max_entry_count);
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "Java widens the `long` to `double` the same way"
    )]
    let entries = entry_count as f64;
    Ok(plan.cost_per_execution + entries * plan.cost_per_entry)
}

/// `String.compareTo`: UTF-16 code unit order.
fn compare_utf16(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// `QueryImpl.scaleEntryCount` (QE §5.2): an `ALL_CHILDREN` filter on a
/// real path scales the count by the path's share of the repository, at
/// most 80 % of the path's node count.
///
/// # Errors
///
/// What Oak's `NodeCounter` throws reading a counter (`getValue(LONG)`),
/// or a counter record that cannot be read.
pub(crate) fn scale_entry_count(
    root: &crate::content::NodeState<'_>,
    filter: &Filter,
    count: i64,
) -> Result<i64, QueryError> {
    if filter.path_restriction != PathRestriction::AllChildren
        || filter.path.lossy().starts_with(SPECIAL_PATH_PREFIX)
    {
        return Ok(count);
    }
    let estimate =
        |path: &str| crate::query::indexes::property::counting::estimated_node_count(root, path);
    // A path holding an unpaired surrogate names no node: `0`.
    let filter_path_count = match filter.path.as_str() {
        Some(path) => estimate(path)?,
        None => 0,
    };
    if filter_path_count < 0 {
        return Ok(count);
    }
    let mut total = estimate("/")?;
    if total <= 0 {
        total = 1;
    }
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        reason = "Java's `(double)` widening and `(long)` narrowing, which saturate as `as` does"
    )]
    let (scaled_down, most_from_subtree) = (
        (count as f64 / total as f64 * filter_path_count as f64) as i64,
        (filter_path_count as f64 * 0.8) as i64,
    );
    Ok(count.min(most_from_subtree).max(scaled_down))
}

/// `DynamicOperandImpl.getFunction(selector)`: the function text an index
/// can be asked about (`@name`, `lower*@name`, `coalesce*@a*@b`, …), or
/// `None` when the operand is not on `selector` or has no such text
/// (`score()`).
///
/// A property name is put in its Oak form (`normalizePropertyName`, QL
/// §10.1) only when the property is on `selector`.
///
/// # Errors
///
/// The `IllegalArgumentException` of a property name that is none.
pub(crate) fn operand_function(
    operand: &DynamicOperand,
    selector: &str,
    names: &dyn OakNames,
) -> Result<Option<JavaText>, QueryError> {
    let on = |name: &str| name == selector;
    let wrap = |inner: &DynamicOperand, function: &str| {
        Ok(operand_function(inner, selector, names)?.map(|f| {
            let mut text = JavaText::from(function);
            text.push('*');
            text.push_text(&f);
            text
        }))
    };
    Ok(match operand {
        DynamicOperand::PropertyValue {
            selector_name,
            property_name,
            ..
        } => {
            if !on(selector_name) {
                return Ok(None);
            }
            let mut text = JavaText::from("@");
            text.push_text(&normalize_property_name(property_name, names)?);
            Some(text)
        }
        DynamicOperand::NodeName(name) => on(name).then(|| "@:name".into()),
        DynamicOperand::NodeLocalName(name) => on(name).then(|| "@:localname".into()),
        DynamicOperand::Path(name) => on(name).then(|| "@:path".into()),
        DynamicOperand::Score(_) => None,
        DynamicOperand::Length(inner) => return wrap(inner, "length"),
        DynamicOperand::LowerCase(inner) => return wrap(inner, "lower"),
        DynamicOperand::UpperCase(inner) => return wrap(inner, "upper"),
        DynamicOperand::First(inner) => return wrap(inner, "first"),
        DynamicOperand::Coalesce(first, second) => {
            let Some(first) = operand_function(first, selector, names)? else {
                return Ok(None);
            };
            let Some(second) = operand_function(second, selector, names)? else {
                return Ok(None);
            };
            let mut text = JavaText::from("coalesce*");
            text.push_text(&first);
            text.push('*');
            text.push_text(&second);
            Some(text)
        }
    })
}

/// `DynamicOperandImpl.getOrderEntry(selector, ordering)` (QE §5.1): a
/// property gives its name with type `UNDEFINED`, a function
/// `function*…` with `LONG` (`LENGTH`) or `STRING`; `score()` and an
/// operand of another selector give none.
///
/// # Errors
///
/// The `IllegalArgumentException` of a property name that is none.
pub(crate) fn order_entry(
    ordering: &Ordering,
    selector: &str,
    names: &dyn OakNames,
) -> Result<Option<OrderEntry>, QueryError> {
    let (property_name, property_type) = match &ordering.operand {
        DynamicOperand::PropertyValue {
            selector_name,
            property_name,
            ..
        } => {
            if selector_name != selector {
                return Ok(None);
            }
            (normalize_property_name(property_name, names)?, None)
        }
        DynamicOperand::Score(_) => return Ok(None),
        operand => {
            let Some(function) = operand_function(operand, selector, names)? else {
                return Ok(None);
            };
            let property_type = if matches!(operand, DynamicOperand::Length(_)) {
                PropertyType::Long
            } else {
                PropertyType::String
            };
            (function_restriction(&function), Some(property_type))
        }
    };
    Ok(Some(OrderEntry {
        property_name,
        property_type,
        descending: ordering.descending,
    }))
}

/// `QueryImpl.getSortOrder(filter)` (QE §5.1): each ordering's
/// [`order_entry`] for the selector, `None` when there is none.
///
/// # Errors
///
/// The `IllegalArgumentException` of a property name that is none.
pub(crate) fn sort_order(
    orderings: &[Ordering],
    selector: &str,
    names: &dyn OakNames,
) -> Result<Option<Vec<OrderEntry>>, QueryError> {
    let mut entries = Vec::new();
    for ordering in orderings {
        entries.extend(order_entry(ordering, selector, names)?);
    }
    Ok((!entries.is_empty()).then_some(entries))
}

/// `DynamicOperandImpl.getOrderEntryPropertyName(selector)` (QE §3.4): a
/// property's name, a function's `function*…`, none for `score()`.
///
/// # Errors
///
/// The `IllegalArgumentException` of a property name that is none.
pub(crate) fn order_entry_property_name(
    operand: &DynamicOperand,
    selector: &str,
    names: &dyn OakNames,
) -> Result<Option<JavaText>, QueryError> {
    Ok(match operand {
        DynamicOperand::PropertyValue {
            selector_name,
            property_name,
            ..
        } => {
            if selector_name != selector {
                return Ok(None);
            }
            Some(normalize_property_name(property_name, names)?)
        }
        DynamicOperand::Score(_) => None,
        operand => operand_function(operand, selector, names)?
            .map(|function| function_restriction(&function)),
    })
}

/// `FUNCTION_RESTRICTION_PREFIX + function`.
pub(crate) fn function_restriction(function: &JavaText) -> JavaText {
    let mut text = JavaText::from(FUNCTION_RESTRICTION_PREFIX);
    text.push_text(function);
    text
}

/// `QueryImpl.canSortByIndex()` (QE §3.4): orderings, exactly one
/// selector, an advanced plan whose sort order has as many entries as
/// there are orderings, each the ordering's property and direction.
///
/// # Errors
///
/// The `IllegalArgumentException` of a property name that is none.
pub(crate) fn can_sort_by_index(
    orderings: &[Ordering],
    selectors: &[String],
    plan: &SelectorExecutionPlan,
    names: &dyn OakNames,
) -> Result<bool, QueryError> {
    // `orderings != null`: the parser leaves them null without ORDER BY.
    if orderings.is_empty() || selectors.len() != 1 || !plan.is_advanced() {
        return Ok(false);
    }
    let Some(entries) = &plan.plan.sort_order else {
        return Ok(false);
    };
    if entries.len() != orderings.len() {
        return Ok(false);
    }
    for (entry, ordering) in entries.iter().zip(orderings) {
        let name = order_entry_property_name(&ordering.operand, &selectors[0], names)?;
        if name.as_ref() != Some(&entry.property_name)
            || ordering.descending != entry.descending
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// `QueryImpl.verifyNotPotentiallySlow()` (QE §5.5, QL §13.2): a
/// potentially slow traversal fails under `OPTION(TRAVERSAL FAIL)` (or
/// `DEFAULT` with `failTraversal`) and is otherwise allowed — Oak only
/// logs the warning.
///
/// # Errors
///
/// `IllegalArgumentException("Traversal query (query without index): …")`
/// with the caller [`CALLER`].
pub(crate) fn verify_not_potentially_slow(
    potentially_slow: bool,
    traversal: Traversal,
    settings: &Settings,
    statement: &JavaText,
) -> Result<(), QueryError> {
    if !potentially_slow {
        return Ok(());
    }
    let traversal = match traversal {
        Traversal::Default if settings.fail_traversal => Traversal::Fail,
        Traversal::Default => Traversal::Warn,
        explicit => explicit,
    };
    if traversal == Traversal::Fail {
        let mut message = JavaText::from("Traversal query (query without index): ");
        message.push_text(statement);
        message.push_str(&format!(
            "; called by {CALLER}; consider creating an index"
        ));
        return Err(QueryError::new(ILLEGAL_ARGUMENT, message));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
