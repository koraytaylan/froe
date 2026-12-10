//! Why a batch is refused: every refusal is typed, names the path, and —
//! where it stands in for an Oak commit hook — the hook and the rule of the
//! specification's §3.12 it applies.

use std::fmt;

use crate::error::Error;
use crate::segment::record::RecordIdentifier;

/// Why a batch cannot be applied to the content it meets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditProblem {
    /// The node an operation addresses does not exist (at that point in
    /// the batch).
    NodeNotFound {
        /// The missing node.
        path: String,
    },
    /// The target of `add-node`, `move`, `copy` or `rename` exists.
    NodeExists {
        /// The existing node.
        path: String,
    },
    /// `remove-property` names a property the node does not carry.
    PropertyNotFound {
        /// The node.
        path: String,
        /// The missing property.
        name: String,
    },
    /// The content root cannot be added, removed, moved or reordered.
    RootNotEditable,
    /// A node cannot be moved or copied into its own subtree.
    IntoItself {
        /// The source.
        from: String,
        /// The target inside it.
        to: String,
    },
    /// A `{"record":…}` binary does not name an inline binary of the
    /// stated length in this store.
    BinaryRecordMismatch {
        /// The record named.
        record: RecordIdentifier,
        /// What the store holds there, described.
        found: String,
    },
    /// A `test` operation's condition is false.
    PreconditionFailed {
        /// The node tested (or `/` for a head test).
        path: String,
        /// What was expected and what was found.
        details: String,
    },
    /// A node type is missing from the registry or cannot be used the way
    /// the operation uses it.
    InvalidNodeType {
        /// The node.
        path: String,
        /// The type.
        name: String,
        /// What is wrong with it.
        reason: &'static str,
    },
    /// `order-before` under a parent whose type does not allow ordering.
    NotOrderable {
        /// The parent.
        path: String,
    },
    /// Oak refuses an edit because a versionable node is checked in
    /// (`write-versioning.md` §1.3, §4.1, §7): the session's
    /// `VersionException`, or `VersionEditor`'s `OakVersion0001` /
    /// `OakVersion0000` at commit. Automatic versioning checks the node out
    /// first; `--no-auto-version` refuses with this.
    CheckedIn {
        /// Oak's failure: `VersionException`, `OakVersion0001` or
        /// `OakVersion0000`.
        code: &'static str,
        /// The item the edit touched.
        path: String,
        /// The checked-in versionable node that makes it read-only.
        checked_in: String,
        /// Oak's message.
        details: String,
    },
    /// A generated value the batch was given to reuse (`--generated`, or
    /// the plan an apply replays) does not fit where the batch generates
    /// it, or the batch never generates it: the replay would not be exact.
    PinnedValue {
        /// The node the value belongs to.
        path: String,
        /// What does not fit.
        details: String,
    },
    /// A refusal standing in for an Oak commit hook or session-layer rule
    /// froe does not reproduce, or a constraint Oak would fail the commit
    /// on.
    Refused {
        /// The rule of the specification's §3.12 (`R-copy`, …) or the
        /// check (`TypeEditor`, …).
        rule: &'static str,
        /// The path the rule fired at.
        path: String,
        /// What fired it.
        details: String,
    },
}

impl fmt::Display for EditProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditProblem::NodeNotFound { path } => write!(formatter, "no node at {path}"),
            EditProblem::NodeExists { path } => {
                write!(formatter, "a node already exists at {path}")
            }
            EditProblem::PropertyNotFound { path, name } => {
                write!(formatter, "{path} has no property {name}")
            }
            EditProblem::RootNotEditable => {
                write!(
                    formatter,
                    "the content root cannot be added, removed or moved"
                )
            }
            EditProblem::IntoItself { from, to } => {
                write!(
                    formatter,
                    "{from} cannot be moved or copied into itself at {to}"
                )
            }
            EditProblem::BinaryRecordMismatch { record, found } => write!(
                formatter,
                "binary record {record} is not the binary named: {found}"
            ),
            EditProblem::PreconditionFailed { path, details } => {
                write!(formatter, "test failed at {path}: {details}")
            }
            EditProblem::InvalidNodeType { path, name, reason } => {
                write!(formatter, "{path}: node type {name} {reason}")
            }
            EditProblem::NotOrderable { path } => {
                write!(formatter, "{path} does not have orderable child nodes")
            }
            EditProblem::CheckedIn {
                code,
                path,
                checked_in,
                details,
            } => write!(
                formatter,
                "{code} at {path}: {details} (the versionable node {checked_in} is checked in)"
            ),
            EditProblem::PinnedValue { path, details } => {
                write!(formatter, "pinned generated value at {path}: {details}")
            }
            EditProblem::Refused {
                rule,
                path,
                details,
            } => write!(formatter, "{rule} at {path}: {details}"),
        }
    }
}

/// A batch that cannot be applied: a store failure, or a refusal.
#[derive(Debug)]
pub enum EditError {
    /// Reading or writing the store failed.
    Store(Error),
    /// The batch was refused.
    Refused {
        /// The operation's position in the batch (zero-based), when the
        /// refusal arose resolving one operation; `None` for a check of
        /// the batch's combined effect.
        operation: Option<usize>,
        /// Why.
        problem: EditProblem,
    },
}

impl EditError {
    /// A refusal not yet attributed to an operation.
    #[must_use]
    pub fn refused(problem: EditProblem) -> Self {
        EditError::Refused {
            operation: None,
            problem,
        }
    }

    /// A refusal by `rule` at `path`.
    pub(crate) fn rule(
        rule: &'static str,
        path: impl Into<String>,
        details: impl Into<String>,
    ) -> Self {
        // A name only Java holds reads as Oak's message renders it once
        // encoded as UTF-8 (`crate::java_name`).
        let path: String = path.into();
        let details: String = details.into();
        Self::refused(EditProblem::Refused {
            rule,
            path: crate::java_name::scrub(&path).into_owned(),
            details: crate::java_name::scrub(&details).into_owned(),
        })
    }

    /// Attributes a refusal to operation `index`.
    #[must_use]
    pub fn at_operation(self, index: usize) -> Self {
        match self {
            EditError::Refused { problem, operation } => EditError::Refused {
                operation: operation.or(Some(index)),
                problem,
            },
            EditError::Store(error) => EditError::Store(error),
        }
    }
}

impl fmt::Display for EditError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditError::Store(error) => error.fmt(formatter),
            EditError::Refused {
                operation: Some(operation),
                problem,
            } => write!(formatter, "operation {}: {problem}", operation + 1),
            EditError::Refused {
                operation: None,
                problem,
            } => problem.fmt(formatter),
        }
    }
}

impl std::error::Error for EditError {}

impl From<Error> for EditError {
    fn from(error: Error) -> Self {
        EditError::Store(error)
    }
}

/// The result of a step that can be refused.
pub type EditResult<T> = std::result::Result<T, EditError>;
