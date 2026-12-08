//! Surgical content edits: the operations a batch carries, the JSON-lines
//! format they arrive in, and — as plan 0011's later tasks land — the
//! rewrite that applies them to a stopped store in one head move.
//!
//! A batch is an ordered list of [`Operation`]s. Each operation reads the
//! effect of the ones before it, exactly as successive JCR `Session` calls
//! before one `save()` do, and the batch commits all or nothing.
//!
//! The format is the public contract (`docs/content-edits.md`): one JSON
//! object per line, every property value carrying its JCR type, and the
//! printing of a node or property the exact inverse of parsing, so what
//! `froe get` prints can be edited and fed back to `froe apply`.
//!
//! Parsing validates everything that can be judged without the store —
//! path and name syntax, the value grammar of each type, the shape of each
//! operation — and refuses the first violation with the line and the field
//! named. What needs the store (node types, existence, references, index
//! constraints) is judged when the batch is planned against it.

mod format;
mod model;
mod snapshot;
mod tree;

pub use format::{
    EditFormatError, FormatProblem, MAXIMUM_LINE_BYTES, MAXIMUM_NESTING_DEPTH, parse_batch,
    parse_node_spec, parse_operation, parse_property, print_node_spec, print_operation,
    print_property,
};
pub use model::{
    BinarySource, Condition, ContentPath, NodeSpec, Operation, PathProblem, TypedProperty,
    TypedValue, ValueProblem, canonical_decimal, validate_item_name,
};
pub use snapshot::{node_at, node_spec, typed_property};
pub use tree::{ContentChange, EditError, EditProblem, EditTree, WrittenContent};
