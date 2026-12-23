//! A post-order walk over the node graph, shared among threads.
//!
//! Compaction's copy and the verification of its result have one shape:
//! visit every distinct node once, children before parents. This module owns
//! that shape and nothing about either job; a [`WalkVisitor`] per worker
//! supplies the work.
//!
//! **Sharing work.** Each worker walks depth first on its own heap stack.
//! When another worker is idle, it hands over half of the unvisited children
//! of its shallowest unfinished node. A node whose children are not all done
//! when its own stack returns to it is *suspended* into a [`Join`]; whichever
//! worker supplies the last child finishes it. A suspended node keeps its
//! identity and not its children, so what the waiting nodes occupy depends on
//! their number and on the children they still wait for, not on their width.
//!
//! **Visiting once.** A shared exact memo records every node as claimed or
//! done. A worker that meets a node another worker has claimed does not wait:
//! it registers the parent's join with the claim and moves on. No worker ever
//! blocks while holding work, so an acyclic graph always completes.
//!
//! **Termination.** A node reachable from itself registers as waiting for
//! itself and is never done. The other work runs out, every worker goes idle
//! with an empty queue, and the root is missing: [`WalkOutcome::Cyclic`]. The
//! number of claims is finite, so this holds for every input.
//!
//! **Publication.** A visitor's result may live in a buffer only its worker
//! can see. Such a result stays with its worker until the visitor says it is
//! published, and only then reaches the memo or another worker's join. A
//! suspended node with such a child is held back the same way. For
//! the copy this is what keeps the sink's contract that a segment is written
//! after every segment it references.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::error::Result;
use crate::progress::ProgressObserver;
use crate::segment::record::RecordIdentifier;

mod join;
mod memo;
mod queue;
#[cfg(test)]
mod tests;
mod worker;

use join::Join;
use queue::{Shared, StopOnUnwind, Task};
use worker::Worker;

/// One node to visit, and where the walk met it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Visit<Place> {
    pub(crate) record: RecordIdentifier,
    /// What the visitor needs to know about the position in the tree.
    pub(crate) place: Place,
}

/// Which memo serves a node. Nodes whose result depends on their position
/// use a scope of their own, so one position's result never serves another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct MemoScope(pub(crate) u8);

impl MemoScope {
    /// The scope of every node whose result is the same wherever it is met.
    pub(crate) const SHARED: Self = Self(0);
}

/// A node's children in enumeration order, each with its edge.
pub(crate) type ChildVisits<Place, Edge> = Vec<(Edge, Visit<Place>)>;

/// The work one worker does at each node.
pub(crate) trait WalkVisitor {
    /// The position a visitor distinguishes.
    type Place: Copy + Send;
    /// What a parent keeps about each child besides its result.
    type Edge: Send;

    fn memo_scope(&self, visit: &Visit<Self::Place>) -> MemoScope;

    /// Checks a node by itself, once, before its children are enumerated.
    fn check(&mut self, _visit: &Visit<Self::Place>) -> Result<()> {
        Ok(())
    }

    /// Enumerates the children to visit before `visit` itself. Asked a second
    /// time, and must answer the same, for a node that had to wait for a
    /// child in another worker.
    fn children(
        &mut self,
        visit: &Visit<Self::Place>,
    ) -> Result<ChildVisits<Self::Place, Self::Edge>>;

    /// Finishes a node whose children are all done, in enumeration order.
    fn finish(
        &mut self,
        visit: &Visit<Self::Place>,
        children: Vec<(Self::Edge, RecordIdentifier)>,
    ) -> Result<RecordIdentifier>;

    /// Changes when every result finished before the change is published.
    fn publication_epoch(&self) -> u64;

    /// Publishes every result finished so far.
    fn publish(&mut self) -> Result<()>;
}

/// How a walk without an error ended.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum WalkOutcome {
    /// Every reachable node was finished exactly once.
    Completed {
        /// The root's result.
        root: RecordIdentifier,
        /// Distinct nodes finished.
        nodes: u64,
    },
    /// Some node is contained in its own subtree.
    Cyclic,
}

/// Walks everything `root` reaches, one thread per visitor. The calling
/// thread is one of them, and the only one that touches `observer`.
///
/// With several failures, which one is returned depends on scheduling. A
/// thread the system refuses to start only leaves the walk with fewer.
///
/// # Panics
///
/// Panics if the number of finished nodes disagrees with the number the memo
/// holds. No input can cause that; it means a logic error in this module.
pub(crate) fn walk<Visitor: WalkVisitor + Send>(
    visitors: Vec<Visitor>,
    root: Visit<Visitor::Place>,
    observer: &mut dyn ProgressObserver,
) -> Result<WalkOutcome> {
    #[cfg(test)]
    WORKERS_OF_WALKS.with_borrow_mut(|walks| walks.push(visitors.len()));
    walk_on_threads(visitors, root, observer, |_| std::thread::Builder::new())
}

#[cfg(test)]
std::thread_local! {
    /// How many workers each walk this thread started was given, so a test
    /// can prove that a command's phases do use the shared walk.
    pub(crate) static WORKERS_OF_WALKS: std::cell::RefCell<Vec<usize>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// [`walk`], with the thread each additional worker is started on.
fn walk_on_threads<Visitor: WalkVisitor + Send>(
    visitors: Vec<Visitor>,
    root: Visit<Visitor::Place>,
    observer: &mut dyn ProgressObserver,
    thread_of: impl Fn(usize) -> std::thread::Builder,
) -> Result<WalkOutcome> {
    let root_join = Arc::new(Join::awaiting(1));
    let shared = Shared::new(
        visitors.len(),
        Task {
            join: Arc::clone(&root_join),
            children: vec![(0, root)],
        },
    );
    std::thread::scope(|scope| {
        // Before the first start, so a panic between starts ends the workers
        // that already run and the scope can join them.
        let _stop = StopOnUnwind(&shared);
        let mut visitors = visitors.into_iter();
        let own = visitors.next();
        for (index, visitor) in visitors.enumerate() {
            let worker = &shared;
            let started = thread_of(index).spawn_scoped(scope, move || {
                let _stop = StopOnUnwind(worker);
                Worker::new(worker, visitor, None).run();
            });
            if started.is_err() {
                shared.one_worker_fewer();
            }
        }
        if let Some(visitor) = own {
            Worker::new(&shared, visitor, Some(&mut *observer)).run();
        }
    });
    let nodes = shared.finished_nodes.load(Ordering::Relaxed);
    observer.step_advanced(nodes);
    let occupied = shared.memo.occupied();
    if let Some(error) = shared.into_failure() {
        return Err(error);
    }
    let Some(root) = root_join.first_delivery() else {
        return Ok(WalkOutcome::Cyclic);
    };
    assert_eq!(
        nodes, occupied,
        "finished node count diverged from the number of memoized nodes"
    );
    Ok(WalkOutcome::Completed { root, nodes })
}
