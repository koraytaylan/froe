//! Automatic checkpoint cleanup must preserve every possible indexer
//! reference, including arrays and pending-release lists.

use super::{NodeState, RecordIdentifier, Result, current_time_milliseconds, read_long_property};
use crate::content::node::PropertyValues;
use crate::content::property::PropertyValue;
use std::collections::{BTreeMap, BTreeSet};

/// Maps every string value on the content root's `/:async` node to the
/// properties that contain it. A value can name a missing checkpoint.
/// Deletion is deliberately more conservative than the digest's dangling
/// lane check, which excludes pending releases and non-UUID values.
pub fn async_checkpoint_references(
    head: &NodeState<'_>,
) -> Result<BTreeMap<String, BTreeSet<String>>> {
    let mut references = BTreeMap::<String, BTreeSet<String>>::new();
    if let Some(root) = head.child_node("root")?
        && let Some(state) = root.child_node(":async")?
    {
        for property in state.properties()? {
            let mut record = |value| {
                if let PropertyValue::String(name) = value {
                    references
                        .entry(name)
                        .or_default()
                        .insert(property.name.clone());
                }
            };
            match property.values {
                PropertyValues::Single(value) => record(value),
                PropertyValues::Multiple(values) => values.into_iter().for_each(record),
            }
        }
    }
    Ok(references)
}

/// A checkpoint eligible for cleanup during creation, unless protected by
/// one or more properties on `/:async`.
#[derive(Debug, PartialEq, Eq)]
pub struct CheckpointCleanup {
    /// Existing checkpoint name.
    pub name: String,
    /// The expired timestamp, or `None` for a missing or malformed timestamp.
    pub expires_milliseconds: Option<i64>,
    /// Property names on `/:async` protecting this checkpoint. An empty
    /// set means the checkpoint will be removed.
    pub references: BTreeSet<String>,
}

/// The exact cleanup set for a new checkpoint on one immutable super-root.
/// Time spent reviewing this plan does not add more removals or shorten
/// the lifetime of the new checkpoint.
#[derive(Debug, PartialEq, Eq)]
pub struct CheckpointCreationPlan {
    pub(super) head: RecordIdentifier,
    pub(super) cleanup: Vec<CheckpointCleanup>,
    pub(super) cutoff: i64,
}

impl CheckpointCreationPlan {
    /// Capture the cleanup candidates and their references at this super-root.
    pub fn new(head: &NodeState<'_>) -> Result<Self> {
        Self::at(head, current_time_milliseconds())
    }

    pub(super) fn at(head: &NodeState<'_>, cutoff: i64) -> Result<Self> {
        let mut cleanup = Vec::new();
        if let Some(container) = head.child_node("checkpoints")? {
            let mut references = async_checkpoint_references(head)?;
            for (name, checkpoint) in container.child_node_entries()? {
                let expires_milliseconds = read_long_property(&checkpoint, "timestamp")?;
                if expires_milliseconds.is_none_or(|expiry| cutoff > expiry) {
                    cleanup.push(CheckpointCleanup {
                        references: references.remove(&name).unwrap_or_default(),
                        name,
                        expires_milliseconds,
                    });
                }
            }
        }
        Ok(Self {
            head: head.record_identifier(),
            cleanup,
            cutoff,
        })
    }

    /// Existing checkpoints considered for removal, including those kept
    /// because the asynchronous indexer references them.
    #[must_use]
    pub fn cleanup(&self) -> &[CheckpointCleanup] {
        &self.cleanup
    }
}
