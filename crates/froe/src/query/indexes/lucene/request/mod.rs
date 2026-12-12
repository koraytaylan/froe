//! The Lucene request of a plan (`getLuceneRequest`): the queries of the
//! property restrictions, the path and node-type clauses, the sort, and
//! the native queries reached through `LuceneFeature::query`.
//!
//! QI §3.5–§3.5.4, §3.6.1 and §6.7 specify it, ported from Oak 1.90.0's
//! `oak-lucene` `LucenePropertyIndex` (`getLuceneRequest`,
//! `performAdditionalWraps`, `unwrapMustNot`, `addNonFullTextConstraints`,
//! `createQuery`, `createLikeQuery`, `createNodeNameQuery`,
//! `addReferenceConstraint`, `addNodeTypeConstraints`, `getSort`) and
//! `oak-search` `FulltextIndex` (`determinePropertyType`,
//! `getPropertyType`, `getPathRestriction`), Apache-2.0, read at the
//! `jackrabbit-oak-1.90.0` tag. Task 1355 `build-lucene-property-queries`
//! of plan 0013 fills it:
//!
//! * here — [`lucene_request`], the list `qs` and its wrap
//!   ([`perform_additional_wraps`]);
//! * [`clauses`] — the node-type, path and property-restriction clauses of
//!   `addNonFullTextConstraints` and `createQuery`;
//! * [`sort`] — `getSort`;
//! * [`native`] — `native('lucene', …)`, filled by task 1364
//!   `answer-native-queries`.
//!
//! **What the builder reads of the plan.** Oak reads the planner's
//! `PlanResult` (`FulltextIndexPlanner`); froe's planner (task 1354) is
//! written beside this task, so the builder states what it reads as the
//! [`RequestPlan`] trait, which the planner's result implements.
//!
//! **Strings.** Oak's values and paths are Java strings, and a term's
//! bytes are `UnicodeUtil.UTF16toUTF8` of them, which writes U+FFFD for a
//! lone surrogate. The builder works on a restriction's exact UTF-16 units
//! (`PropertyRestriction::value_units`, task 1321) and encodes them only
//! when it makes a term, so a lone surrogate reaches the term as Lucene
//! writes it.

#![allow(
    dead_code,
    reason = "the full-text builder (1356), the cursor (1357) and native queries (1364) call it"
)]

pub(crate) mod clauses;
pub(crate) mod native;
pub(crate) mod sort;

use crate::index::lucene::search::api::{LeafReaderView, Occur, Query};
use crate::index::lucene::search::reader::view::IndexReaderView;
use crate::query::QueryError;
use crate::query::indexes::lucene::LuceneFeature;
use crate::query::model::index_api::{IndexPlan, QueryContext};
use crate::query::model::values::PropertyType;
use crate::query::model::values::conversion::{BinaryContent, ILLEGAL_STATE};

/// What `getLuceneRequest` knows of one `PropertyDefinition` of the
/// indexing rule: the definition `PlanResult.getPropDefn` and
/// `getOrderedProperty` hand it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RequestProperty {
    /// `name`: the definition's property name, the text of the
    /// `:nullProps`/`:notNullProps` terms.
    pub(crate) name: String,
    /// `getType()` when `isTypeDefined()` (a `type` other than
    /// `undefined`); `None` otherwise.
    pub(crate) property_type: Option<PropertyType>,
    /// `notNullCheckEnabled`.
    pub(crate) not_null_check_enabled: bool,
}

/// What `getLuceneRequest` reads of the plan's `PlanResult` and its
/// `IndexDefinition`/`IndexingRule` (QI §3.3, §3.5). The planner's result
/// implements it (task 1354; wired by task 1357).
pub(crate) trait RequestPlan {
    /// `evaluateNonFullTextConstraints()`.
    fn evaluate_non_full_text_constraints(&self) -> bool;
    /// `evaluateNodeTypeRestriction()`.
    fn evaluate_node_type_restriction(&self) -> bool;
    /// `evaluateNodeNameRestriction()`.
    fn evaluate_node_name_restriction(&self) -> bool;
    /// The definition's `evaluatePathRestrictions()`.
    fn evaluate_path_restrictions(&self) -> bool;
    /// The rule's `getConfig(jcr:primaryType)` exists with `propertyIndex`.
    fn primary_type_indexed(&self) -> bool;
    /// The rule's `getConfig(jcr:mixinTypes)` exists with `propertyIndex`.
    fn mixin_types_indexed(&self) -> bool;
    /// `isPathTransformed()`: a relative-property plan (QI §3.6.2).
    fn is_path_transformed(&self) -> bool;
    /// `getParentPathSegment()`; read only when the path is transformed.
    fn parent_path_segment(&self) -> &str;
    /// `getParentDepth()`: 0 unless the path is transformed.
    fn parent_depth(&self) -> i32;
    /// `getPropDefn(pr)`: the definition of the restriction named
    /// `restriction_name`, `None` for Java's `null`.
    fn property_definition(&self, restriction_name: &str) -> Option<&RequestProperty>;
    /// `getPropertyName(pr)`: the field of the restriction named
    /// `restriction_name` — the relative name's mapping, else the name.
    fn property_name<'name>(&'name self, restriction_name: &'name str) -> &'name str;
    /// `sortedProperties`, which `getOrderedProperty(i)` indexes.
    fn ordered_properties(&self) -> &[RequestProperty];
    /// `getFunctionName()` when the definition `hasFunctionDefined()`:
    /// `native*` and the function name.
    fn function_name(&self) -> Option<&str>;
}

/// The reader `getLuceneRequest` is given while executing: Oak's
/// `searcher.getIndexReader()`, as the reference constraint reads it
/// (`indexed_fields`) and as the features take it (`leaves`).
#[derive(Clone, Copy)]
pub(crate) struct RequestReader<'reader, 'directory> {
    /// The composite reader.
    pub(crate) view: &'reader IndexReaderView<'directory>,
    /// Its leaves in `segments_N` order, as [`LuceneFeature::query`]
    /// takes them.
    pub(crate) leaves: &'reader [&'reader dyn LeafReaderView],
}

/// The query a native function's restriction contributes (step 2 of
/// QI §3.5): `mlt?` (similar, QI §6.6) and a native query (QI §6.7).
pub(crate) trait FunctionQuery {
    /// The query for `plan`, `None` when the function adds none; `leaves`
    /// is `None` when Oak's reader is `null` (EXPLAIN).
    ///
    /// # Errors
    ///
    /// What the feature throws, as Oak's `getLuceneRequest` propagates it.
    fn function_query(
        &self,
        plan: &IndexPlan,
        leaves: Option<&[&dyn LeafReaderView]>,
    ) -> Result<Option<Query>, QueryError>;
}

/// The plan's [`LuceneFeature`]s as the [`FunctionQuery`]: each feature
/// that [`wants`](LuceneFeature::wants) the filter is asked in turn, and
/// every query one returns is added (only the feature serving the
/// function's prefix returns one, as only one branch of Oak's runs).
pub(crate) struct Features<'features, 'context> {
    /// The features, in the cursor's order.
    pub(crate) features: &'features [&'features dyn LuceneFeature],
    /// The query's context.
    pub(crate) cx: &'features QueryContext<'context>,
}

impl FunctionQuery for Features<'_, '_> {
    fn function_query(
        &self,
        plan: &IndexPlan,
        leaves: Option<&[&dyn LeafReaderView]>,
    ) -> Result<Option<Query>, QueryError> {
        for feature in self.features {
            if feature.wants(&plan.filter)
                && let Some(query) = feature.query(plan, leaves, self.cx)?
            {
                return Ok(Some(query));
            }
        }
        Ok(None)
    }
}

/// What [`lucene_request`] builds from.
pub(crate) struct RequestInput<'input, 'reader, 'directory> {
    /// The plan; its filter is the one the request reads.
    pub(crate) plan: &'input IndexPlan,
    /// The planner's result for the plan.
    pub(crate) plan_result: &'input dyn RequestPlan,
    /// `getFullTextQuery(plan, ft, …)` when the filter has a full-text
    /// constraint (task 1356, QI §4.3), built before this is called, as
    /// Oak builds it first.
    pub(crate) full_text: Option<Query>,
    /// The native function's query.
    pub(crate) function: &'input dyn FunctionQuery,
    /// The reader while executing; `None` while planning (EXPLAIN).
    pub(crate) reader: Option<RequestReader<'reader, 'directory>>,
    /// The content of stored binaries a restriction value may hold.
    pub(crate) binaries: &'input dyn BinaryContent,
    /// `BooleanQuery.getMaxClauseCount()`, which every `BooleanQuery.add`
    /// of the builders checks ([`add_clause`]).
    pub(crate) clause_limit: usize,
}

/// `getLuceneRequest(plan, augmentorFactory, reader)` for every plan whose
/// request is a `Query` (QI §3.5): the list `qs` — the full-text query,
/// then the native function's query or the non-full-text constraints,
/// then the sort entries' existence queries if it is still empty — and
/// its wrap.
///
/// A `spellcheck?` or `suggest?` function with a reader returns Oak's
/// non-`Query` request before any of this; the cursor answers those
/// through [`LuceneFeature::virtual_rows`] and does not call this (task
/// 1357). With no reader a `mlt?` function adds nothing (task 1363's
/// feature answers `None`); a `MoreLikeThis` placeholder that reaches the
/// list while planning is dropped all the same, so none is left in an
/// EXPLAIN tree (task 1343's note).
///
/// # Errors
///
/// What Oak throws, which `loadDocs` turns into no rows and EXPLAIN
/// propagates: a value that does not convert to the property's type, the
/// `IllegalStateException` of a filter no query is created for, and the
/// feature's errors.
pub(crate) fn lucene_request(input: RequestInput<'_, '_, '_>) -> Result<Query, QueryError> {
    let RequestInput {
        plan,
        plan_result,
        full_text,
        function,
        reader,
        binaries,
        clause_limit,
    } = input;
    let filter = &plan.filter;
    let mut qs: Vec<Query> = Vec::new();
    qs.extend(full_text);

    // `if (defn.hasFunctionDefined()) pr = filter.getPropertyRestriction(…)`.
    let function_restricted = plan_result
        .function_name()
        .is_some_and(|name| filter.property_restriction(name).is_some());
    if function_restricted {
        let leaves = reader.map(|reader| reader.leaves);
        if let Some(query) = function.function_query(plan, leaves)?
            && !(reader.is_none() && matches!(query, Query::MoreLikeThis { .. }))
        {
            qs.push(query);
        }
    } else if plan_result.evaluate_non_full_text_constraints() {
        clauses::add_non_full_text_constraints(
            &mut qs,
            plan,
            plan_result,
            reader,
            binaries,
            clause_limit,
        )?;
    }

    if qs.is_empty()
        && let Some(sort_order) = &plan.sort_order
    {
        // An ORDER BY with no restriction: an existence query per entry.
        let orders = sort::remove_native_sort(sort_order);
        for (index, entry) in orders.iter().enumerate() {
            let definition = sort::ordered_property(plan_result, index)?;
            let restriction =
                crate::query::model::filter::PropertyRestriction::new(entry.property_name.clone());
            qs.push(clauses::create_query(
                // An ordered definition's name: no unpaired surrogate.
                entry.property_name.lossy(),
                &restriction,
                definition,
                binaries,
                clause_limit,
            )?);
        }
    }

    if qs.is_empty() {
        if reader.is_none() || plan_result.evaluate_node_type_restriction() {
            return Ok(Query::MatchAll { boost: 1.0 });
        }
        let mut message =
            crate::query::model::values::JavaText::from("No query created for filter ");
        message.push_text(&crate::query::model::values::JavaText::from_units(
            &filter.java_text(binaries)?,
        ));
        return Err(QueryError::new(ILLEGAL_STATE, message));
    }
    perform_additional_wraps(qs, clause_limit)
}

/// `BooleanQuery.TooManyClauses`.
pub(crate) const TOO_MANY_CLAUSES: &str = "org.apache.lucene.search.BooleanQuery$TooManyClauses";

/// `BooleanQuery.add(query, occur)` on `clauses`: `TooManyClauses`
/// (`maxClauseCount is set to <limit>`) when it already holds `limit`
/// clauses, as Lucene 4.7.2 checks before adding.
///
/// # Errors
///
/// `TooManyClauses`.
pub(crate) fn add_clause(
    clauses: &mut Vec<(Query, Occur)>,
    query: Query,
    occur: Occur,
    limit: usize,
) -> Result<(), QueryError> {
    if clauses.len() >= limit {
        return Err(QueryError::new(
            TOO_MANY_CLAUSES,
            format!("maxClauseCount is set to {limit}"),
        ));
    }
    clauses.push((query, occur));
    Ok(())
}

/// `new BooleanQuery()` with `clauses`: coordination on, no minimum, boost
/// 1.
pub(crate) fn boolean(clauses: Vec<(Query, Occur)>) -> Query {
    Query::Boolean {
        clauses,
        disable_coord: false,
        minimum_should_match: 0,
        boost: 1.0,
    }
}

/// `performAdditionalWraps(qs)` (QI §3.5): one query is returned as it is,
/// except that a `BooleanQuery` whose clauses are all `MUST_NOT` (or which
/// has none) gains a `SHOULD` `MatchAllDocsQuery`; several are the `MUST`
/// clauses of a new `BooleanQuery`, where a `BooleanQuery` with a
/// `MUST_NOT` clause is unwrapped into its `MUST_NOT` clauses and then its
/// `MUST` clauses, its `SHOULD` clauses dropped.
///
/// `qs` must not be empty.
///
/// # Errors
///
/// `TooManyClauses` from one of the `BooleanQuery.add` calls.
pub(crate) fn perform_additional_wraps(
    mut qs: Vec<Query>,
    limit: usize,
) -> Result<Query, QueryError> {
    if qs.len() == 1 {
        let mut query = qs.remove(0);
        if let Query::Boolean { clauses, .. } = &mut query
            && clauses.iter().all(|(_, occur)| *occur == Occur::MustNot)
        {
            add_clause(
                clauses,
                Query::MatchAll { boost: 1.0 },
                Occur::Should,
                limit,
            )?;
        }
        return Ok(query);
    }
    let mut output = Vec::new();
    for query in qs {
        match query {
            Query::Boolean { clauses, .. }
                if clauses.iter().any(|(_, occur)| *occur == Occur::MustNot) =>
            {
                // `unwrapMustNot`: the `MUST_NOT` clauses, then the `MUST`.
                let (must_not, rest): (Vec<_>, Vec<_>) = clauses
                    .into_iter()
                    .partition(|(_, occur)| *occur == Occur::MustNot);
                for (clause, occur) in must_not
                    .into_iter()
                    .chain(rest.into_iter().filter(|(_, occur)| *occur == Occur::Must))
                {
                    add_clause(&mut output, clause, occur, limit)?;
                }
            }
            other => add_clause(&mut output, other, Occur::Must, limit)?,
        }
    }
    Ok(boolean(output))
}

#[cfg(test)]
mod tests;
