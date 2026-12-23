//! Consistency checking: finding each path's newest traversable revision.
//!
//! `check` follows Oak's `ConsistencyChecker`: the checkpoint set is read
//! from the current head, then the journal is walked newest first. Each
//! requested path — under the head's content root and under every
//! checkpoint's root snapshot — is pinned to the first (newest) revision
//! where its whole subtree reads without a missing segment or malformed
//! record, and is never re-checked. The check as a whole succeeds when
//! *any* path found a good revision (Java's default, fail-fast off).
//!
//! Paths checked at one revision share one `PackedRecordSet` of completed
//! subtrees, so a checkpoint that shares the live root is not walked twice.
//! The set is dropped between journal revisions: keeping it would accumulate
//! historical nodes toward the size of the store.

use std::collections::HashSet;

use crate::content::node::NodeState;
use crate::content::provider::SegmentProvider;
use crate::error::{Error, Result};
use crate::journal::{HeadSelection, JournalEntry, JournalReader, JournalTipSelection};
use crate::packed_records::PackedRecordSet;
use crate::progress::{DiscardedProgress, ProgressObserver, Step, StrideCounter, WorkUnit};
use crate::segment::record::RecordIdentifier;
use crate::store::{ArchiveSet, open_regular_archives_no_follow_with_progress};

#[cfg(test)]
mod checkpoint_tests;
mod path;
mod shared;
mod subtree;
#[cfg(test)]
mod test_support;

pub(crate) use path::*;
pub(crate) use shared::verify_node_tree_shared;
pub use subtree::*;

/// One checked path's verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathVerdict {
    /// The content path (relative to the head's content root or the
    /// checkpoint's root snapshot).
    pub path: String,
    /// The newest revision at which the path verified, when one exists.
    pub latest_good_revision: Option<String>,
    /// The journal timestamp of that revision, when one exists.
    pub latest_good_timestamp_milliseconds: Option<i64>,
    /// The failure at the newest examined revision, for diagnostics;
    /// `None` when the path verified at the newest revision it was
    /// checked at.
    pub newest_failure: Option<String>,
}

/// The overall consistency report, mirroring Oak's check output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsistencyReport {
    /// How many journal revisions were examined.
    pub checked_revisions: usize,
    /// Attempted entries with an invalid revision or a missing head segment.
    pub skipped_revisions: usize,
    /// The checkpoint names read from the current head, in stored order.
    pub checkpoints: Vec<String>,
    /// Per requested path: the verdict against the head content tree.
    pub head_paths: Vec<PathVerdict>,
    /// Per checkpoint, per requested path: the verdict against that
    /// checkpoint's root snapshot.
    pub checkpoint_paths: Vec<(String, Vec<PathVerdict>)>,
    /// Oak's overall revision, where the last outstanding path verified.
    /// Use [`Self::jointly_verified_revision`] for a revision at which
    /// every path was checked successfully.
    pub overall_revision: Option<String>,
}

impl ConsistencyReport {
    /// Java's exit-code predicate with fail-fast off: the check succeeds
    /// when *any* head or checkpoint path found a good revision.
    #[must_use]
    pub fn has_good_revision(&self) -> bool {
        self.path_verdicts()
            .any(|verdict| verdict.latest_good_revision.is_some())
    }

    /// The newest revision verified for every head and checkpoint path
    /// together, if all paths pinned to the same revision.
    #[must_use]
    pub fn jointly_verified_revision(&self) -> Option<&str> {
        let mut verdicts = self.path_verdicts();
        let revision = verdicts.next()?.latest_good_revision.as_deref()?;
        verdicts
            .all(|verdict| verdict.latest_good_revision.as_deref() == Some(revision))
            .then_some(revision)
    }

    fn path_verdicts(&self) -> impl Iterator<Item = &PathVerdict> {
        self.head_paths.iter().chain(
            self.checkpoint_paths
                .iter()
                .flat_map(|(_, verdicts)| verdicts.iter()),
        )
    }
}

/// Where a checked path is rooted.
pub(crate) enum PathRoot {
    /// The head content tree (the super-root's `root` child).
    Head,
    /// A checkpoint's root snapshot
    /// (`checkpoints/<name>/root` under the super-root).
    Checkpoint(String),
}

/// One path still being checked, with its resolution root.
pub(crate) struct PathToCheck {
    pub(crate) root: PathRoot,
    pub(crate) path: String,
    pub(crate) verdict: PathVerdict,
    /// Sub-paths (relative to the resolved path node) found corrupt at
    /// newer revisions. Java re-probes these *first* at every older
    /// revision: each must exist and pass a shallow check before the
    /// full traversal runs, so a revision predating a later-corrupted
    /// node can never be reported good for this path.
    pub(crate) corrupt_paths: Vec<String>,
}

/// How thoroughly a consistency check verifies inline binary values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryCheck {
    /// Resolve each binary value's record without reading its blocks.
    RecordsOnly,
    /// Read every block of every inline binary value, like Java's `--bin`.
    EveryBlock,
}

/// Checks the store at `directory`, verifying the given content paths at
/// each journal revision (newest first) against the head and against
/// every checkpoint of the current head. `binary_check` decides whether
/// inline binary values are read in full or only resolved. At most
/// `revision_limit` journal entries are examined, including skipped heads.
/// Zero means unlimited.
pub fn check_consistency(
    directory: &std::path::Path,
    filter_paths: &[String],
    binary_check: BinaryCheck,
    revision_limit: usize,
) -> Result<ConsistencyReport> {
    check_consistency_with_progress(
        directory,
        filter_paths,
        binary_check,
        revision_limit,
        &mut DiscardedProgress,
    )
}

/// Checks exactly like [`check_consistency`], reporting the archive scan
/// and the revision walk to `observer`.
pub fn check_consistency_with_progress(
    directory: &std::path::Path,
    filter_paths: &[String],
    binary_check: BinaryCheck,
    revision_limit: usize,
    observer: &mut dyn ProgressObserver,
) -> Result<ConsistencyReport> {
    check_consistency_with_selection(
        directory,
        filter_paths,
        binary_check,
        revision_limit,
        observer,
    )
    .map(|(report, _)| report)
}

/// Also return the selection made within the requested revision window.
/// A torn suffix is reported separately and consumes no revision slot.
pub fn check_consistency_with_selection(
    directory: &std::path::Path,
    filter_paths: &[String],
    binary_check: BinaryCheck,
    revision_limit: usize,
    observer: &mut dyn ProgressObserver,
) -> Result<(ConsistencyReport, HeadSelection)> {
    check_consistency_with_tip(
        directory,
        filter_paths,
        binary_check,
        revision_limit,
        observer,
    )
    .map(|(report, tip)| (report, tip.selection))
}

/// Checks as [`check_consistency_with_selection`] does, also reporting
/// whether the newest journal line is complete in the pinned snapshot.
pub fn check_consistency_with_tip(
    directory: &std::path::Path,
    filter_paths: &[String],
    binary_check: BinaryCheck,
    revision_limit: usize,
    observer: &mut dyn ProgressObserver,
) -> Result<(ConsistencyReport, JournalTipSelection)> {
    check_consistency_with_data_store(
        directory,
        filter_paths,
        binary_check,
        revision_limit,
        None,
        observer,
    )
}

/// Like [`check_consistency_with_tip`], additionally reading external
/// binary content from the supplied `FileDataStore`. SHA-256 records must
/// match their names. Legacy records are checked for readability and length.
/// On Unix, a bounded cache reuses successful reads within this call when
/// the reopened file's identity, length and timestamps match. Each reference
/// must still declare the correct length if it supplies one.
pub fn check_consistency_with_data_store(
    directory: &std::path::Path,
    filter_paths: &[String],
    binary_check: BinaryCheck,
    revision_limit: usize,
    data_store: Option<&std::path::Path>,
    observer: &mut dyn ProgressObserver,
) -> Result<(ConsistencyReport, JournalTipSelection)> {
    use crate::writer::content_edit::{DataStore, DataStoreOptions};
    let store = data_store
        .map(|path| {
            DataStore::open(&DataStoreOptions::new(path), &[]).map_err(|error| {
                Error::InvalidFormat {
                    details: error.to_string(),
                }
            })
        })
        .transpose()?;
    let verify = store.as_ref().map(DataStore::reference_checker);
    let checks = SubtreeChecks {
        binaries: binary_check,
        stable_identifiers: false,
        external: verify
            .as_ref()
            .map(|check| check as &crate::content::node::ExternalCheck<'_>),
    };
    check_revisions(directory, filter_paths, checks, revision_limit, observer)
}

fn check_revisions(
    directory: &std::path::Path,
    filter_paths: &[String],
    checks: SubtreeChecks<'_>,
    revision_limit: usize,
    observer: &mut dyn ProgressObserver,
) -> Result<(ConsistencyReport, JournalTipSelection)> {
    let archives = open_regular_archives_no_follow_with_progress(directory, observer)?;
    let provider = ArchiveSet::new(archives);
    // An unreadable journal is a loud failure, exactly like Java's check.
    let mut journal = JournalReader::open(&directory.join("journal.log"), true)?.validated()?;

    let base_paths: Vec<String> = if filter_paths.is_empty() {
        vec!["/".to_owned()]
    } else {
        filter_paths.to_vec()
    };

    // Java resolves the "all" checkpoint set against the current head
    // before checking anything; an unreadable checkpoint container fails
    // the whole command there, and does here too.
    let examinable = examinable_revisions(journal.summary.count, revision_limit);
    let mut selection = HeadSelection {
        has_unparsed_tail: journal.summary.has_unparsed_tail,
        ..HeadSelection::default()
    };
    let mut checkpoints = None;
    let mut head_paths_to_check = Vec::new();
    let mut checkpoint_paths_to_check = CheckpointPathChecks::default();

    // Walk the journal newest first, pinning each path to the first
    // revision where it verifies; a pinned path is never re-checked.
    // Count every attempt, including a skipped entry at the limit.
    let mut skipped_revisions = 0;
    let mut checked_revisions = 0usize;
    let mut overall_revision = None;
    // One step per revision, counting the nodes that revision's walk
    // resolves. A single step spanning the whole loop could only count
    // revisions, and a healthy store pins every path at the first one —
    // so the report would sit at 0 of N for the entire run, which is the
    // silence this reporting exists to remove. The revision's position is
    // in the description instead, where a count of one unit can carry it.
    //
    // Resolve checkpoints only when the first available revision is
    // inside the requested window. Any read failure precedes the step.
    for _ in 0..examinable {
        let entry = journal.next_entry()?.ok_or_else(|| Error::InvalidFormat {
            details: "journal changed while checking revisions".to_owned(),
        })?;
        let available = |head| provider_contains(&provider, head);
        let resolved = if selection.record.is_none() {
            selection.consider(entry.record_identifier(), available);
            selection.record
        } else {
            entry.record_identifier().filter(|head| available(*head))
        };
        if let Some(head) = resolved
            && checkpoints.is_none()
        {
            let names = current_head_checkpoint_names(&provider, head)?;
            head_paths_to_check = build_paths_to_check(&base_paths, &names);
            checkpoint_paths_to_check =
                CheckpointPathChecks::new(head_paths_to_check.split_off(base_paths.len()));
            checkpoints = Some(names);
        }
        checked_revisions += 1;
        let description = format!("checking revision {checked_revisions} of {examinable}");
        observer.step_began(&Step::new(&description, WorkUnit::Nodes));
        let mut nodes = VerifiedNodeCount::new(observer);
        let Some(head) = resolved else {
            skipped_revisions += 1;
            nodes.finish();
            observer.step_ended();
            continue;
        };
        let super_root = NodeState::new(&provider, head);
        let mut all_pinned = true;
        // Dropped at the end of this revision so historical unique nodes
        // cannot accumulate. Peak is the union of paths checked here, which
        // for `/` plus checkpoints is the super-root — the same ceiling
        // compact already pays.
        let mut verified_this_revision = PackedRecordSet::new();
        for path_to_check in &mut head_paths_to_check {
            if path_to_check.verdict.latest_good_revision.is_some() {
                continue;
            }
            let outcome = check_one_path(
                &provider,
                &super_root,
                path_to_check,
                checks,
                &mut verified_this_revision,
                &mut nodes,
            );
            all_pinned &=
                record_path_result(path_to_check, &entry, outcome) == PathCheckStatus::Pinned;
        }
        all_pinned &= checkpoint_paths_to_check.check_revision(
            &super_root,
            &entry,
            checks,
            &mut verified_this_revision,
            &mut nodes,
        );
        nodes.finish();
        observer.step_ended();
        if all_pinned {
            // The revision at which the last outstanding path verified.
            overall_revision = Some(entry.revision_text.clone());
            break;
        }
    }

    if checkpoints.is_none() {
        head_paths_to_check = build_paths_to_check(&base_paths, &[]);
    }
    let checkpoints = checkpoints.unwrap_or_default();
    head_paths_to_check.extend(checkpoint_paths_to_check.paths);
    let (head_paths, checkpoint_paths) = group_verdicts(&checkpoints, head_paths_to_check);
    let report = ConsistencyReport {
        checked_revisions,
        skipped_revisions,
        checkpoints,
        head_paths,
        checkpoint_paths,
        overall_revision,
    };
    Ok((report, journal.summary.tip_selection(selection)))
}

#[derive(PartialEq, Eq)]
enum PathCheckStatus {
    Pinned,
    Absent,
    Retry,
}

fn record_path_result(
    path: &mut PathToCheck,
    entry: &JournalEntry,
    outcome: std::result::Result<(), PathFailure>,
) -> PathCheckStatus {
    match outcome {
        Ok(()) => {
            path.verdict.latest_good_revision = Some(entry.revision_text.clone());
            path.verdict.latest_good_timestamp_milliseconds = Some(entry.timestamp_milliseconds);
            PathCheckStatus::Pinned
        }
        Err(PathFailure::Absent) => {
            path.verdict
                .newest_failure
                .get_or_insert_with(|| "path does not exist".to_owned());
            PathCheckStatus::Absent
        }
        Err(PathFailure::Read(reason)) => {
            path.verdict.newest_failure.get_or_insert(reason);
            PathCheckStatus::Retry
        }
    }
}

/// Checkpoint paths whose absence is established under the last resolved
/// container need no further resolution while that immutable record is shared
/// by successive journal entries. Retain only indices needing another attempt,
/// so a settled container costs one lookup per revision regardless of its
/// checkpoint count. A different container may contain historical matches.
#[derive(Default)]
struct CheckpointPathChecks {
    paths: Vec<PathToCheck>,
    outstanding: usize,
    last_container: Option<RecordIdentifier>,
    retry: Vec<usize>,
}

impl CheckpointPathChecks {
    fn new(paths: Vec<PathToCheck>) -> Self {
        Self {
            outstanding: paths.len(),
            retry: (0..paths.len()).collect(),
            paths,
            ..Self::default()
        }
    }

    fn check_revision(
        &mut self,
        super_root: &NodeState<'_>,
        entry: &JournalEntry,
        checks: SubtreeChecks<'_>,
        verified: &mut PackedRecordSet,
        nodes: &mut VerifiedNodeCount<'_>,
    ) -> bool {
        if self.outstanding == 0 {
            return true;
        }
        let container = match super_root.child_node("checkpoints") {
            Ok(container) => container,
            Err(error) => {
                // The lookup itself failed. Do not cache the failure, and
                // leave the paths outstanding for older revisions.
                for path in &mut self.paths {
                    if path.verdict.latest_good_revision.is_none() {
                        path.verdict
                            .newest_failure
                            .get_or_insert_with(|| error.to_string());
                    }
                }
                return false;
            }
        };
        let identity = container.map(|node| node.record_identifier());
        if self.last_container != identity {
            self.last_container = identity;
            self.retry.clear();
            self.retry
                .extend(self.paths.iter().enumerate().filter_map(|(index, path)| {
                    path.verdict.latest_good_revision.is_none().then_some(index)
                }));
        }
        self.retry.retain(|&index| {
            let path = &mut self.paths[index];
            let outcome = match container {
                Some(container) => check_one_path(
                    super_root.provider(),
                    &container,
                    path,
                    checks,
                    verified,
                    nodes,
                ),
                None => Err(PathFailure::Absent),
            };
            match record_path_result(path, entry, outcome) {
                PathCheckStatus::Pinned => {
                    self.outstanding -= 1;
                    false
                }
                PathCheckStatus::Absent => false,
                PathCheckStatus::Retry => true,
            }
        });
        self.outstanding == 0
    }
}

type CheckpointVerdicts = Vec<(String, Vec<PathVerdict>)>;

fn group_verdicts(
    checkpoints: &[String],
    paths_to_check: Vec<PathToCheck>,
) -> (Vec<PathVerdict>, CheckpointVerdicts) {
    let mut head_paths = Vec::new();
    let mut checkpoint_paths: Vec<(String, Vec<PathVerdict>)> = checkpoints
        .iter()
        .map(|name| (name.clone(), Vec::new()))
        .collect();
    for path_to_check in paths_to_check {
        match &path_to_check.root {
            PathRoot::Head => head_paths.push(path_to_check.verdict),
            PathRoot::Checkpoint(name) => {
                if let Some((_, verdicts)) = checkpoint_paths
                    .iter_mut()
                    .find(|(checkpoint, _)| checkpoint == name)
                {
                    verdicts.push(path_to_check.verdict);
                }
            }
        }
    }

    (head_paths, checkpoint_paths)
}

/// How many revisions a run may examine: the journal's length, bounded by
/// an explicit limit. Java's limit of zero means unlimited, and so does
/// froe's, so a zero limit yields the whole journal. Reporting more than
/// this would declare a total the run is forbidden to reach.
pub(crate) fn examinable_revisions(journal_length: usize, revision_limit: usize) -> usize {
    if revision_limit == 0 {
        journal_length
    } else {
        journal_length.min(revision_limit)
    }
}

#[cfg(test)]
pub(crate) mod examinable_revision_tests {
    use super::examinable_revisions;

    #[test]
    fn a_limit_bounds_the_declared_total() {
        assert_eq!(examinable_revisions(5_000, 2), 2);
        assert_eq!(examinable_revisions(2, 5_000), 2);
        assert_eq!(
            examinable_revisions(5_000, 0),
            5_000,
            "a zero limit means unlimited, as it does in Java"
        );
        assert_eq!(examinable_revisions(5_000, usize::MAX), 5_000);
        assert_eq!(examinable_revisions(0, 3), 0);
    }
}

/// The paths to check: every filter path against the head, then against
/// each checkpoint's root snapshot.
pub(crate) fn build_paths_to_check(
    base_paths: &[String],
    checkpoints: &[String],
) -> Vec<PathToCheck> {
    let unchecked_verdict = |path: &String| PathVerdict {
        path: path.clone(),
        latest_good_revision: None,
        latest_good_timestamp_milliseconds: None,
        newest_failure: None,
    };
    let mut paths_to_check: Vec<PathToCheck> = Vec::new();
    for path in base_paths {
        paths_to_check.push(PathToCheck {
            root: PathRoot::Head,
            path: path.clone(),
            verdict: unchecked_verdict(path),
            corrupt_paths: Vec::new(),
        });
    }
    for checkpoint in checkpoints {
        for path in base_paths {
            paths_to_check.push(PathToCheck {
                root: PathRoot::Checkpoint(checkpoint.clone()),
                path: path.clone(),
                verdict: unchecked_verdict(path),
                corrupt_paths: Vec::new(),
            });
        }
    }
    paths_to_check
}

/// Whether the provider can resolve the head's segment.
pub(crate) fn provider_contains(provider: &ArchiveSet, head: RecordIdentifier) -> bool {
    provider.segment(head.segment).is_ok()
}

/// The checkpoint names of the current head — the newest revision whose
/// segment resolves, matching the read-only store's head binding. Java
/// resolves the literal `"all"` checkpoint set against this head and any
/// exception fails the whole command; a store with no resolvable head
/// simply has no checkpoints to expand.
pub(crate) fn current_head_checkpoint_names(
    provider: &ArchiveSet,
    head: RecordIdentifier,
) -> Result<Vec<String>> {
    let super_root = NodeState::new(provider, head);
    match super_root.child_node("checkpoints")? {
        None => Ok(Vec::new()),
        Some(checkpoints) => Ok(checkpoints
            .child_node_entries()?
            .into_iter()
            .map(|(name, _)| name)
            .collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::{BinaryCheck, check_consistency};
    use crate::tooling::check::test_support::{TestDirectory, write_content_revision};
    use crate::writer::store_writer::WritableRepository;

    #[test]
    fn unresolved_heads_consume_the_revision_budget() {
        use std::io::Write;
        let directory = TestDirectory::new("revision-window");
        write_content_revision(&directory.path, "available");
        let mut journal = std::fs::OpenOptions::new()
            .append(true)
            .open(directory.path.join("journal.log"))
            .unwrap();
        writeln!(journal, "12345678-1234-1234-a123-123456789012:1 root 100").unwrap();
        writeln!(journal, "invalid root 101").unwrap();
        drop(journal);
        let check = |limit| {
            check_consistency(
                &directory.path,
                &["/content".to_owned()],
                BinaryCheck::RecordsOnly,
                limit,
            )
            .unwrap()
        };
        for limit in [1, 2] {
            let report = check(limit);
            assert_eq!(report.checked_revisions, limit);
            assert_eq!(report.skipped_revisions, limit);
            assert!(!report.has_good_revision());
        }
        for limit in [3, 0] {
            let report = check(limit);
            assert_eq!(report.checked_revisions, 3);
            assert_eq!(report.skipped_revisions, 2);
            assert!(report.has_good_revision());
        }
    }

    #[test]
    fn pins_each_path_to_the_newest_consistent_revision() {
        let directory = TestDirectory::new("consistent");
        write_content_revision(&directory.path, "first");
        write_content_revision(&directory.path, "second");

        let report = check_consistency(
            &directory.path,
            &["/content".to_owned()],
            BinaryCheck::EveryBlock,
            100,
        )
        .expect("check");
        assert!(report.has_good_revision(), "a consistent revision exists");
        assert_eq!(report.head_paths.len(), 1);
        let verdict = &report.head_paths[0];
        assert_eq!(verdict.path, "/content");
        assert!(verdict.latest_good_revision.is_some());
        assert!(verdict.newest_failure.is_none());
        assert_eq!(
            report.overall_revision, verdict.latest_good_revision,
            "with one path, overall is that path's revision"
        );
        assert_eq!(
            report.jointly_verified_revision(),
            verdict.latest_good_revision.as_deref()
        );
        assert!(report.checked_revisions >= 1);
    }

    #[test]
    fn a_missing_path_is_reported_without_a_good_revision() {
        let directory = TestDirectory::new("missing-path");
        write_content_revision(&directory.path, "only");
        let report = check_consistency(
            &directory.path,
            &["/nonexistent".to_owned()],
            BinaryCheck::RecordsOnly,
            100,
        )
        .expect("check");
        assert!(!report.has_good_revision());
        assert!(report.overall_revision.is_none());
        assert_eq!(report.jointly_verified_revision(), None);
        let verdict = &report.head_paths[0];
        assert!(verdict.latest_good_revision.is_none());
        assert_eq!(
            verdict.newest_failure.as_deref(),
            Some("path does not exist")
        );
    }

    #[test]
    fn a_good_path_succeeds_even_when_another_never_verifies() {
        // Java's default (fail-fast off) succeeds when *any* path finds a
        // good revision; a permanently missing sibling must not veto it.
        let directory = TestDirectory::new("partial-good");
        write_content_revision(&directory.path, "content");
        let report = check_consistency(
            &directory.path,
            &["/content".to_owned(), "/nonexistent".to_owned()],
            BinaryCheck::RecordsOnly,
            100,
        )
        .expect("check");
        assert!(report.has_good_revision());
        assert!(
            report.overall_revision.is_none(),
            "overall requires every path to verify"
        );
        assert!(report.head_paths[0].latest_good_revision.is_some());
        assert!(report.head_paths[1].latest_good_revision.is_none());
        assert_eq!(report.jointly_verified_revision(), None);
    }

    #[test]
    fn the_root_path_checks_the_whole_content_tree_and_checkpoints() {
        let directory = TestDirectory::new("root-path");
        write_content_revision(&directory.path, "content");
        {
            let store = WritableRepository::open(&directory.path).expect("open");
            crate::writer::commit::create_checkpoint(&store, 10_000_000, &[]).expect("checkpoint");
            store.close().expect("close");
        }
        let report =
            check_consistency(&directory.path, &[], BinaryCheck::EveryBlock, 100).expect("check");
        assert!(report.has_good_revision());
        assert_eq!(report.checkpoints.len(), 1, "the checkpoint is expanded");
        assert_eq!(report.head_paths[0].path, "/");
        assert!(report.head_paths[0].latest_good_revision.is_some());
        let (_, checkpoint_verdicts) = &report.checkpoint_paths[0];
        assert!(
            checkpoint_verdicts[0].latest_good_revision.is_some(),
            "the checkpoint's root snapshot verifies"
        );
        assert!(
            report.overall_revision.is_some(),
            "every path verified, so an overall revision exists"
        );
        assert_eq!(
            report.jointly_verified_revision(),
            report.overall_revision.as_deref()
        );
    }

    #[cfg(unix)]
    #[test]
    fn check_consistency_rejects_symlinked_archive_and_journal() {
        let archive_dir = TestDirectory::new("check-symlink-archive");
        write_content_revision(&archive_dir.path, "content");
        let archive_path = archive_dir.path.join("data00000a.tar");
        let displaced_archive = archive_dir.path.join("outside.tar");
        std::fs::rename(&archive_path, &displaced_archive).expect("move archive outside");
        std::os::unix::fs::symlink(&displaced_archive, &archive_path).expect("symlink archive");

        let archive_err = check_consistency(&archive_dir.path, &[], BinaryCheck::RecordsOnly, 10)
            .expect_err("check_consistency must reject symlinked archive");
        assert!(
            matches!(archive_err, crate::error::Error::InvalidFormat { .. }),
            "expected InvalidFormat, got {archive_err:?}"
        );

        let journal_dir = TestDirectory::new("check-symlink-journal");
        write_content_revision(&journal_dir.path, "content");
        let journal_path = journal_dir.path.join("journal.log");
        let displaced_journal = journal_dir.path.join("outside.journal");
        std::fs::rename(&journal_path, &displaced_journal).expect("move journal outside");
        std::os::unix::fs::symlink(&displaced_journal, &journal_path).expect("symlink journal");

        let journal_err = check_consistency(&journal_dir.path, &[], BinaryCheck::RecordsOnly, 10)
            .expect_err("check_consistency must reject symlinked journal");
        assert!(
            matches!(journal_err, crate::error::Error::InvalidFormat { .. }),
            "expected InvalidFormat, got {journal_err:?}"
        );
    }
}
