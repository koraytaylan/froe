//! Where the results of children visited elsewhere meet their parent.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::Visit;
use super::memo::MemoKey;
use crate::segment::record::RecordIdentifier;

/// One child of a node being visited.
pub(super) struct Slot<Place, Edge> {
    pub(super) edge: Edge,
    pub(super) visit: Visit<Place>,
    pub(super) result: Option<RecordIdentifier>,
}

/// A place in a parent that expects one child's result.
pub(super) struct ParentLink<Place, Edge> {
    pub(super) join: Arc<Join<Place, Edge>>,
    pub(super) index: usize,
}

/// A node whose own worker is done with it while children are outstanding,
/// or one whose last child just arrived.
pub(super) struct DetachedNode<Place, Edge> {
    pub(super) key: MemoKey,
    pub(super) visit: Visit<Place>,
    pub(super) slots: Vec<Slot<Place, Edge>>,
    pub(super) parent: ParentLink<Place, Edge>,
}

struct JoinState<Place, Edge> {
    outstanding: usize,
    deliveries: Vec<(usize, RecordIdentifier)>,
    suspended: Option<DetachedNode<Place, Edge>>,
}

/// Collects results for one node from other workers.
pub(super) struct Join<Place, Edge> {
    state: Mutex<JoinState<Place, Edge>>,
}

impl<Place, Edge> Join<Place, Edge> {
    pub(super) fn awaiting(outstanding: usize) -> Self {
        Self {
            state: Mutex::new(JoinState {
                outstanding,
                deliveries: Vec::new(),
                suspended: None,
            }),
        }
    }

    fn state(&self) -> MutexGuard<'_, JoinState<Place, Edge>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Expects `children` more results.
    pub(super) fn expect(&self, children: usize) {
        self.state().outstanding += children;
    }

    pub(super) fn is_outstanding(&self) -> bool {
        self.state().outstanding != 0
    }

    /// Moves every delivered result into its slot.
    pub(super) fn collect_into(&self, slots: &mut [Slot<Place, Edge>]) {
        for (index, result) in self.state().deliveries.drain(..) {
            slots[index].result = Some(result);
        }
    }

    /// The first delivered result: the root's, for the join that awaits it.
    pub(super) fn first_delivery(&self) -> Option<RecordIdentifier> {
        self.state().deliveries.first().map(|(_, result)| *result)
    }

    /// Parks a node until its last result arrives. Returns it instead when
    /// that has already happened.
    pub(super) fn suspend(
        &self,
        node: DetachedNode<Place, Edge>,
    ) -> Option<DetachedNode<Place, Edge>> {
        let mut state = self.state();
        state.suspended = Some(node);
        state.take_if_complete()
    }

    /// Delivers a published result, returning the parent if it was the last.
    pub(super) fn deliver(
        &self,
        index: usize,
        result: RecordIdentifier,
    ) -> Option<DetachedNode<Place, Edge>> {
        let mut state = self.state();
        state.outstanding -= 1;
        state.deliveries.push((index, result));
        state.take_if_complete()
    }

    /// Lifts the hold a worker placed with [`Join::expect`] when it suspended
    /// a node whose slots carried results it had not published.
    pub(super) fn lift_hold(&self) -> Option<DetachedNode<Place, Edge>> {
        let mut state = self.state();
        state.outstanding -= 1;
        state.take_if_complete()
    }

    /// Delivers a result its worker has not published, which is allowed only
    /// when the same worker goes on to finish the parent. Returns `None`,
    /// delivering nothing, when it would not.
    pub(super) fn deliver_if_last(
        &self,
        index: usize,
        result: RecordIdentifier,
    ) -> Option<DetachedNode<Place, Edge>> {
        let mut state = self.state();
        if state.outstanding != 1 || state.suspended.is_none() {
            return None;
        }
        state.outstanding = 0;
        state.deliveries.push((index, result));
        state.take_if_complete()
    }
}

impl<Place, Edge> JoinState<Place, Edge> {
    fn take_if_complete(&mut self) -> Option<DetachedNode<Place, Edge>> {
        if self.outstanding != 0 {
            return None;
        }
        let mut node = self.suspended.take()?;
        for (index, result) in self.deliveries.drain(..) {
            node.slots[index].result = Some(result);
        }
        Some(node)
    }
}

/// Suspended nodes chain through their parents, as deep as the tree. An
/// abandoned walk must release that chain without recursing along it.
impl<Place, Edge> Drop for Join<Place, Edge> {
    fn drop(&mut self) {
        let mut next = take_parent(self);
        while let Some(join) = next {
            next = Arc::into_inner(join).and_then(|mut join| take_parent(&mut join));
        }
    }
}

fn take_parent<Place, Edge>(join: &mut Join<Place, Edge>) -> Option<Arc<Join<Place, Edge>>> {
    join.state
        .get_mut()
        .unwrap_or_else(PoisonError::into_inner)
        .suspended
        .take()
        .map(|node| node.parent.join)
}
