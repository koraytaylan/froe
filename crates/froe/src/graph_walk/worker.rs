//! One worker's depth-first walk.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::join::{DetachedNode, Join, ParentLink, Slot};
use super::memo::{Claim, MemoKey, SegmentLookup};
use super::queue::{Shared, Task};
use super::{Visit, WalkVisitor};
use crate::error::Result;
use crate::progress::ProgressObserver;
use crate::segment::record::RecordIdentifier;

/// Nodes a worker visits between looks at whether others need work, and
/// between progress reports. Also the smallest walk that is ever shared.
pub(super) const SHARING_STRIDE: u64 = 256;

/// A node on the worker's own path.
struct Frame<Place, Edge> {
    key: MemoKey,
    visit: Visit<Place>,
    /// This node's slot in the level below it on the stack.
    index_in_parent: usize,
    slots: Vec<Slot<Place, Edge>>,
    /// The slots this worker still has to visit; the rest were handed over.
    next: usize,
    end: usize,
    /// Present once any child is resolved by another visit.
    join: Option<Arc<Join<Place>>>,
}

impl<Place, Edge> Frame<Place, Edge> {
    /// The join that receives results this worker does not produce itself.
    fn expect_from_elsewhere(&mut self, children: usize) -> Arc<Join<Place>> {
        let join = self.join.get_or_insert_with(|| Arc::new(Join::awaiting(0)));
        join.expect(children);
        Arc::clone(join)
    }
}

enum Level<Place, Edge> {
    Node(Frame<Place, Edge>),
    /// Children of a node some other worker visited.
    Handed(Task<Place>),
}

/// What the top of the stack asks for next.
enum Next<Place> {
    Visit(usize, Visit<Place>),
    LevelDone,
    Empty,
}

type NodeOf<Visitor> = DetachedNode<<Visitor as WalkVisitor>::Place>;
type LinkOf<Visitor> = ParentLink<<Visitor as WalkVisitor>::Place>;

pub(super) struct Worker<'walk, Visitor: WalkVisitor> {
    shared: &'walk Shared<Visitor::Place>,
    visitor: Visitor,
    observer: Option<&'walk mut dyn ProgressObserver>,
    stack: Vec<Level<Visitor::Place, Visitor::Edge>>,
    /// Finished here, visible only here.
    unpublished: HashMap<MemoKey, RecordIdentifier>,
    /// Results owed to other nodes' joins once they are published.
    undelivered: Vec<(LinkOf<Visitor>, RecordIdentifier)>,
    /// Suspended nodes that carry results finished here. Whichever worker
    /// supplies the last child finishes such a node, so it must not become
    /// complete before those results are published.
    held: Vec<Arc<Join<Visitor::Place>>>,
    /// Nodes off the stack whose children are all done.
    ready: Vec<NodeOf<Visitor>>,
    segments: SegmentLookup,
    epoch: u64,
    visits: u64,
    finished: u64,
}

impl<'walk, Visitor: WalkVisitor> Worker<'walk, Visitor> {
    pub(super) fn new(
        shared: &'walk Shared<Visitor::Place>,
        visitor: Visitor,
        observer: Option<&'walk mut dyn ProgressObserver>,
    ) -> Self {
        let epoch = visitor.publication_epoch();
        Self {
            shared,
            visitor,
            observer,
            stack: Vec::new(),
            unpublished: HashMap::new(),
            undelivered: Vec::new(),
            held: Vec::new(),
            ready: Vec::new(),
            segments: SegmentLookup::new(),
            epoch,
            visits: 0,
            finished: 0,
        }
    }

    pub(super) fn run(mut self) {
        if let Err(error) = self.walk() {
            self.shared.fail(error);
        }
        self.count_finished();
    }

    fn walk(&mut self) -> Result<()> {
        while !self.shared.is_stopped() {
            if let Some(node) = self.ready.pop() {
                self.finish_detached(node)?;
                continue;
            }
            match self.next() {
                Next::Visit(index, visit) => self.enter(index, visit)?,
                Next::LevelDone => self.leave_level()?,
                Next::Empty => {
                    if !self.find_work()? {
                        return Ok(());
                    }
                }
            }
        }
        Ok(())
    }

    fn next(&mut self) -> Next<Visitor::Place> {
        match self.stack.last_mut() {
            None => Next::Empty,
            Some(Level::Handed(task)) => task
                .children
                .pop()
                .map_or(Next::LevelDone, |(index, visit)| Next::Visit(index, visit)),
            Some(Level::Node(frame)) if frame.next < frame.end => {
                let index = frame.next;
                frame.next += 1;
                Next::Visit(index, frame.slots[index].visit)
            }
            Some(Level::Node(_)) => Next::LevelDone,
        }
    }

    fn enter(&mut self, index: usize, visit: Visit<Visitor::Place>) -> Result<()> {
        self.visits += 1;
        if self.visits.is_multiple_of(SHARING_STRIDE) {
            self.count_finished();
            if self.shared.is_hungry() {
                self.share_work();
            }
        }
        let scope = self.visitor.memo_scope(&visit);
        let key = self
            .shared
            .memo
            .key(&mut self.segments, scope, visit.record);
        if let Some(&result) = self.unpublished.get(&key) {
            self.resolve_in_level(index, result);
            return Ok(());
        }
        let level = self.stack.last_mut().expect("a visit has a level above it");
        let claim = self
            .shared
            .memo
            .claim(&mut self.segments, key, || ParentLink {
                join: match level {
                    Level::Node(frame) => frame.expect_from_elsewhere(1),
                    // Handed-over children were counted when they were handed.
                    Level::Handed(task) => Arc::clone(&task.join),
                },
                index,
            });
        match claim {
            Claim::Waiting => {}
            Claim::Done(result) => self.resolve_in_level(index, result),
            Claim::Fresh => {
                self.visitor.check(&visit)?;
                let slots = self.enumerate(&visit)?;
                self.stack.push(Level::Node(Frame {
                    key,
                    visit,
                    index_in_parent: index,
                    next: 0,
                    end: slots.len(),
                    slots,
                    join: None,
                }));
            }
        }
        Ok(())
    }

    fn enumerate(
        &mut self,
        visit: &Visit<Visitor::Place>,
    ) -> Result<Vec<Slot<Visitor::Place, Visitor::Edge>>> {
        Ok(self
            .visitor
            .children(visit)?
            .into_iter()
            .map(|(edge, visit)| Slot {
                edge,
                visit,
                result: None,
            })
            .collect())
    }

    /// The result of a child whose parent is complete: published, or finished
    /// by this very worker (see [`Join::deliver_if_last`]).
    fn result_of(&mut self, visit: &Visit<Visitor::Place>) -> RecordIdentifier {
        let scope = self.visitor.memo_scope(visit);
        let key = self
            .shared
            .memo
            .key(&mut self.segments, scope, visit.record);
        self.unpublished
            .get(&key)
            .copied()
            .or_else(|| self.shared.memo.done(&mut self.segments, key))
            .expect("a node completes after every child")
    }

    /// Hands the result of child `index` to the level on top of the stack.
    fn resolve_in_level(&mut self, index: usize, result: RecordIdentifier) {
        match self
            .stack
            .last_mut()
            .expect("a result has a level to go to")
        {
            Level::Node(frame) => frame.slots[index].result = Some(result),
            Level::Handed(task) => {
                let link = ParentLink {
                    join: Arc::clone(&task.join),
                    index,
                };
                self.resolve_elsewhere(link, result);
            }
        }
    }

    /// Hands a result to a node that is not on this stack. If this was the
    /// last one missing, this worker finishes that node and may use the
    /// result at once; otherwise it has to be published first.
    fn resolve_elsewhere(&mut self, link: LinkOf<Visitor>, result: RecordIdentifier) {
        match link.join.deliver_if_last() {
            Some(node) => self.ready.push(node),
            None => self.undelivered.push((link, result)),
        }
    }

    fn leave_level(&mut self) -> Result<()> {
        let Some(Level::Node(mut frame)) = self.stack.pop() else {
            return Ok(());
        };
        if let Some(join) = frame.join.take() {
            if join.is_outstanding() {
                self.suspend(&frame, &join);
                return Ok(());
            }
            join.collect_into(&mut frame.slots);
        }
        let result = self.finish(frame.key, &frame.visit, frame.slots)?;
        self.resolve_in_level(frame.index_in_parent, result);
        Ok(())
    }

    /// Takes a node off the stack while other visits still owe it results,
    /// which makes it a result its own parent now waits for.
    fn suspend(
        &mut self,
        frame: &Frame<Visitor::Place, Visitor::Edge>,
        join: &Arc<Join<Visitor::Place>>,
    ) {
        if frame.slots.iter().any(|slot| slot.result.is_some()) {
            join.expect(1);
            self.held.push(Arc::clone(join));
        }
        let parent = match self
            .stack
            .last_mut()
            .expect("the root is itself handed over")
        {
            Level::Node(parent) => parent.expect_from_elsewhere(1),
            Level::Handed(task) => Arc::clone(&task.join),
        };
        self.ready.extend(join.suspend(DetachedNode {
            key: frame.key,
            visit: frame.visit,
            parent: ParentLink {
                join: parent,
                index: frame.index_in_parent,
            },
        }));
    }

    fn finish_detached(&mut self, node: NodeOf<Visitor>) -> Result<()> {
        let slots = self
            .enumerate(&node.visit)?
            .into_iter()
            .map(|mut slot| {
                slot.result = Some(self.result_of(&slot.visit));
                slot
            })
            .collect();
        let result = self.finish(node.key, &node.visit, slots)?;
        self.resolve_elsewhere(node.parent, result);
        Ok(())
    }

    fn finish(
        &mut self,
        key: MemoKey,
        visit: &Visit<Visitor::Place>,
        slots: Vec<Slot<Visitor::Place, Visitor::Edge>>,
    ) -> Result<RecordIdentifier> {
        let children = slots
            .into_iter()
            .map(|slot| {
                let result = slot.result.expect("a node finishes after every child");
                (slot.edge, result)
            })
            .collect();
        let result = self.visitor.finish(visit, children)?;
        self.finished += 1;
        // Before this result joins them: it belongs to the new epoch.
        if self.visitor.publication_epoch() != self.epoch {
            self.release_published();
        }
        self.unpublished.insert(key, result);
        Ok(result)
    }

    /// Lets the other workers see every result held back so far.
    fn release_published(&mut self) {
        self.epoch = self.visitor.publication_epoch();
        for (key, result) in self.unpublished.drain() {
            for waiter in self.shared.memo.complete(&mut self.segments, key, result) {
                self.ready.extend(waiter.join.deliver(waiter.index, result));
            }
        }
        for (link, result) in self.undelivered.drain(..) {
            self.ready.extend(link.join.deliver(link.index, result));
        }
        for join in self.held.drain(..) {
            self.ready.extend(join.lift_hold());
        }
    }

    /// Finds the next work for an empty stack. `false` ends the worker.
    fn find_work(&mut self) -> Result<bool> {
        let mut task = self.shared.try_take();
        if task.is_none() {
            // About to go idle, so nothing may stay behind: another worker's
            // node could be waiting for it. Releasing can make nodes ready.
            if self.holds_anything_back() {
                self.visitor.publish()?;
                self.release_published();
                return Ok(true);
            }
            self.count_finished();
            task = match &mut self.observer {
                Some(observer) => self
                    .shared
                    .wait_for_task(Some(&mut |nodes| observer.step_advanced(nodes))),
                None => self.shared.wait_for_task(None),
            };
        }
        let Some(task) = task else {
            return Ok(false);
        };
        self.stack.push(Level::Handed(task));
        Ok(true)
    }

    fn holds_anything_back(&self) -> bool {
        !(self.unpublished.is_empty() && self.undelivered.is_empty() && self.held.is_empty())
    }

    /// Hands over half of the unvisited children of the shallowest node that
    /// has any, which is the largest piece of work this worker can name.
    fn share_work(&mut self) {
        let top = self.stack.len().saturating_sub(1);
        for (depth, level) in self.stack.iter_mut().enumerate() {
            let remaining = match level {
                Level::Node(frame) => frame.end - frame.next,
                Level::Handed(task) => task.children.len(),
            };
            // The top level's last child stays: it is this worker's own.
            let handed = if depth == top {
                remaining / 2
            } else {
                remaining.div_ceil(2)
            };
            if handed == 0 {
                continue;
            }
            let task = match level {
                Level::Node(frame) => {
                    let end = frame.end;
                    frame.end -= handed;
                    Task {
                        join: frame.expect_from_elsewhere(handed),
                        children: (frame.end..end)
                            .rev()
                            .map(|index| (index, frame.slots[index].visit))
                            .collect(),
                    }
                }
                Level::Handed(task) => Task {
                    join: Arc::clone(&task.join),
                    children: task.children.drain(..handed).collect(),
                },
            };
            self.shared.hand_over(task);
            return;
        }
    }

    fn count_finished(&mut self) {
        let finished = std::mem::take(&mut self.finished);
        let total = self
            .shared
            .finished_nodes
            .fetch_add(finished, Ordering::Relaxed)
            + finished;
        if let Some(observer) = &mut self.observer {
            observer.step_advanced(total);
        }
    }
}
