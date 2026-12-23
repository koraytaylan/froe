//! The shared walk on synthetic graphs, where each finished node checks the
//! contract that real visitors rely on: every child is done exactly once, in
//! its own slot, and visible to this worker before its parent finishes.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::*;
use crate::error::Error;
use crate::progress::DiscardedProgress;
use crate::segment::identifier::SegmentIdentifier;

const SOURCE: SegmentIdentifier = SegmentIdentifier::new(1, 0xA000_0000_0000_0001);
const RESULT: SegmentIdentifier = SegmentIdentifier::new(2, 0xA000_0000_0000_0002);

fn source(node: usize) -> RecordIdentifier {
    RecordIdentifier {
        segment: SOURCE,
        record_number: u32::try_from(node).expect("small graph"),
    }
}

fn visit(node: usize) -> Visit<()> {
    Visit {
        record: source(node),
        place: (),
    }
}

/// What every visitor of one walk records.
#[derive(Default)]
struct Ledger {
    next_result: AtomicU32,
    /// Which node each result stands for.
    node_of_result: Mutex<HashMap<RecordIdentifier, usize>>,
    published: Mutex<HashSet<RecordIdentifier>>,
    finishes: Mutex<HashMap<usize, usize>>,
    checks: Mutex<HashMap<usize, usize>>,
}

struct GraphVisitor<'graph> {
    graph: &'graph [Vec<usize>],
    ledger: &'graph Ledger,
    /// Results a "segment" holds before it is published by itself.
    segment_nodes: usize,
    pending: Vec<RecordIdentifier>,
    epoch: u64,
    fails_at: Option<usize>,
    panics_at: Option<usize>,
}

impl GraphVisitor<'_> {
    fn publish_pending(&mut self) {
        self.ledger
            .published
            .lock()
            .expect("ledger")
            .extend(self.pending.drain(..));
        self.epoch += 1;
    }
}

impl WalkVisitor for GraphVisitor<'_> {
    type Place = ();
    type Edge = usize;

    fn memo_scope(&self, _visit: &Visit<()>) -> MemoScope {
        MemoScope::SHARED
    }

    fn check(&mut self, visit: &Visit<()>) -> Result<()> {
        let node = visit.record.record_number as usize;
        let mut checks = self.ledger.checks.lock().expect("ledger");
        *checks.entry(node).or_default() += 1;
        Ok(())
    }

    fn children(&mut self, visit: &Visit<()>) -> Result<ChildVisits<(), usize>> {
        let node = visit.record.record_number as usize;
        Ok(self.graph[node]
            .iter()
            .map(|&child| (child, super::tests::visit(child)))
            .collect())
    }

    fn finish(
        &mut self,
        visit: &Visit<()>,
        children: Vec<(usize, RecordIdentifier)>,
    ) -> Result<RecordIdentifier> {
        let node = visit.record.record_number as usize;
        if self.fails_at == Some(node) {
            return Err(Error::InvalidFormat {
                details: format!("node {node} is defective"),
            });
        }
        assert_ne!(self.panics_at, Some(node), "node {node} panics");
        let expected: Vec<usize> = children.iter().map(|(edge, _)| *edge).collect();
        assert_eq!(expected, self.graph[node], "children keep their order");
        for (child, result) in &children {
            assert_eq!(
                self.ledger.node_of_result.lock().expect("ledger")[result],
                *child,
                "each slot holds its own child's result"
            );
            assert!(
                self.pending.contains(result)
                    || self
                        .ledger
                        .published
                        .lock()
                        .expect("ledger")
                        .contains(result),
                "node {node} used the unpublished result of child {child}"
            );
        }
        // The segment that would hold this node is full: it goes out first.
        if self.pending.len() == self.segment_nodes {
            self.publish_pending();
        }
        let result = RecordIdentifier {
            segment: RESULT,
            record_number: self.ledger.next_result.fetch_add(1, Ordering::Relaxed),
        };
        self.ledger
            .node_of_result
            .lock()
            .expect("ledger")
            .insert(result, node);
        *self
            .ledger
            .finishes
            .lock()
            .expect("ledger")
            .entry(node)
            .or_default() += 1;
        self.pending.push(result);
        Ok(result)
    }

    fn publication_epoch(&self) -> u64 {
        self.epoch
    }

    fn publish(&mut self) -> Result<()> {
        self.publish_pending();
        Ok(())
    }
}

fn visitors<'graph>(
    graph: &'graph [Vec<usize>],
    ledger: &'graph Ledger,
    workers: usize,
) -> Vec<GraphVisitor<'graph>> {
    (0..workers)
        .map(|_| GraphVisitor {
            graph,
            ledger,
            segment_nodes: 50,
            pending: Vec::new(),
            epoch: 0,
            fails_at: None,
            panics_at: None,
        })
        .collect()
}

/// Node `n` draws its children from `0..n`, so the last node is a root and
/// the graph is acyclic with heavy sharing.
fn random_graph(seed: u64, nodes: usize) -> Vec<Vec<usize>> {
    let mut state = seed | 1;
    let mut below = |bound: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % bound as u64) as usize
    };
    let mut graph: Vec<Vec<usize>> = (0..nodes)
        .map(|node| match node {
            0 => Vec::new(),
            // Near neighbours make it deep, far ones make it shared.
            _ => (0..below(5))
                .map(|_| {
                    if below(2) == 0 {
                        node - 1 - below(node.min(8))
                    } else {
                        below(node)
                    }
                })
                .collect(),
        })
        .collect();
    let last = nodes - 1;
    graph[last] = (0..last).step_by(7).collect();
    graph
}

fn reachable(graph: &[Vec<usize>], root: usize) -> HashSet<usize> {
    let mut seen = HashSet::new();
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        if seen.insert(node) {
            pending.extend(&graph[node]);
        }
    }
    seen
}

fn assert_walks_completely(graph: &[Vec<usize>], workers: usize) {
    let root = graph.len() - 1;
    let ledger = Ledger::default();
    let outcome = walk(
        visitors(graph, &ledger, workers),
        visit(root),
        &mut DiscardedProgress,
    )
    .expect("walk");
    let expected = reachable(graph, root);
    let WalkOutcome::Completed {
        root: result,
        nodes,
    } = outcome
    else {
        panic!("an acyclic graph completes");
    };
    assert_eq!(nodes, expected.len() as u64);
    assert_eq!(
        ledger.node_of_result.lock().expect("ledger")[&result],
        root,
        "the outcome names the root's own result"
    );
    let finishes = ledger.finishes.lock().expect("ledger");
    assert_eq!(finishes.keys().copied().collect::<HashSet<_>>(), expected);
    assert!(finishes.values().all(|&count| count == 1), "finished once");
    let checks = ledger.checks.lock().expect("ledger");
    assert_eq!(*checks, *finishes, "checked once, even after a wait");
    assert_eq!(
        ledger.published.lock().expect("ledger").len(),
        expected.len(),
        "nothing stays unpublished"
    );
}

#[test]
fn every_node_of_a_shared_graph_finishes_once_after_its_children() {
    for seed in 1..=60 {
        for workers in [1, 2, 3, 8] {
            assert_walks_completely(&random_graph(seed, 3_000), workers);
        }
    }
}

#[test]
fn small_wide_and_single_node_graphs_complete() {
    assert_walks_completely(&[Vec::new()], 8);
    let mut wide: Vec<Vec<usize>> = vec![Vec::new(); 20_000];
    wide.push((0..20_000).collect());
    assert_walks_completely(&wide, 8);
}

/// A chain is as deep as the graph is large. Neither walking it nor
/// releasing its suspended nodes may recurse along it.
#[test]
fn a_very_deep_chain_completes_without_recursion() {
    let chain: Vec<Vec<usize>> = (0..200_000)
        .map(|node: usize| match node {
            0 => Vec::new(),
            _ => vec![node - 1, node / 2],
        })
        .collect();
    assert_walks_completely(&chain, 4);
}

#[test]
fn a_cycle_ends_the_walk_instead_of_hanging_it() {
    for workers in [1, 2, 8] {
        for (node, back) in [(0, 0), (0, 2_999), (10, 1_500)] {
            let mut graph = random_graph(9, 3_000);
            graph[1_500].push(1_499);
            for (next, children) in graph.iter_mut().enumerate().take(1_500).skip(11) {
                children.push(next - 1);
            }
            graph[2_999].push(1_500);
            graph[node].push(back);
            let ledger = Ledger::default();
            let outcome = walk(
                visitors(&graph, &ledger, workers),
                visit(2_999),
                &mut DiscardedProgress,
            );
            assert_eq!(outcome.expect("no error"), WalkOutcome::Cyclic);
        }
    }
}

/// The suspended nodes behind a deep cycle are dropped, not finished.
#[test]
fn a_deep_cycle_releases_its_suspended_nodes_without_recursion() {
    let mut chain: Vec<Vec<usize>> = (0..200_000)
        .map(|node: usize| node.checked_sub(1).into_iter().collect())
        .collect();
    chain[0].push(199_999);
    let ledger = Ledger::default();
    let outcome = walk(
        visitors(&chain, &ledger, 4),
        visit(199_999),
        &mut DiscardedProgress,
    );
    assert_eq!(outcome.expect("no error"), WalkOutcome::Cyclic);
}

#[test]
fn a_failure_in_any_worker_ends_the_walk_with_its_error() {
    let graph = random_graph(5, 3_000);
    for workers in [1, 2, 8] {
        let ledger = Ledger::default();
        let mut visitors = visitors(&graph, &ledger, workers);
        for visitor in &mut visitors {
            visitor.fails_at = Some(0);
        }
        let error = walk(visitors, visit(2_999), &mut DiscardedProgress).expect_err("fails");
        assert!(error.to_string().contains("node 0 is defective"), "{error}");
        assert!(!ledger.finishes.lock().expect("ledger").contains_key(&2_999));
    }
}

#[test]
fn a_panic_in_any_worker_reaches_the_caller() {
    let graph = random_graph(5, 3_000);
    for workers in [1, 2, 8] {
        let panicked = std::panic::catch_unwind(|| {
            let ledger = Ledger::default();
            let mut visitors = visitors(&graph, &ledger, workers);
            for visitor in &mut visitors {
                visitor.panics_at = Some(0);
            }
            let _ = walk(visitors, visit(2_999), &mut DiscardedProgress);
        });
        assert!(panicked.is_err());
    }
}

/// A process limit can refuse some or all of the threads a walk asks for.
#[test]
fn a_walk_completes_with_the_threads_that_start() {
    // More address space than any system grants one stack.
    let refused_stack = (usize::MAX >> 3) & !0xFFFF;
    let graph = random_graph(7, 3_000);
    for starts in [0, 1, 3] {
        let ledger = Ledger::default();
        let outcome = walk_on_threads(
            visitors(&graph, &ledger, 8),
            visit(2_999),
            &mut DiscardedProgress,
            |index| {
                let thread = std::thread::Builder::new();
                if index < starts {
                    thread
                } else {
                    thread.stack_size(refused_stack)
                }
            },
        );
        let WalkOutcome::Completed { nodes, .. } = outcome.expect("walk") else {
            panic!("an acyclic graph completes");
        };
        assert_eq!(nodes, reachable(&graph, 2_999).len() as u64);
    }
}

/// Counts what the caller sees, which must never run backwards.
#[derive(Default)]
struct RecordedCounts(Vec<u64>);

impl ProgressObserver for RecordedCounts {
    fn step_began(&mut self, _step: &crate::progress::Step<'_>) {}

    fn step_ended(&mut self) {}

    fn step_advanced(&mut self, completed: u64) {
        self.0.push(completed);
    }
}

#[test]
fn progress_never_decreases_and_ends_at_the_exact_count() {
    let graph = random_graph(3, 20_000);
    let ledger = Ledger::default();
    let mut counts = RecordedCounts::default();
    walk(visitors(&graph, &ledger, 8), visit(19_999), &mut counts).expect("walk");
    assert!(counts.0.is_sorted());
    assert_eq!(
        counts.0.last().copied(),
        Some(reachable(&graph, 19_999).len() as u64)
    );
}

/// An edge that knows how many of its kind exist.
struct CountedEdge<'counts>(&'counts EdgeCounts);

#[derive(Default)]
struct EdgeCounts {
    live: AtomicUsize,
    peak: AtomicUsize,
}

impl EdgeCounts {
    fn edge(&self) -> CountedEdge<'_> {
        let live = self.live.fetch_add(1, Ordering::Relaxed) + 1;
        self.peak.fetch_max(live, Ordering::Relaxed);
        CountedEdge(self)
    }
}

impl Drop for CountedEdge<'_> {
    fn drop(&mut self) {
        self.0.live.fetch_sub(1, Ordering::Relaxed);
    }
}

/// The nodes of a store whose many parents share one wide child map, one
/// child of which is a deep chain.
const PARENTS: usize = 2_000;
const SHARED_WIDTH: usize = 500;
const CHAIN: usize = 2_000;
const FIRST_PARENT: usize = CHAIN + SHARED_WIDTH;

/// Stops at the end of the chain until other workers have met it from many
/// parents, so those parents all wait at once in every run.
struct WideMapVisitor<'counts> {
    edges: &'counts EdgeCounts,
    parents_met: &'counts AtomicUsize,
    /// Nodes this visitor finished.
    nodes: usize,
}

impl<'counts> WalkVisitor for WideMapVisitor<'counts> {
    type Place = ();
    type Edge = CountedEdge<'counts>;

    fn memo_scope(&self, _visit: &Visit<()>) -> MemoScope {
        MemoScope::SHARED
    }

    fn children(&mut self, visit: &Visit<()>) -> Result<ChildVisits<(), Self::Edge>> {
        let node = visit.record.record_number as usize;
        let children: Vec<usize> = match node {
            0 => {
                let deadline = Instant::now() + Duration::from_secs(60);
                while self.parents_met.load(Ordering::Relaxed) < PARENTS / 4 {
                    assert!(Instant::now() < deadline, "no other worker received work");
                    std::thread::sleep(Duration::from_millis(1));
                }
                Vec::new()
            }
            1..CHAIN => {
                // A worker hands work over only while it walks, and only to a
                // thread that already waits. Threads can start late, so the
                // chain is walked slowly until a second parent is met.
                if self.parents_met.load(Ordering::Relaxed) < 2 {
                    std::thread::sleep(Duration::from_millis(30));
                }
                vec![node - 1]
            }
            CHAIN..FIRST_PARENT => Vec::new(),
            _ if node < FIRST_PARENT + PARENTS => {
                self.parents_met.fetch_add(1, Ordering::Relaxed);
                (CHAIN - 1..FIRST_PARENT).rev().collect()
            }
            _ => (FIRST_PARENT..FIRST_PARENT + PARENTS).collect(),
        };
        Ok(children
            .into_iter()
            .map(|child| (self.edges.edge(), super::tests::visit(child)))
            .collect())
    }

    fn finish(
        &mut self,
        visit: &Visit<()>,
        children: Vec<(Self::Edge, RecordIdentifier)>,
    ) -> Result<RecordIdentifier> {
        assert!(children.len() <= PARENTS);
        self.nodes += 1;
        Ok(visit.record)
    }

    fn publication_epoch(&self) -> u64 {
        self.nodes as u64
    }

    fn publish(&mut self) -> Result<()> {
        Ok(())
    }
}

/// Hundreds of nodes wait for the chain, each as wide as the shared map. What
/// they occupy must not be their number times that width.
#[test]
fn waiting_nodes_do_not_keep_their_children_and_idle_workers_receive_work() {
    const WORKERS: usize = 4;
    let edges = EdgeCounts::default();
    let parents_met = AtomicUsize::new(0);
    let visitors = (0..WORKERS)
        .map(|_| WideMapVisitor {
            edges: &edges,
            parents_met: &parents_met,
            nodes: 0,
        })
        .collect();
    let outcome = walk(
        visitors,
        visit(FIRST_PARENT + PARENTS),
        &mut DiscardedProgress,
    );
    let WalkOutcome::Completed { nodes, .. } = outcome.expect("walk") else {
        panic!("an acyclic graph completes");
    };
    assert_eq!(nodes as usize, FIRST_PARENT + PARENTS + 1);
    assert_eq!(edges.live.load(Ordering::Relaxed), 0);
    // The root, the chain, and one shared map for each worker's own path.
    let own_paths = PARENTS + CHAIN + WORKERS * 2 * (SHARED_WIDTH + 1);
    let peak = edges.peak.load(Ordering::Relaxed);
    assert!(peak <= own_paths, "{peak} children were kept at once");
}
