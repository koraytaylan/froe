//! The query model every track compiles against: the pinned image's
//! settings, property values, the statement's abstract syntax tree, the
//! selector filter and the engine–index contract
//! (`docs/plans/0013-oak-exact-query/ARCHITECTURE.md` § Interfaces).
//!
//! `define-the-query-model` (task 1306 of plan 0013) froze these types.
//! They are data: behaviour is added, in `impl` blocks and child modules,
//! by the tasks that own the files afterwards —
//!
//! * `values` — conversions, comparison, `BigDecimal` and `JavaHashed` for
//!   [`values::PropertyValue`] (`convert-and-compare-values`, 1319);
//! * `ast` — every node's text and `JavaHashed` for constraints and
//!   operands (`render-the-ast-text`, 1320);
//! * `filter` — `FilterImpl`'s restrictions and string forms
//!   (`build-selector-filters`, 1321);
//! * `settings` and `index_api` — constants and the engine–index traits,
//!   implemented by the engine and index tasks.
//!
//! **Identity-hash ties** (plan 0013 STATUS, the thread-race policy applied
//! to identity hashes): Oak keeps some of these types in Java `HashSet`s
//! whose classes are not `Comparable` (constraints and static operands,
//! QL §10.2, §10.4, QE §2.2). When nine or more keys share a slot of a
//! table of 64 or more slots and some share a `hashCode`, Oak's tree slot
//! orders them by JVM identity hash, which differs from run to run, so any
//! relative order is a real Oak outcome. froe produces its one fixed order
//! (`java_hash`'s) and does not refuse; each type Oak hashes says so at its
//! definition.

#[allow(
    dead_code,
    reason = "the frozen query model; the language, engine and index tasks of plan 0013 are its callers"
)]
pub(crate) mod ast;
#[allow(
    dead_code,
    reason = "the frozen query model; the language, engine and index tasks of plan 0013 are its callers"
)]
pub(crate) mod filter;
#[allow(
    dead_code,
    reason = "the frozen query model; the language, engine and index tasks of plan 0013 are its callers"
)]
pub(crate) mod index_api;
#[allow(
    dead_code,
    reason = "the frozen query model; the language, engine and index tasks of plan 0013 are its callers"
)]
pub(crate) mod settings;
pub mod values;
