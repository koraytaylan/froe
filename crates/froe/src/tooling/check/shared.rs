//! Verifying one whole node tree with several threads.
//!
//! Each node gets the checks [`verify_node_tree`] gives it, once, and a tree
//! passes only if every node does and no node contains itself. What a shared
//! walk cannot do is name the *first* defect in tree order, so a tree that
//! fails is verified again by the serial walk, whose error is the answer.

use super::subtree::check_node;
use super::{BinaryCheck, NodeState, RecordIdentifier, Result, SegmentProvider, SubtreeChecks};
use crate::content::walk_provider::WalkProvider;
use crate::error::Error;
use crate::graph_walk::{MemoScope, Visit, WalkOutcome, WalkVisitor, walk};
use crate::progress::ProgressObserver;
use crate::tooling::NodeTreeVerifier;

/// Verifies exactly what [`super::verify_node_tree`] verifies, with
/// `workers` threads, and returns the number of distinct nodes.
pub(crate) fn verify_node_tree_shared(
    provider: &(dyn SegmentProvider + Sync),
    root: RecordIdentifier,
    workers: usize,
    observer: &mut dyn ProgressObserver,
) -> Result<u64> {
    let serially = |observer: &mut dyn ProgressObserver| {
        let mut verifier = NodeTreeVerifier::new(provider);
        verifier.verify_with_progress(root, observer)?;
        Ok(verifier.verified_nodes())
    };
    if workers <= 1 {
        return serially(observer);
    }
    let visitors: Vec<VerifyVisitor<'_>> = (0..workers)
        .map(|_| VerifyVisitor {
            provider: WalkProvider::new(provider),
            finished: 0,
        })
        .collect();
    let failure = match walk(
        visitors,
        Visit {
            record: root,
            place: (),
        },
        observer,
    ) {
        Ok(WalkOutcome::Completed { nodes, .. }) => return Ok(nodes),
        Ok(WalkOutcome::Cyclic) => Error::InvalidFormat {
            details: format!("a node below {root} is contained in its own subtree"),
        },
        Err(error) => error,
    };
    // Reports nothing: its count would run backwards from the shared walk's.
    serially(&mut crate::progress::DiscardedProgress)?;
    // The two disagree, so one of them could not read what the other could.
    Err(failure)
}

struct VerifyVisitor<'provider> {
    provider: WalkProvider<'provider>,
    finished: u64,
}

impl WalkVisitor for VerifyVisitor<'_> {
    type Place = ();
    type Edge = ();

    fn memo_scope(&self, _visit: &Visit<()>) -> MemoScope {
        MemoScope::SHARED
    }

    fn check(&mut self, visit: &Visit<()>) -> Result<()> {
        check_node(
            &NodeState::new(&self.provider, visit.record),
            SubtreeChecks {
                binaries: BinaryCheck::EveryBlock,
                stable_identifiers: true,
                external: None,
            },
        )
    }

    fn children(&mut self, visit: &Visit<()>) -> Result<Vec<((), Visit<()>)>> {
        NodeState::new(&self.provider, visit.record)
            .children()?
            .map(|child| {
                let record = child?.1.record_identifier();
                Ok(((), Visit { record, place: () }))
            })
            .collect()
    }

    fn finish(
        &mut self,
        visit: &Visit<()>,
        _children: Vec<((), RecordIdentifier)>,
    ) -> Result<RecordIdentifier> {
        self.finished += 1;
        Ok(visit.record)
    }

    /// A certificate needs no buffer: each node publishes the one before it.
    fn publication_epoch(&self) -> u64 {
        self.finished
    }

    fn publish(&mut self) -> Result<()> {
        Ok(())
    }
}

/// The shared walk refuses a defective tree with the serial walk's error.
#[cfg(test)]
pub(super) fn assert_shared_walk_refuses_alike(
    provider: &(dyn SegmentProvider + Sync),
    root: RecordIdentifier,
) {
    let serial = super::verify_node_tree(provider, root).expect_err("the serial walk refuses");
    let shared =
        verify_node_tree_shared(provider, root, 4, &mut crate::progress::DiscardedProgress)
            .expect_err("the shared walk refuses");
    assert_eq!(serial.to_string(), shared.to_string());
}
