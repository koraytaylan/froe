//! The reindex branch's writer (§6.6 of `docs/analysis/write-index-lifecycle.md`).
//!
//! `removeIndexState` took `:data` away, and `DefaultIndexWriter` with
//! `reindex` set calls `addDocument` for each document the traversal makes:
//! one `IndexWriter` session over an empty directory, under Oak's
//! `LuceneIndexWriterConfig`. Its 16 MiB RAM buffer flushes a segment each
//! time it fills, and the merge policy may merge them, so the walk of plan
//! 0010 feeds the same writer session the incremental path replays — one
//! writer, Lucene's flush points, the descriptors' clock readings drawn as
//! generated values — rather than plan 0010's single segment.

use std::path::{Path, PathBuf};

use crate::content::node::NodeState;
use crate::external_sort::{RunLocation, SortBudget};
use crate::index::definition::IndexDefinition;
use crate::index::lucene::documents::binaries::BinaryTextPolicy;
use crate::index::lucene::documents::document_maker::inversion_failure;
use crate::index::lucene::documents::rules::IndexingRules;
use crate::index::lucene::incremental::{
    SessionFeed, SessionOutcome, SessionPlaces, WriterCall, WriterSettings,
};
use crate::index::lucene::writer::first_inversion_failure;
use crate::progress::DiscardedProgress;
use crate::writer::content_edit::model::ContentPath;
use crate::writer::content_edit::problem::EditResult;
use crate::writer::index::lucene_reindex::{
    LuceneRebuild, LuceneRebuildSubject, WalkedDocuments, walk_documents,
};
use crate::writer::index::property_collector::index_error_to_store_error;
use crate::writer::record_writer::SegmentSink;

use super::fulltext::{SORT_BUDGET_BYTES, sync_lucene_failure};
use super::fulltext_incremental::{merge_policy_of, with_clock_readings};
use super::lifecycle::Judgement;
use super::suggest_maintenance::{self, DiskFiles};
use super::{Cycle, NewWriter};

/// A reindex written: what plan 0010's bookkeeping reads, and the
/// directory its files are in, which the suggester's build reads next.
pub(super) struct Reindexed {
    pub(super) built: LuceneRebuild,
    pub(super) directory: PathBuf,
}

/// Feeds every document `subject` makes into one writer session over an
/// empty directory under `work`, and writes the files it commits as the
/// new `:data`.
pub(super) fn reindex<Sink: SegmentSink>(
    cycle: &mut Cycle<'_, '_>,
    new_writer: &mut NewWriter<'_, Sink>,
    judgement: &Judgement<'_>,
    (state_root, definition, rules, policy): (
        &NodeState<'_>,
        &IndexDefinition,
        &IndexingRules,
        &BinaryTextPolicy,
    ),
    work: &Path,
) -> EditResult<Reindexed> {
    // The walk reads the state, the definition, its rules and the policy;
    // the writer's places are the session's own.
    let runs = RunLocation::new(work.join("runs"), "sync-lucene");
    let budget = SortBudget::of_bytes(SORT_BUDGET_BYTES);
    let subject = &LuceneRebuildSubject {
        state_root,
        definition,
        rules,
        policy,
        segment_directory: &work.join("segment"),
        runs: &runs,
        budget: &budget,
    };
    let index_path = judgement.index_path.as_str();
    let path = ContentPath::parse(index_path).unwrap_or_else(|_| ContentPath::root());
    let merge_policy = merge_policy_of(&judgement.node, index_path)?;
    let (walked, outcome, directory) = with_clock_readings(
        cycle.values,
        (&path, ":data/timestamp"),
        |timestamps, attempt| {
            let settings = WriterSettings {
                codec: subject.rules.codec.segment_codec(),
                merge_policy,
                timestamps: timestamps.to_vec(),
                near_real_time: false,
            };
            session(subject, &settings, work, attempt)
                .map_err(|error| sync_lucene_failure(index_path, error))
        },
        |(_, outcome, _)| outcome.readings.clone(),
    )?;
    let files = suggest_maintenance::DirectoryFiles {
        written: &outcome.written,
        removed: &outcome.removed,
        close_order: &outcome.close_order,
    };
    let at = format!(
        "{index_path}/{}",
        crate::index::lucene::INDEX_DATA_CHILD_NAME
    );
    let data_record =
        suggest_maintenance::write_directory(cycle, new_writer, &at, None, definition, &files)?;
    let mut segment_bytes = 0;
    for file in outcome.written.values() {
        segment_bytes += std::fs::metadata(file).map_err(crate::Error::from)?.len();
    }
    Ok(Reindexed {
        built: LuceneRebuild {
            data_record,
            // Live documents: one Lucene numbered and dropped is not
            // counted.
            documents: walked
                .documents
                .saturating_sub(outcome.failed_updates as u64),
            nodes_visited: walked.nodes_visited,
            files: outcome.written.keys().cloned().collect(),
            segment_bytes,
            facet_dimensions: walked.facet_dimensions,
            // The batch reports its data-store writes itself.
            uploads: Vec::new(),
        },
        directory,
    })
}

/// One attempt: the walk, each document into the session as it is made.
fn session(
    subject: &LuceneRebuildSubject<'_>,
    settings: &WriterSettings,
    work: &Path,
    attempt: usize,
) -> crate::Result<(WalkedDocuments, SessionOutcome, PathBuf)> {
    let scratch = work.join(format!("reindex-{attempt}"));
    let runs_path = work.join(format!("reindex-runs-{attempt}"));
    std::fs::create_dir_all(&runs_path)?;
    let runs = RunLocation::new(&runs_path, "sync-lucene");
    let budget = SortBudget::of_bytes(SORT_BUDGET_BYTES);
    let nothing = DiskFiles {
        directory: &work.join("no-previous"),
    };
    let mut feed = SessionFeed::open(
        SessionPlaces {
            files: &nothing,
            listing: &[],
            scratch: &scratch,
            runs: &runs,
            budget: &budget,
        },
        settings,
    )?;
    // In the commit: Oak's `IndexUpdate` reindex, whose editor adds each
    // document as it leaves the node.
    let order = crate::writer::index::lucene_reindex::DocumentOrder::CommitEditor;
    let walked = walk_documents(subject, &mut DiscardedProgress, order, |path, document| {
        // An `IllegalArgumentException` leaves the document deleted, as
        // the session does; any other exception fails the commit.
        if let Some(failure) = first_inversion_failure(&document)
            && let Some(error) = inversion_failure(path, &failure)
        {
            return Err(index_error_to_store_error(error));
        }
        feed.call(&WriterCall::Add {
            path: path.to_owned(),
            document,
        })
    })?;
    let outcome = feed.close()?;
    Ok((walked, outcome, scratch))
}
