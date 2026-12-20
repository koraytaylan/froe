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

mod access_control;
mod changes;
#[cfg(test)]
pub(crate) mod fixture;
mod format;
#[cfg(test)]
mod generated_replay_tests;
mod hooks;
/// `UUIDUtils.isValidUUID`, which the query's `ValueFactory` checks a
/// reference with.
pub(crate) use hooks::is_valid_uuid;
pub(crate) mod index_maintenance;
mod index_selection;
mod model;
mod node_types;
mod operation;
pub use operation::review::{
    EditReview, OrderChange, PropertyEdit, PropertySummary, ReviewOptions,
};
#[cfg(test)]
pub(crate) mod operation_tests;
mod pipeline;
mod problem;
mod session;
#[cfg(test)]
mod session_tests;
mod snapshot;
mod system;
/// The session's `getOakPath`, which the query's NAME conversions map
/// through.
pub(crate) use system::{SessionNamespaces, SessionPath};
mod tree;
pub(crate) use tree::{
    DataStore, ExternalBlobProblem, ExternalSource, VerifiedRecord, external_content,
    external_source, track_blob_identifiers, uses_external_blob_store,
};
mod users;
mod version;

pub use access_control::permission_store::{PermissionChange, PermissionChangeKind};
pub use format::{
    EditFormatError, FormatProblem, MAXIMUM_LINE_BYTES, MAXIMUM_NESTING_DEPTH, parse_batch,
    parse_generated, parse_node_spec, parse_operation, parse_property, print_node_spec,
    print_operation, print_property,
};
pub use index_maintenance::{DefinitionDelta, IndexEntry, IndexReport};
pub use model::{
    ALL_QUERY_OPERATORS, AccessControlEntry, BinarySource, ChildDefinitionTemplate, Condition,
    ContentPath, CreationPins, NodeSpec, NodeTypeSource, NodeTypeTemplate, OnParentVersion,
    Operation, Password, PathProblem, PolicyAction, PrincipalEntry, PrincipalPolicyAction,
    PropertyDefinitionTemplate, TypedProperty, TypedValue, UserAction, ValueProblem, VersionAction,
    canonical_decimal, is_configured_password_hash, is_random_node_name, validate_item_name,
};
pub use operation::{
    EditOptions, EditOutcome, EditPlan, PreparedEdit, apply_edit, plan_edit, plan_replay,
};
pub use pipeline::StagedBatch;
pub use problem::{EditError, EditProblem, EditResult};
pub use session::values::{
    DEFAULT_USER, GeneratedKind, GeneratedValue, host_now, parse_now, parse_time_zone,
};
pub use snapshot::{node_at, node_spec, print_snapshot_property, typed_property};
pub use tree::{
    ChangeScope, ContentChange, DEFAULT_MIN_RECORD_LENGTH, DataStoreOptions, EditTree,
    WrittenBinary, WrittenContent,
};
pub use users::{UserEvent, UserEventKind};
pub use version::{VersionEvent, VersionEventKind};
