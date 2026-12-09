//! The JCR session layer's value rules (`write-session-semantics.md`):
//! which definition an item matches and whether it is protected (§2.1,
//! §10), the conversion a required type imposes (§10.1), the value
//! constraints `TypeEditor` evaluates (§9), and the values the session
//! generates itself (§1).
//!
//! These are rules over the node-type registry and values alone; the
//! operations that apply them to the overlay live in the edit tree.

pub(crate) mod constraints;
pub(crate) mod conversion;
pub(crate) mod definitions;
pub(crate) mod values;
