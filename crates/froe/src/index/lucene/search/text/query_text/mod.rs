//! Lucene 4.7.2 `Query.toString(field)` for every query class Oak builds,
//! with Java `Float.toString` boosts, and the rewrites that change a query's
//! form before it is weighted.
//!
//! QI §4.7 and §5.3.1 specify it:
//!
//! * `to_string` — `Query.toString(field)` per class, `ToStringUtils.boost`
//!   and `Term.text()` (QI §4.7);
//! * `rewrite` — one `Query.rewrite(reader)` step per class and
//!   `IndexSearcher.rewrite`'s loop to a fixpoint (QI §5.3.1). The
//!   reader-dependent multi-term rewrites (QI §5.6) are a hook the scoring
//!   side supplies.
//!
//! Oak's EXPLAIN line is `luceneQuery: ` + [`query_to_string`] of the final
//! query (QI §4.7).

#[allow(
    dead_code,
    reason = "the IndexSearcher, the parsers, the query builders and EXPLAIN of plan 0013 are its callers"
)]
mod rewrite;
#[allow(
    dead_code,
    reason = "the IndexSearcher, the parsers, the query builders and EXPLAIN of plan 0013 are its callers"
)]
mod to_string;

#[allow(
    unused_imports,
    reason = "the IndexSearcher, the parsers, the query builders and EXPLAIN of plan 0013 are its callers"
)]
pub(crate) use rewrite::{MultiTermRewrite, keep_multi_term, rewrite, rewrite_once};
#[allow(
    unused_imports,
    reason = "the IndexSearcher, the parsers, the query builders and EXPLAIN of plan 0013 are its callers"
)]
pub(crate) use to_string::{boost_suffix, query_to_string, query_to_text, term_text, to_string};
