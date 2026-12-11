//! The query indexes Oak offers a filter, in its provider order: the
//! node-type registry the selectors read, traversal, the property family
//! (property, unique, node type, reference) and Lucene
//! (`docs/analysis/query-indexes.md`, QI; QE §1.1).
//!
//! Each child is filled by the task of plan 0013 its module comment
//! names:
//!
//! * `type_registry` — the node-type sets a selector's filter carries and
//!   the `NodeTypeInfo` view of the registry (QE §4.1, QI §2.5, QL §4.3);
//! * `traversal` — `TraversingIndex`: its cost and the tree walk
//!   (QE §6.1, QE §5.6, QL §13.2);
//! * `property` — `PropertyIndex` and its mirror and unique strategies:
//!   plans, counting and entry walks (QI §2.2–§2.4, QE §6.2);
//! * `node_type` — `NodeTypeIndex` and `ReferenceIndex`
//!   (QI §2.5–§2.6, QE §6.3–§6.4);
//! * `lucene` — `LucenePropertyIndex` and compatVersion 1: planning, the
//!   Lucene request, full-text queries, the cursor and the auxiliary
//!   features (QI §3, §4, §6; QE §6.5–§6.6).

pub(crate) mod lucene;
pub(crate) mod node_type;
pub(crate) mod property;
pub(crate) mod traversal;
pub(crate) mod type_registry;
