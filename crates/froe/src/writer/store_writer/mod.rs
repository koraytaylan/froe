//! The writable repository: Oak's read-write file store lifecycle.
//!
//! Opening takes the exclusive repository lock first (a documented,
//! strictly-safer deviation from Java, which creates `journal.log`
//! before locking — a contended open here leaves no trace), then opens
//! the journal handle, then the
//! manifest check-and-update (always rewriting `store.version=2`), then
//! archive initialization with *destructive* generation selection — the
//! newest valid generation letter of each archive number wins and stale
//! letters are deleted; archives without any valid index are backed up
//! to `.bak` names and regenerated from a raw scan — and finally journal
//! binding, bootstrapping the initial `{ "root": {} }` node into a fresh
//! store.
//!
//! Durability follows Oak's contract exactly: segment bytes are appended
//! and fsynced *before* the journal line referencing them is appended
//! and fdatasynced, and a journal line is written only when the head
//! actually moved.
//!
//! Segments written during the session are kept in memory (shared
//! buffers) so reads resolve them immediately; on disk they live in the
//! archives this writer produces.
//!
//! Every test lives with the stage it exercises, including the ones that
//! drive a whole session: a claim about what a sweep publishes belongs
//! beside the sweep even when it is made through `WritableRepository`.

#[cfg(test)]
mod test_support;

mod archive_certificate;
mod archive_numbering;
mod cleanup_apply;
mod file_identity;
mod providers;
mod reclaim;
mod recovery;
mod repair;
mod repository;
mod session;
mod startup;
mod sweep;
mod sweep_plan;

pub(crate) use self::archive_certificate::{
    certify_active_archive, certify_active_archives_with_progress,
};
pub(crate) use self::archive_numbering::next_cleanup_archive_number;
pub(crate) use self::cleanup_apply::apply_standalone_segment_cleanup;
pub(crate) use self::file_identity::{
    archive_file_bytes, preserve_file_metadata, sync_directory_strict,
};
pub use self::reclaim::ArchiveRewritePolicy;
pub(crate) use self::reclaim::{ReclaimRule, predict_post_compaction_reclamation};
#[cfg(unix)]
pub(crate) use self::repair::repair_target_names;
pub(crate) use self::repair::{
    AuthorizeVersionTwoWrite, repair_indexless_archive_numbers, survey_indexless_archive_numbers,
    unrepairable_archives_refusal,
};
pub(in crate::writer) use self::repository::require_node;
pub use self::repository::{StoreSink, WritableRepository};
pub(crate) use self::startup::{RepairedArchive, reject_duplicate_archive_generations};
pub(crate) use self::sweep::is_reclaimable;
pub(crate) use self::sweep_plan::{
    GenerationReclaimRequest, PlannedArchiveSweep, RETAINED_GENERATIONS, SegmentSweepOutcome,
    StandaloneSegmentCompactionOutcome, StandaloneSegmentCompactionPlan,
    measure_unvetoed_reclamation, plan_reclaimed_totals, plan_standalone_segment_cleanup,
    planned_unavailable_segments,
};

/// A prepared writer can fail on either side of the journal append during
/// close. Only a successful close establishes that the new head committed.
/// Keep errors on an unchanged head free of publication claims.
pub(in crate::writer) fn verify_publication(
    closed: crate::Result<()>,
    head_before: crate::RecordIdentifier,
    head_after: crate::RecordIdentifier,
    verify: impl FnOnce() -> crate::Result<()>,
) -> crate::Result<()> {
    if head_before == head_after {
        closed?;
        return verify();
    }
    closed.map_err(|source| crate::Error::PublicationUncertain {
        head_before,
        candidate: head_after,
        source: Box::new(source),
    })?;
    verify().map_err(|source| crate::Error::CommittedButVerificationFailed {
        head_before,
        head_after,
        source: Box::new(source),
    })
}
