//! What the workers share: handed-over work, idleness, and the first failure.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use super::Visit;
use super::join::Join;
use super::memo::SharedMemo;
use crate::error::Error;

/// How long the observing worker sleeps between progress reports while idle.
const IDLE_REPORT_INTERVAL: Duration = Duration::from_millis(100);

/// Children of one node, handed to whichever worker is free. Each result is
/// already counted as outstanding in `join`.
pub(super) struct Task<Place, Edge> {
    pub(super) join: Arc<Join<Place, Edge>>,
    /// Slot index and node, last to visit first.
    pub(super) children: Vec<(usize, Visit<Place>)>,
}

struct QueueState<Place, Edge> {
    tasks: Vec<Task<Place, Edge>>,
    /// Workers that run or will run; the walk is out of work when all idle.
    workers: usize,
    idle_workers: usize,
    failure: Option<Error>,
}

pub(super) struct Shared<Place, Edge> {
    queue: Mutex<QueueState<Place, Edge>>,
    changed: Condvar,
    /// More workers are idle than there are tasks for them.
    hungry: AtomicBool,
    /// The walk is over: complete, failed, or out of work.
    stopped: AtomicBool,
    pub(super) finished_nodes: AtomicU64,
    pub(super) memo: SharedMemo<Place, Edge>,
}

impl<Place, Edge> Shared<Place, Edge> {
    pub(super) fn new(workers: usize, first: Task<Place, Edge>) -> Self {
        Self {
            queue: Mutex::new(QueueState {
                tasks: vec![first],
                workers,
                idle_workers: 0,
                failure: None,
            }),
            changed: Condvar::new(),
            hungry: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            finished_nodes: AtomicU64::new(0),
            memo: SharedMemo::new(),
        }
    }

    fn queue(&self) -> MutexGuard<'_, QueueState<Place, Edge>> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn update_hunger(&self, queue: &QueueState<Place, Edge>) {
        self.hungry
            .store(queue.idle_workers > queue.tasks.len(), Ordering::Relaxed);
    }

    pub(super) fn is_hungry(&self) -> bool {
        self.hungry.load(Ordering::Relaxed)
    }

    pub(super) fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }

    /// Stops counting on a worker whose thread did not start. The caller is
    /// itself a worker that is not idle yet, so the rest cannot already have
    /// been waiting for this one alone.
    pub(super) fn one_worker_fewer(&self) {
        self.queue().workers -= 1;
    }

    pub(super) fn hand_over(&self, task: Task<Place, Edge>) {
        let mut queue = self.queue();
        queue.tasks.push(task);
        self.update_hunger(&queue);
        drop(queue);
        self.changed.notify_one();
    }

    pub(super) fn try_take(&self) -> Option<Task<Place, Edge>> {
        let mut queue = self.queue();
        let task = queue.tasks.pop();
        self.update_hunger(&queue);
        task
    }

    /// Waits for work. `None` ends the worker. The caller must hold nothing
    /// another worker waits for, because the last worker to arrive here
    /// concludes that nothing more can ever finish.
    pub(super) fn wait_for_task(
        &self,
        mut report: Option<&mut dyn FnMut(u64)>,
    ) -> Option<Task<Place, Edge>> {
        let mut queue = self.queue();
        queue.idle_workers += 1;
        loop {
            if self.is_stopped() {
                return None;
            }
            if let Some(task) = queue.tasks.pop() {
                queue.idle_workers -= 1;
                self.update_hunger(&queue);
                return Some(task);
            }
            if queue.idle_workers == queue.workers {
                drop(queue);
                self.stop();
                return None;
            }
            self.update_hunger(&queue);
            if let Some(report) = &mut report {
                queue = self
                    .changed
                    .wait_timeout(queue, IDLE_REPORT_INTERVAL)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
                drop(queue);
                report(self.finished_nodes.load(Ordering::Relaxed));
                queue = self.queue();
            } else {
                queue = self
                    .changed
                    .wait(queue)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        }
    }

    pub(super) fn fail(&self, error: Error) {
        self.queue().failure.get_or_insert(error);
        self.stop();
    }

    fn stop(&self) {
        // Under the queue's lock, so no worker can test the flag and then
        // miss the notification.
        let queue = self.queue();
        self.stopped.store(true, Ordering::Relaxed);
        drop(queue);
        self.changed.notify_all();
    }

    pub(super) fn into_failure(self) -> Option<Error> {
        self.queue
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner)
            .failure
    }
}

/// Ends the walk when a worker panics. The others would otherwise sleep
/// forever and the scope would never join them to pass the panic on.
pub(super) struct StopOnUnwind<'shared, Place, Edge>(pub(super) &'shared Shared<Place, Edge>);

impl<Place, Edge> Drop for StopOnUnwind<'_, Place, Edge> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.stop();
        }
    }
}
