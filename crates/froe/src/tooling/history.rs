//! Node history: how one node changed across journal revisions.
//!
//! `node_history` walks the journal newest first and, for each revision,
//! navigates to a path and captures the node's record identifier. Callers
//! see how a node's state moved over time — and, because unchanged
//! subtrees share records, repeated identifiers mark revisions where the
//! node did not change.

use crate::content::node::NodeState;
use crate::error::Result;
use crate::journal::read_journal_regular_file;
use crate::progress::{DiscardedProgress, ProgressObserver, Step, WorkUnit};
use crate::segment::record::RecordIdentifier;
use crate::store::{ArchiveSet, open_regular_archives_no_follow_with_progress};

/// One revision's view of a node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeHistoryEntry {
    /// The revision string.
    pub revision: String,
    /// The timestamp in milliseconds, or -1 when unknown.
    pub timestamp_milliseconds: i64,
    /// The node's record identifier at this revision, or `None` when the
    /// path did not exist.
    pub record: Option<RecordIdentifier>,
}

/// Returns the history of the node at `path` across journal revisions,
/// newest first. Every path is relative to the content root, including
/// `/checkpoints`. Use [`HistoryRoot::SuperRoot`] for internal paths. Revisions
/// whose head segment is absent are skipped. Read errors from indexed heads
/// are returned.
pub fn node_history(directory: &std::path::Path, path: &str) -> Result<Vec<NodeHistoryEntry>> {
    node_history_with_progress(directory, path, &mut DiscardedProgress)
}

/// Traces exactly like [`node_history`], reporting the archive scan and
/// the revision walk to `observer`.
pub fn node_history_with_progress(
    directory: &std::path::Path,
    path: &str,
    observer: &mut dyn ProgressObserver,
) -> Result<Vec<NodeHistoryEntry>> {
    Ok(node_history_report_with_progress(directory, path, observer)?.entries)
}

/// The observed history and the number of revisions unavailable for inspection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeHistoryReport {
    /// The entries returned by [`node_history`], newest first.
    pub entries: Vec<NodeHistoryEntry>,
    /// Journal revisions skipped because their head segments were absent.
    pub missing_revisions: usize,
}

/// Traces the history as [`node_history_with_progress`] does, counting
/// revisions that have no head segment in the open archives.
pub fn node_history_report_with_progress(
    directory: &std::path::Path,
    path: &str,
    observer: &mut dyn ProgressObserver,
) -> Result<NodeHistoryReport> {
    node_history_from_root_with_progress(directory, path, HistoryRoot::Content, observer)
}

/// Where the path starts in each journal revision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryRoot {
    /// Ordinary content paths, as in node inspection and export.
    Content,
    /// The internal tree containing `/root` and `/checkpoints`.
    SuperRoot,
}

/// Traces a path relative to the selected root across all available revisions.
pub fn node_history_from_root_with_progress(
    directory: &std::path::Path,
    path: &str,
    root: HistoryRoot,
    observer: &mut dyn ProgressObserver,
) -> Result<NodeHistoryReport> {
    let segments: Vec<_> = (root == HistoryRoot::Content)
        .then_some("root")
        .into_iter()
        .chain(path.split('/').filter(|name| !name.is_empty()))
        .collect();
    let archives = open_regular_archives_no_follow_with_progress(directory, observer)?;
    let provider = ArchiveSet::new(archives);
    // An unreadable journal is a loud failure, not an empty history.
    let journal_entries = read_journal_regular_file(&directory.join("journal.log"))?;

    let mut history = Vec::new();
    let mut missing_revisions = 0;
    observer.step_began(
        &Step::new("tracing revisions", WorkUnit::Revisions)
            .with_total(crate::progress::count(journal_entries.len())),
    );
    for (traced, entry) in journal_entries.iter().enumerate() {
        observer.step_advanced(crate::progress::count(traced));
        let Some(head) = entry.record_identifier() else {
            continue;
        };
        if !provider.contains_segment(head.segment) {
            missing_revisions += 1;
            continue;
        }
        let record = match navigate(&provider, head, &segments) {
            Ok(node) => node.map(|node| node.record_identifier()),
            Err(error) => {
                observer.step_ended();
                return Err(error);
            }
        };
        history.push(NodeHistoryEntry {
            revision: entry.revision_text.clone(),
            timestamp_milliseconds: entry.timestamp_milliseconds,
            record,
        });
    }
    observer.step_advanced(crate::progress::count(journal_entries.len()));
    observer.step_ended();
    Ok(NodeHistoryReport {
        entries: history,
        missing_revisions,
    })
}

/// Resolves the same precomputed super-root path in each revision.
fn navigate<'provider>(
    provider: &'provider ArchiveSet,
    head: RecordIdentifier,
    segments: &[&str],
) -> Result<Option<NodeState<'provider>>> {
    let mut current = NodeState::new(provider, head);
    for name in segments {
        match current.child_node(name)? {
            Some(child) => current = child,
            None => return Ok(None),
        }
    }
    Ok(Some(current))
}

#[cfg(test)]
mod tests {
    use super::node_history;
    use crate::writer::record_writer::{ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite};
    use crate::writer::store_writer::WritableRepository;

    struct TestDirectory {
        path: std::path::PathBuf,
    }

    impl TestDirectory {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("froe-history-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            Self { path }
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    fn write_revision(directory: &std::path::Path, title: &str) {
        write_child(directory, "content", title);
    }

    fn write_child(directory: &std::path::Path, name: &str, title: &str) {
        let store = WritableRepository::open(directory).expect("open");
        let generation = store.writing_generation().expect("generation");
        let mut writer = store.record_writer(generation);
        let value = writer.write_string(title).expect("value");
        let content = writer
            .write_node(
                Some("nt:unstructured"),
                &[],
                &ChildNodesToWrite::Zero,
                &[PropertyToWrite {
                    name: "title".to_owned(),
                    property_type: crate::content::property::PropertyType::String,
                    values: PropertyValuesToWrite::Single(value),
                }],
            )
            .expect("content");
        let root = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::One {
                    name: name.to_owned(),
                    node: content,
                },
                &[],
            )
            .expect("root");
        let head = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::One {
                    name: "root".to_owned(),
                    node: root,
                },
                &[],
            )
            .expect("super root");
        writer.finish().expect("finish");
        let previous = store.head();
        assert!(store.compare_and_set_head(previous, head));
        store.close().expect("close");
    }

    #[test]
    fn checkpoints_is_an_ordinary_content_name_unless_the_super_root_is_selected() {
        let directory = TestDirectory::new("checkpoints-content");
        write_child(&directory.path, "checkpoints", "article");
        let content = node_history(&directory.path, "/checkpoints").unwrap();
        assert!(content[0].record.is_some());
        let internal = |path| {
            super::node_history_from_root_with_progress(
                &directory.path,
                path,
                super::HistoryRoot::SuperRoot,
                &mut crate::progress::DiscardedProgress,
            )
            .unwrap()
            .entries
        };
        assert_eq!(internal("/root/checkpoints"), content);
        assert!(internal("/checkpoints")[0].record.is_none());
    }

    #[test]
    fn tracks_a_node_across_revisions() {
        let directory = TestDirectory::new("track");
        write_revision(&directory.path, "first");
        write_revision(&directory.path, "second");
        write_revision(&directory.path, "third");

        let history = node_history(&directory.path, "/content").expect("history");
        // Three content revisions plus the empty bootstrap head (which has
        // no /content).
        assert!(history.len() >= 3);
        assert!(
            history[0].record.is_some(),
            "the newest revision has the content node"
        );
        // The content record changes across the content revisions.
        let distinct: std::collections::HashSet<_> =
            history.iter().filter_map(|entry| entry.record).collect();
        assert!(
            distinct.len() >= 3,
            "each revision has a distinct content record"
        );
    }

    #[test]
    fn missing_paths_are_recorded_as_absent() {
        let directory = TestDirectory::new("absent");
        write_revision(&directory.path, "only");
        let history = node_history(&directory.path, "/does-not-exist").expect("history");
        assert!(history.iter().all(|entry| entry.record.is_none()));
    }

    #[cfg(unix)]
    #[test]
    fn node_history_rejects_symlinked_archive_and_journal() {
        let archive_dir = TestDirectory::new("history-symlink-archive");
        write_revision(&archive_dir.path, "only");
        let archive_path = archive_dir.path.join("data00000a.tar");
        let displaced_archive = archive_dir.path.join("outside.tar");
        std::fs::rename(&archive_path, &displaced_archive).expect("move archive outside");
        std::os::unix::fs::symlink(&displaced_archive, &archive_path).expect("symlink archive");

        let archive_err = node_history(&archive_dir.path, "/content")
            .expect_err("node_history must reject symlinked archive");
        assert!(
            matches!(archive_err, crate::error::Error::InvalidFormat { .. }),
            "expected InvalidFormat, got {archive_err:?}"
        );

        let journal_dir = TestDirectory::new("history-symlink-journal");
        write_revision(&journal_dir.path, "only");
        let journal_path = journal_dir.path.join("journal.log");
        let displaced_journal = journal_dir.path.join("outside.journal");
        std::fs::rename(&journal_path, &displaced_journal).expect("move journal outside");
        std::os::unix::fs::symlink(&displaced_journal, &journal_path).expect("symlink journal");

        let journal_err = node_history(&journal_dir.path, "/content")
            .expect_err("node_history must reject symlinked journal");
        assert!(
            matches!(journal_err, crate::error::Error::InvalidFormat { .. }),
            "expected InvalidFormat, got {journal_err:?}"
        );
    }
}
