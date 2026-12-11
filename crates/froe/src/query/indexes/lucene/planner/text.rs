//! The head of a Lucene plan's `EXPLAIN` text (QI §3.8, QE §6.5.7):
//! `FulltextIndex.getPlanDescription` up to its `luceneQuery:` line.
//!
//! ```text
//! lucene:<last element of the definition path>
//!     indexDefinition: <definition path>
//!     estimatedEntries: <plan.getEstimatedEntryCount()>
//! ```
//!
//! Each line ends with `\n`. `getType()` is `lucene`; the name is
//! `PathUtils.getName(planResult.indexPath)`; the estimate is the plan's own
//! `long`, before the engine scales or caps it. The cursor (task 1357)
//! appends the `luceneQuery:` line and the ones after it.

use crate::query::model::index_api::IndexPlan;

use super::PlanResult;

/// `getType()` of `LucenePropertyIndex`.
const TYPE_LUCENE: &str = "lucene";

/// The plan text's first three lines for `plan`, whose plan result is
/// `result`.
pub(crate) fn description_head(plan: &IndexPlan, result: &PlanResult) -> String {
    let path = result.index_path.as_str();
    let name = path.rsplit('/').next().unwrap_or(path);
    format!(
        "{TYPE_LUCENE}:{name}\n    indexDefinition: {path}\n    estimatedEntries: {}\n",
        plan.estimated_entry_count
    )
}
