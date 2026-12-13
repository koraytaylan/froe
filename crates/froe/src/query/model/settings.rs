//! The query settings of the pinned Sling image: every `QueryEngineSettings`
//! field at its JVM default, the five feature toggles registered and off,
//! and the static switches of the parsers and AST (QL §2.2, QE §1.2–§1.3).
//!
//! Oak reads them from system properties and `OSGi` configuration the image
//! does not set (QL §2.1); froe assumes the defaults and cannot observe a
//! runtime change through JMX or the `FeatureToggle` service (QL §16).
//! Nothing here is read from the store: the query validator's patterns
//! come from `/oak:index/queryValidator` (QL §13.3) and the automatic
//! query options are an empty mapping (QL §4.10).

/// `StrictPathRestriction`: whether a plan whose index does not cover the
/// filter's path is warned about or refused (planning half; QL §2.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StrictPathRestriction {
    /// `StrictPathRestriction.DISABLE`, the field default (QL §2.2).
    Disable,
    /// `StrictPathRestriction.WARN`.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "matched in production, tested in planner")
    )]
    Warn,
    /// `StrictPathRestriction.ENABLE`.
    Enable,
}

/// The settings the engine, the parsers and the indexes consult.
///
/// [`Settings::IMAGE`] is the only value froe uses; the fields exist so
/// that each consumer names the setting it reads, with its Oak source.
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors the image's boolean settings and toggles one to one"
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Settings {
    /// `limitReads`: nodes read before the query fails (QL §13.1);
    /// `oak.queryLimitReads`, default 100 000.
    pub(crate) limit_reads: u64,
    /// `limitInMemory`: rows held for sorting or distinct before the query
    /// fails (QL §13.1); `oak.queryLimitInMemory`, default 500 000.
    pub(crate) limit_in_memory: u64,
    /// `failTraversal`: whether `OPTION(TRAVERSAL DEFAULT)` fails a
    /// potentially slow traversal (QE §5.5); `oak.queryFailTraversal`.
    pub(crate) fail_traversal: bool,
    /// `fullTextComparisonWithoutIndex`: whether `CONTAINS` is evaluated on
    /// rows not from a full-text index (QL §8.6).
    pub(crate) full_text_comparison_without_index: bool,
    /// `sql2Optimisation`: whether the OR → UNION alternative is built
    /// (QL §10.4, QE §2.1 step 5); `oak.query.sql2optimisation`.
    pub(crate) sql2_optimisation: bool,
    /// `QueryEngineSettings.SQL2_OPTIMIZATION_2`: `AndImpl.convertToUnion`
    /// distributes over several OR children (QE §2.2);
    /// `oak.query.sql2optimisation2`.
    pub(crate) sql2_optimisation_2: bool,
    /// `Statement.MAX_UNION` / `QueryImpl.MAX_UNION`: the most union members
    /// a conversion builds (QL §7.8.3, §10.4); `oak.xpathMaxUnion`,
    /// `oak.sql2MaxUnion`.
    pub(crate) max_union: usize,
    /// `BooleanQuery.maxClauseCount` as `LuceneIndexProviderService` sets it
    /// (`booleanClauseLimit`, default `PROP_BOOLEAN_CLAUSE_LIMIT_DEFAULT`):
    /// past it a Lucene query fails with `TooManyClauses` (QI §5.6.1).
    pub(crate) boolean_clause_limit: usize,
    /// `oak.query.length.warn.limit`: a statement longer than this many
    /// UTF-16 units is logged, not refused (QL §1.2).
    pub(crate) query_length_warn_limit: usize,
    /// `oak.query.length.error.limit`: a statement longer than this many
    /// UTF-16 units fails with a `ParseException` (QL §1.2, QE §2.1 step 1).
    pub(crate) query_length_error_limit: usize,
    /// The deepest the Lucene standard query parser nests parentheses
    /// in a full-text expression (`CONTAINS`, `jcr:contains`) before froe
    /// refuses with `R-query-stack-depth` (ARCHITECTURE invariant 5):
    /// [`FULLTEXT_NESTING_LIMIT`].
    pub(crate) fulltext_nesting_limit: usize,
    /// The deepest the Lucene classic query parser nests parentheses in
    /// a native query (`NATIVE(s, 'lucene', …)`, `rep:native`) before froe
    /// refuses with `R-query-stack-depth`: [`NATIVE_NESTING_LIMIT`].
    pub(crate) native_nesting_limit: usize,
    /// `getPrefetchCount()`: `oak.prefetchCount` is `-1`, which
    /// `FT_OAK-10490` (off) maps to 0 — no prefetch cursor (QE §1.3).
    pub(crate) prefetch_count: usize,
    /// `strictPathRestriction`, the field default (QL §2.2).
    pub(crate) strict_path_restriction: StrictPathRestriction,
    /// `fastQuerySize`, set by `Jcr.withFastQueryResultSize(true)`; it
    /// affects `getSize()` only (QL §2.2).
    pub(crate) fast_query_size: bool,
    /// `QueryEngineImpl.traversalEnabled` (QE §1.2, §5.3).
    pub(crate) traversal_enabled: bool,
    /// `isInferenceEnabled`: `oak.query.InferenceEnabled` (QL §2.2).
    pub(crate) inference_enabled: bool,
    /// `FT_OAK-10532`, `getImprovedIsNullCost()`: registered and off, so
    /// false (QE §1.3, §6.5.3).
    pub(crate) improved_is_null_cost: bool,
    /// `FT_OAK-11214`, `getOptimizeInRestrictionsForFunctions()`: false, so
    /// `lower()`, `upper()`, `name()`, `localname()` and `path()` add no
    /// `IN` restriction to the filter (QE §1.3, QL §10.5).
    pub(crate) optimize_in_restrictions_for_functions: bool,
    /// `FT_OAK-11949`, `isSortUnionQueryByScoreEnabled()`: false, so unions
    /// concatenate (QE §1.3, §7.6; QL §12.4).
    pub(crate) sort_union_query_by_score: bool,
    /// `FT_OAK-12007`, `isOptimizeXPathUnionEnabled()`: false, so `XPath`
    /// ORs are split into unions (QE §1.3, QL §7.8).
    pub(crate) optimize_xpath_union: bool,
    /// `XPathToSQL2Converter.NODETYPE_OPTIMIZATION`:
    /// `oak.xpathNodeTypeOptimization` (QL §7.8.1).
    pub(crate) xpath_node_type_optimization: bool,
    /// `XPathToSQL2Converter.NODETYPE_UNION`: `oak.xpathNodeTypeUnion`
    /// (QL §7.8.2).
    pub(crate) xpath_node_type_union: bool,
    /// `Statement.KEEP_UNION_ORDER`: `oak.xpath.keepUnionOrder` (QL §7.8.4).
    pub(crate) xpath_keep_union_order: bool,
    /// `PropertyInexistenceImpl.USE_OLD_INEXISTENCE_CHECK`:
    /// `oak.useOldInexistenceCheck` (QL §11.4).
    pub(crate) use_old_inexistence_check: bool,
    /// `SimpleExcerptProvider.CASE_SENSITIVE_HIGHLIGHT`:
    /// `oak.query.caseSensitiveHighlight` (QL §12.8).
    pub(crate) case_sensitive_highlight: bool,
    /// `VectorQuery.INFERENCE_QUERY_CONFIG_PREFIX`:
    /// `org.apache.jackrabbit.oak.search.inference.query.prefix` (QL §8.5).
    pub(crate) inference_query_prefix: &'static str,
    /// `VectorQuery`'s compatibility mode:
    /// `oak.inference.experimental.compatibility` (QL §8.5).
    pub(crate) inference_compatibility: bool,
}

impl Settings {
    /// The settings of the pinned image (QL §2.2, QE §1.2–§1.3).
    pub(crate) const IMAGE: Self = Self {
        limit_reads: 100_000,
        limit_in_memory: 500_000,
        fail_traversal: false,
        full_text_comparison_without_index: false,
        sql2_optimisation: true,
        sql2_optimisation_2: true,
        max_union: 1000,
        boolean_clause_limit: 1024,
        query_length_warn_limit: 1024 * 1024,
        query_length_error_limit: 100 * 1024 * 1024,
        fulltext_nesting_limit: FULLTEXT_NESTING_LIMIT,
        native_nesting_limit: NATIVE_NESTING_LIMIT,
        prefetch_count: 0,
        strict_path_restriction: StrictPathRestriction::Disable,
        fast_query_size: true,
        traversal_enabled: true,
        inference_enabled: false,
        improved_is_null_cost: false,
        optimize_in_restrictions_for_functions: false,
        sort_union_query_by_score: false,
        optimize_xpath_union: false,
        xpath_node_type_optimization: true,
        xpath_node_type_union: true,
        xpath_keep_union_order: false,
        use_old_inexistence_check: false,
        case_sensitive_highlight: false,
        inference_query_prefix: "?",
        inference_compatibility: false,
    };
}

impl Default for Settings {
    fn default() -> Self {
        Self::IMAGE
    }
}

/// [`Settings::fulltext_nesting_limit`]: the deepest full-text
/// parentheses (`CONTAINS(s.*, '((…alpha…))')`) the image answers, as a
/// cold JVM's first query on a request thread of the JVM's default 1 MiB
/// stack (QL §13.5, `crates/froe/tests/fixtures/query-review-1375/depth/`).
/// Oak has no limit of its own: past the stack it throws
/// `StackOverflowError`.
pub(crate) const FULLTEXT_NESTING_LIMIT: usize = 4000;

/// [`Settings::native_nesting_limit`]: the deepest native Lucene
/// parentheses (`NATIVE(s, 'lucene', '((…alpha…))')`) the image answers,
/// measured as [`FULLTEXT_NESTING_LIMIT`] is.
pub(crate) const NATIVE_NESTING_LIMIT: usize = 2000;

#[cfg(test)]
mod tests {
    use super::*;

    // The image's values, as QL §2.2 and QE §1.2–§1.3 tabulate them.
    #[test]
    fn image_settings_are_the_tabulated_defaults() {
        let settings = Settings::default();
        assert_eq!(settings, Settings::IMAGE);
        assert_eq!(settings.limit_reads, 100_000);
        assert_eq!(settings.limit_in_memory, 500_000);
        assert!(!settings.fail_traversal);
        assert!(settings.sql2_optimisation && settings.sql2_optimisation_2);
        assert_eq!(settings.max_union, 1000);
        assert_eq!(settings.query_length_error_limit, 104_857_600);
        assert_eq!(settings.prefetch_count, 0);
        assert!(
            !(settings.improved_is_null_cost
                || settings.optimize_in_restrictions_for_functions
                || settings.sort_union_query_by_score
                || settings.optimize_xpath_union)
        );
    }
}
