//! The deep copy of a maintenance run, shared among threads.
//!
//! Oak's `ParallelCompactor` changes where records are placed and never what
//! they say (`write-compaction.md` §3.3), and so does this. Each worker has
//! its own [`RecordWriter`], so workers never share a segment; what they
//! share is the sink, which takes one finished segment at a time, and the
//! exact memo of [`crate::graph_walk`], which copies every distinct node
//! once, or once for each position whose omissions change it. They also share
//! the memos of values and templates they wrote ([`SharedRecords`]).
//!
//! The sink's contract is that a segment is written after every segment it
//! references. A worker therefore reveals a rewritten node to the others
//! only once the segment holding it has reached the sink, and a value or
//! template likewise. Everything a worker's own segment names is then either
//! in the sink already or in that same segment.

use std::collections::{BTreeSet, HashSet};

use super::walk::{NodeRewriter, REWRITTEN_VALUE_BUDGET_BYTES, RewrittenValues};
use super::{
    BulkBlockSharing, Error, NodeState, ProgressObserver, RecordIdentifier, RecordWriter, Result,
    SegmentSink, SubtreeOmissions, deep_copy_super_root_omitting_subtrees,
};
use crate::content::walk_provider::WalkProvider;
use crate::graph_walk::{MemoScope, Visit, WalkOutcome, WalkVisitor, walk};
use crate::writer::record_writer::{
    RecordReuse, SharedRecords, TEMPLATE_DEDUP_BUDGET_BYTES, VALUE_DEDUP_BUDGET_BYTES,
};
use crate::writer::segment_builder::GarbageCollectionGeneration;
use crate::writer::store_writer::{StoreSink, WritableRepository};

/// What a maintenance run's copy leaves behind.
#[derive(Clone, Copy)]
pub(crate) struct CopyOmissions<'omissions> {
    /// Checkpoints the run retires, by name.
    pub(crate) checkpoints: &'omissions BTreeSet<String>,
    /// Subtrees the run purges outside checkpoint snapshots.
    pub(crate) subtrees: &'omissions SubtreeOmissions<'omissions>,
}

/// Copies a super-root into `generation` of the same store with `workers`
/// threads, and flushes every segment it wrote. One worker is exactly
/// [`deep_copy_super_root_omitting_subtrees`].
pub(crate) fn deep_copy_within_store(
    store: &WritableRepository,
    generation: GarbageCollectionGeneration,
    super_root: RecordIdentifier,
    omissions: CopyOmissions<'_>,
    workers: usize,
    observer: &mut dyn ProgressObserver,
) -> Result<(RecordIdentifier, u64)> {
    if workers <= 1 {
        let mut writer = store.record_writer_with_identifier(generation, "c");
        let copied = deep_copy_super_root_omitting_subtrees(
            store,
            &mut writer,
            super_root,
            omissions.checkpoints,
            omissions.subtrees,
            BulkBlockSharing::WithinOneStore,
            observer,
        )?;
        writer.finish()?;
        return Ok(copied);
    }
    let visitors = copy_visitors(store, generation, omissions, workers);
    let root = Visit {
        record: super_root,
        place: CopyPlace::SuperRoot,
    };
    match walk(visitors, root, observer)? {
        WalkOutcome::Completed { root, nodes } => Ok((root, nodes)),
        WalkOutcome::Cyclic => {
            // The serial verifier names the record that closes the cycle.
            crate::tooling::verify_node_tree(store, super_root)?;
            Err(Error::InvalidFormat {
                details: format!("the copy of {super_root} could not finish every node it reached"),
            })
        }
    }
}

/// One visitor per worker, each with its own segment writer.
pub(super) fn copy_visitors<'store>(
    store: &'store WritableRepository,
    generation: GarbageCollectionGeneration,
    omissions: CopyOmissions<'store>,
    workers: usize,
) -> Vec<CopyVisitor<'store, StoreSink<'store>>> {
    // One memo of each kind for all workers, with the budget of a serial copy:
    // neither the size of the copy nor its memory may grow with the threads.
    let values = SharedRecords::new(VALUE_DEDUP_BUDGET_BYTES);
    let templates = SharedRecords::new(TEMPLATE_DEDUP_BUDGET_BYTES);
    let rewritten_values = SharedRecords::new(REWRITTEN_VALUE_BUDGET_BYTES);
    (0..workers)
        .map(|worker| {
            // Oak's pooled writers are named the same way
            // (`write-segment-buffer.md` §7, `getWriterId`).
            let mut writer =
                store.record_writer_with_identifier(generation, &format!("c.{worker:04}"));
            writer.value_cache = RecordReuse::shared(&values);
            writer.template_cache = RecordReuse::shared(&templates);
            CopyVisitor {
                source: WalkProvider::new(store),
                writer,
                rewritten_values: RecordReuse::shared(&rewritten_values),
                omissions,
            }
        })
        .collect()
}

/// Where the copy met a node, as far as omissions depend on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CopyPlace {
    SuperRoot,
    /// The super-root's own `checkpoints` child, whose children are filtered.
    CheckpointsContainer,
    /// Inside a checkpoint snapshot, which keeps everything it froze.
    WithinCheckpoint,
    Content,
}

impl CopyPlace {
    fn of_child(self, name: &str) -> Self {
        match self {
            Self::SuperRoot if name == "checkpoints" => Self::CheckpointsContainer,
            Self::SuperRoot | Self::Content => Self::Content,
            Self::CheckpointsContainer | Self::WithinCheckpoint => Self::WithinCheckpoint,
        }
    }
}

const HEAD_SCOPE: MemoScope = MemoScope(1);
const CHECKPOINT_SCOPE: MemoScope = MemoScope(2);
/// The filtered container is no other node's copy, even if one shares its
/// record.
const FILTERED_CONTAINER_SCOPE: MemoScope = MemoScope(3);

pub(super) struct CopyVisitor<'store, Sink: SegmentSink> {
    source: WalkProvider<'store>,
    writer: RecordWriter<Sink>,
    rewritten_values: RewrittenValues,
    omissions: CopyOmissions<'store>,
}

impl<Sink: SegmentSink> CopyVisitor<'_, Sink> {
    fn omits(&self, place: CopyPlace, name: &str, child: RecordIdentifier) -> bool {
        let purged: &HashSet<RecordIdentifier> = self.omissions.subtrees.omitted_subtree_records;
        match place {
            CopyPlace::CheckpointsContainer => self.omissions.checkpoints.contains(name),
            CopyPlace::WithinCheckpoint => false,
            CopyPlace::SuperRoot => name != "checkpoints" && purged.contains(&child),
            CopyPlace::Content => purged.contains(&child),
        }
    }
}

impl<Sink: SegmentSink> WalkVisitor for CopyVisitor<'_, Sink> {
    type Place = CopyPlace;
    type Edge = String;

    fn memo_scope(&self, visit: &Visit<CopyPlace>) -> MemoScope {
        let filtered = !self.omissions.checkpoints.is_empty();
        if visit.place == CopyPlace::CheckpointsContainer && filtered {
            return FILTERED_CONTAINER_SCOPE;
        }
        if !self
            .omissions
            .subtrees
            .context_dependent_records
            .contains(&visit.record)
        {
            return MemoScope::SHARED;
        }
        match visit.place {
            CopyPlace::SuperRoot | CopyPlace::Content => HEAD_SCOPE,
            CopyPlace::CheckpointsContainer | CopyPlace::WithinCheckpoint => CHECKPOINT_SCOPE,
        }
    }

    fn children(&mut self, visit: &Visit<CopyPlace>) -> Result<Vec<(String, Visit<CopyPlace>)>> {
        let children = NodeState::new(&self.source, visit.record).child_node_entries()?;
        Ok(children
            .into_iter()
            .map(|(name, child)| (name, child.record_identifier()))
            .filter(|(name, record)| !self.omits(visit.place, name, *record))
            .map(|(name, record)| {
                let place = visit.place.of_child(&name);
                (name, Visit { record, place })
            })
            .collect())
    }

    fn finish(
        &mut self,
        visit: &Visit<CopyPlace>,
        children: Vec<(String, RecordIdentifier)>,
    ) -> Result<RecordIdentifier> {
        NodeRewriter {
            source: &self.source,
            writer: &mut self.writer,
            bulk_sharing: BulkBlockSharing::WithinOneStore,
            rewritten_values: &mut self.rewritten_values,
        }
        .rewrite_node(visit.record, children)
    }

    /// Advances with every segment that reaches the sink. A node's record is
    /// the last one its rewrite allocates, so when the count has moved, every
    /// node finished before lies in a segment the sink has.
    fn publication_epoch(&self) -> u64 {
        u64::from(self.writer.segment_sequence)
    }

    fn publish(&mut self) -> Result<()> {
        self.writer.flush_current_segment()
    }
}
