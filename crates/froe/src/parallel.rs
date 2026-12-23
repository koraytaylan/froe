//! How wide froe fans a scan out.
//!
//! Scans over a store's segments start as many scoped workers as the machine
//! offers. Walks over one node graph, which copy and verify a tree, start at
//! most [`MAXIMUM_GRAPH_WALK_WORKERS`].

/// Workers to spawn for `work_items` units of work.
///
/// Never more than the machine offers, never more than there is work for,
/// and never zero: a store with one archive still gets one worker, and a
/// machine that will not report its parallelism gets one rather than none.
pub(crate) fn worker_count(work_items: usize) -> usize {
    std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(work_items.max(1))
}

/// Workers for a walk over one node graph.
///
/// Capped, because each worker holds private caches: the cap is what keeps a
/// walk's memory a constant rather than a function of the host.
pub(crate) fn graph_walk_worker_count() -> usize {
    worker_count(MAXIMUM_GRAPH_WALK_WORKERS)
}

/// The most workers one graph walk starts.
pub(crate) const MAXIMUM_GRAPH_WALK_WORKERS: usize = 8;

#[cfg(test)]
mod tests {
    use super::{MAXIMUM_GRAPH_WALK_WORKERS, graph_walk_worker_count};

    #[test]
    fn a_graph_walk_uses_the_machine_up_to_its_limit() {
        let available = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
        assert_eq!(MAXIMUM_GRAPH_WALK_WORKERS, 8);
        assert_eq!(graph_walk_worker_count(), available.min(8));
    }
}
