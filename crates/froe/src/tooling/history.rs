//! Node history: how one node changed across journal revisions.
//!
//! `node_history` walks the journal newest first and, for each revision,
//! navigates to a path and captures the node's record identifier. Callers
//! see how a node's state moved over time — and, because unchanged
//! subtrees share records, repeated identifiers mark revisions where the
//! node did not change.

use crate::content::node::NodeState;
use crate::error::Result;
use crate::journal::JournalReader;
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
/// are returned, including a missing required `root` child in content mode.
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
    let mut entries = Vec::new();
    let missing_revisions =
        visit_node_history_with_progress(directory, path, root, observer, |entry| {
            entries.push(entry);
            Ok(())
        })?;
    Ok(NodeHistoryReport {
        entries,
        missing_revisions,
    })
}

/// Visit the available revisions newest first, returning the number skipped
/// for missing head segments. The journal's initial end bounds the walk.
/// A visitor or read error stops the walk and any earlier results are partial.
pub fn visit_node_history_with_progress(
    directory: &std::path::Path,
    path: &str,
    root: HistoryRoot,
    observer: &mut dyn ProgressObserver,
    visit: impl FnMut(NodeHistoryEntry) -> Result<()>,
) -> Result<usize> {
    visit_node_history_with_diagnostics(directory, path, root, observer, visit)
        .map(|diagnostics| diagnostics.missing_revisions)
}

/// Unavailable entries across the whole history, including older gaps.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HistoryDiagnostics {
    /// Entries with invalid record identifiers.
    pub invalid_revisions: usize,
    /// Entries referring to an absent segment.
    pub missing_revisions: usize,
    /// A trailing nonempty line without a field separator.
    pub has_unparsed_tail: bool,
}

/// Streams the same revisions as [`visit_node_history_with_progress`] and
/// reports invalid identifiers and a torn suffix as well as missing heads.
pub fn visit_node_history_with_diagnostics(
    directory: &std::path::Path,
    path: &str,
    root: HistoryRoot,
    observer: &mut dyn ProgressObserver,
    mut visit: impl FnMut(NodeHistoryEntry) -> Result<()>,
) -> Result<HistoryDiagnostics> {
    let mut navigation = HistoryPath::new(root, path);
    let archives = open_regular_archives_no_follow_with_progress(directory, observer)?;
    let provider = ArchiveSet::new(archives);
    let reader = JournalReader::open(&directory.join("journal.log"), true)?;
    let mut diagnostics = HistoryDiagnostics::default();
    observer.step_began(&Step::new("tracing revisions", WorkUnit::Revisions));
    let result = reader.scan(|traced, line| {
        observer.step_advanced(crate::progress::count(traced));
        let Some(head) = line.record_identifier() else {
            diagnostics.invalid_revisions += 1;
            return Ok(());
        };
        if !provider.contains_segment(head.segment) {
            diagnostics.missing_revisions += 1;
            return Ok(());
        }
        let record = navigation.resolve(head, |parent, name| {
            Ok(NodeState::new(&provider, parent)
                .child_node(name)?
                .map(|node| node.record_identifier()))
        })?;
        let entry = line.entry();
        visit(NodeHistoryEntry {
            revision: entry.revision_text,
            timestamp_milliseconds: entry.timestamp_milliseconds,
            record,
        })
    });
    if let Ok(summary) = &result {
        let count = crate::progress::count(summary.count);
        observer.step_total_resolved(count);
        observer.step_advanced(count);
    }
    observer.step_ended();
    diagnostics.has_unparsed_tail = result?.has_unparsed_tail;
    Ok(diagnostics)
}

/// A fixed path across revisions of one archive set. An unchanged parent
/// record at the same depth implies an identical remaining path, including
/// absence. Retain only the last walk, regardless of journal length.
struct HistoryPath<'a> {
    root: HistoryRoot,
    steps: Vec<(&'a str, Option<RecordIdentifier>)>,
    result: Option<RecordIdentifier>,
}

impl<'a> HistoryPath<'a> {
    fn new(root: HistoryRoot, path: &'a str) -> Self {
        let steps = (root == HistoryRoot::Content)
            .then_some("root")
            .into_iter()
            .chain(path.split('/').filter(|name| !name.is_empty()))
            .map(|name| (name, None))
            .collect();
        Self {
            root,
            steps,
            result: None,
        }
    }

    /// As with the journal scan, a read error ends the walk.
    fn resolve(
        &mut self,
        head: RecordIdentifier,
        mut child: impl FnMut(RecordIdentifier, &str) -> Result<Option<RecordIdentifier>>,
    ) -> Result<Option<RecordIdentifier>> {
        let mut current = head;
        for (depth, (name, previous)) in self.steps.iter_mut().enumerate() {
            if *previous == Some(current) {
                return Ok(self.result);
            }
            *previous = Some(current);
            let Some(next) = child(current, name)? else {
                if depth == 0 && self.root == HistoryRoot::Content {
                    return Err(crate::error::Error::InvalidFormat {
                        details: format!("revision {head} has no \"root\" child node"),
                    });
                }
                // A later walk can reach a previously shared suffix again.
                // It must not inherit this shorter walk's negative result.
                for (_, stale) in &mut self.steps[depth + 1..] {
                    if stale.take().is_none() {
                        break;
                    }
                }
                self.result = None;
                return Ok(None);
            };
            current = next;
        }
        self.result = Some(current);
        Ok(self.result)
    }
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
    fn shared_subtrees_reuse_hits_and_misses_without_reviving_stale_results() {
        let id = |number| {
            crate::segment::record::RecordIdentifier::new(
                crate::segment::identifier::SegmentIdentifier::new(1, 2),
                number,
            )
        };
        let mut path = super::HistoryPath::new(super::HistoryRoot::Content, "/a/b");
        let mut walk = |head, children: &[Option<u32>]| {
            let mut answers = children.iter();
            let result = path
                .resolve(id(head), |_, _| {
                    Ok(answers.next().expect("unexpected child lookup").map(id))
                })
                .unwrap();
            assert!(answers.next().is_none());
            result
        };
        assert_eq!(walk(1, &[Some(10), Some(20), Some(30)]), Some(id(30)));
        assert_eq!(walk(2, &[Some(10)]), Some(id(30)));
        assert_eq!(walk(3, &[Some(11), None]), None);
        assert_eq!(walk(4, &[Some(11)]), None);
        assert_eq!(walk(5, &[Some(10), Some(20), Some(30)]), Some(id(30)));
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
    fn visitor_streams_before_older_revisions_and_stops_at_the_first_error() {
        let directory = TestDirectory::new("visitor");
        write_revision(&directory.path, "only");
        let path = directory.path.join("journal.log");
        let journal = std::fs::read_to_string(&path).unwrap();
        std::fs::write(
            &path,
            format!("00000000-0000-4000-a000-000000000000:1 root 1\n{journal}"),
        )
        .unwrap();
        let mut entries = Vec::new();
        let missing = super::visit_node_history_with_progress(
            &directory.path,
            "/content",
            super::HistoryRoot::Content,
            &mut crate::progress::DiscardedProgress,
            |entry| {
                entries.push(entry);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(missing, 1);
        assert_eq!(entries, node_history(&directory.path, "/content").unwrap());

        let mut calls = 0;
        let error = super::visit_node_history_with_progress(
            &directory.path,
            "/content",
            super::HistoryRoot::Content,
            &mut crate::progress::DiscardedProgress,
            |entry| {
                calls += 1;
                assert_eq!(entry, entries[0]);
                Err(std::io::Error::other("stop visiting").into())
            },
        )
        .unwrap_err();
        assert_eq!(calls, 1);
        assert!(error.to_string().contains("stop visiting"));
    }

    #[test]
    fn the_newest_result_reaches_the_visitor_before_an_older_record_fails() {
        let directory = TestDirectory::new("partial-history");
        write_revision(&directory.path, "newest");
        let path = directory.path.join("journal.log");
        let repository = crate::Repository::open(&directory.path).unwrap();
        let segment = repository.head_record_identifier().segment;
        let newest = &repository.head_journal_entry().revision_text;
        std::fs::write(path, format!("{segment}:999999 root 1\n{newest} root 2\n")).unwrap();
        let mut seen = Vec::new();
        let error = super::visit_node_history_with_progress(
            &directory.path,
            "/content",
            super::HistoryRoot::Content,
            &mut crate::DiscardedProgress,
            |entry| {
                seen.push(entry.revision);
                Ok(())
            },
        )
        .expect_err("the older record does not exist");
        assert!(error.to_string().contains("999999"), "{error}");
        assert_eq!(seen, [newest.as_str()]);
    }

    #[test]
    fn an_invalid_content_head_is_not_reported_as_a_deleted_path() {
        let directory = TestDirectory::new("missing-root");
        write_revision(&directory.path, "only");
        let leaf = node_history(&directory.path, "/content").unwrap()[0]
            .record
            .unwrap();
        std::fs::write(
            directory.path.join("journal.log"),
            format!("{leaf} root 1\n"),
        )
        .unwrap();

        let error = node_history(&directory.path, "/content").unwrap_err();
        assert!(error.to_string().contains(&leaf.to_string()), "{error}");
        let internal = super::node_history_from_root_with_progress(
            &directory.path,
            "/root",
            super::HistoryRoot::SuperRoot,
            &mut crate::DiscardedProgress,
        )
        .unwrap();
        assert!(internal.entries[0].record.is_none());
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
