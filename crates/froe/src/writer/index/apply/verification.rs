//! The tail: what an apply proves about a subtree before it publishes it,
//! and the test-only seam that proves the proving is live.
//!
//! Split out of `apply.rs` because it is a second subject — the operation
//! decides what to write, this decides whether to keep it — and because the
//! two together exceed the thousand-line gate.

use std::collections::BTreeMap;
use std::path::Path;

use crate::error::{Error, Result};
use crate::progress::{ProgressObserver, count};
use crate::segment::record::RecordIdentifier;
#[cfg(test)]
use crate::writer::record_writer::{
    ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite, RecordWriter, SegmentSink,
};
use crate::writer::store_writer::WritableRepository;

use super::{RebuiltDefinition, Verification, index_error_to_store_error};

/// Every new subtree, verified through the open session before anything is
/// published.
///
/// Two halves, and neither is `check`'s: the node tree, which proves every
/// record the subtree names is readable, and then an entry-side pass that
/// proves the entries agree with the content they name. The covered-node
/// half — a walk of every node the definition covers — is deliberately not
/// run here. It is what the rebuild just did, at the same cost, and running
/// it again would double a reindex's walk to re-derive the input it was
/// given.
pub(super) fn verify_before_publication(
    store: &WritableRepository,
    rebuilt: &[RebuiltDefinition],
    observer: &mut dyn ProgressObserver,
) -> Result<()> {
    let mut verified = 0usize;
    for definition in rebuilt {
        crate::tooling::check::verify_node_tree(store, definition.rebuilt_record)?;
        verify_one_definition(store, definition)?;
        verified += 1;
        observer.step_advanced(count(verified));
    }
    Ok(())
}

/// The entry-side half for one rebuilt definition.
fn verify_one_definition(store: &WritableRepository, definition: &RebuiltDefinition) -> Result<()> {
    match &definition.verification {
        Verification::NodeTreeOnly => Ok(()),
        Verification::Entries {
            state_root,
            entries,
        } => verify_entries(store, definition, *state_root, *entries),
        Verification::Counter {
            state_root,
            credited_by_path,
        } => verify_counter(store, definition, *state_root, credited_by_path),
        Verification::LuceneSegment { documents, files } => {
            verify_lucene_segment(store, definition, *documents, files)
        }
    }
}

/// The Lucene arm: the `:data` the run wrote is read back **through the
/// open session, before publication**, with plan 0008's own readers.
///
/// Two things are asserted, and they are the two a wrong write would break:
/// every file the copy named reads back with the bytes the segment
/// directory holds, and the commit the directory carries names the document
/// count the writer reported. A file that does not read back refuses here,
/// which is the precondition plan 0008's case states for its own `:data`
/// write and this plan's mutation table repeats.
fn verify_lucene_segment(
    store: &WritableRepository,
    definition: &RebuiltDefinition,
    documents: u64,
    files: &[String],
) -> Result<()> {
    let node = crate::content::node::NodeState::new(store, definition.rebuilt_record);
    let model = crate::index::definition::IndexDefinition::read(&node, &definition.path)
        .map_err(index_error_to_store_error)?;
    let directory = crate::index::lucene::OakDirectory::open(
        store,
        &node,
        &model,
        crate::index::lucene::INDEX_DATA_CHILD_NAME,
    )
    .map_err(index_error_to_store_error)?
    .ok_or_else(|| Error::InvalidFormat {
        details: format!(
            "the rebuilt definition {} has no {} child",
            definition.path,
            crate::index::lucene::INDEX_DATA_CHILD_NAME
        ),
    })?;
    let present: std::collections::BTreeSet<&str> =
        directory.file_names().iter().map(String::as_str).collect();
    for name in files {
        if !present.contains(name.as_str()) {
            return Err(Error::InvalidFormat {
                details: format!(
                    "the rebuilt {} is missing the file {name} the copy wrote",
                    definition.path
                ),
            });
        }
        // Reading the file back is what proves the records hold it: a
        // truncated or unreadable blob fails here, before the head moves.
        let file = directory.file(name).map_err(index_error_to_store_error)?;
        if stream_drain_byte_count(file.reader())? == 0 {
            return Err(Error::InvalidFormat {
                details: format!(
                    "the rebuilt {}'s {name} reads back empty, which no segment file is",
                    definition.path
                ),
            });
        }
    }
    // The structural check is plan 0008's own, over the records this run
    // just wrote: the commit parses, every file it names is present,
    // nothing is unreferenced, and the live document count is the one the
    // writer reported.
    let report = crate::index::lucene::check::check_structure(&directory)
        .map_err(index_error_to_store_error)?;
    if !report.is_coherent() {
        return Err(Error::InvalidFormat {
            details: format!(
                "the rebuilt {} does not read back as a coherent index: {} missing, {} \
                 unreferenced, {} unreadable",
                definition.path,
                report.missing_files.len(),
                report.unreferenced_files.len(),
                report.unreadable_files.len()
            ),
        });
    }
    let counted = u64::try_from(report.live_document_count).unwrap_or(0);
    if counted != documents {
        return Err(Error::InvalidFormat {
            details: format!(
                "the rebuilt {} holds {counted} live documents where the writer wrote \
                 {documents}",
                definition.path
            ),
        });
    }
    Ok(())
}

const VERIFICATION_CHUNK_BYTES: usize = 64 * 1024;

fn stream_drain_byte_count(mut reader: impl std::io::Read) -> Result<u64> {
    let mut buffer = vec![0u8; VERIFICATION_CHUNK_BYTES];
    let mut total_bytes = 0u64;
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => return Ok(total_bytes),
            Ok(read) => {
                total_bytes =
                    total_bytes
                        .checked_add(read as u64)
                        .ok_or_else(|| Error::InvalidFormat {
                            details: "Lucene segment file byte count overflow".to_owned(),
                        })?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error.into()),
        }
    }
}

/// A test-only way to damage a subtree between the builders and the tail.
///
/// The tail refuses when what was written disagrees with the content it
/// indexes or with the build's own record of what it counted. A suite that
/// only ever runs healthy reindexes cannot tell that apart from a tail that
/// returns `Ok(())` unconditionally — both are green — so this seam rewrites
/// one subtree after its builder returns and before the tail runs, and the
/// regressions below assert the refusal fires, names what it found, and
/// moves no head.
#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum SubtreePerturbation {
    /// Splice `count` forged key nodes into the mirror, each carrying
    /// `match` under a path that is not in the content.
    ///
    /// One is a stale entry the pass reports. Two exceed the budget, which
    /// is the collected count plus one and accepts at its limit — so two is
    /// the smallest number that proves the budget is the collected count
    /// rather than something looser.
    SpliceForgedEntries(u32),
    /// Add one to the counter mirror's root `:cnt`.
    AlterOneCount,
}

#[cfg(test)]
std::thread_local! {
    static PERTURBATION: std::cell::RefCell<Option<SubtreePerturbation>> =
        const { std::cell::RefCell::new(None) };
}

/// Makes the next reindex on this thread damage what it built.
#[cfg(test)]
pub(crate) fn perturb_subtree(perturbation: Option<SubtreePerturbation>) {
    PERTURBATION.with(|cell| *cell.borrow_mut() = perturbation);
}

/// Damages every rebuilt definition, in a writer finished before the tail.
#[cfg(test)]
pub(super) fn perturb_all(
    store: &WritableRepository,
    rebuilt: &mut [RebuiltDefinition],
) -> Result<()> {
    if PERTURBATION.with(|cell| cell.borrow().is_none()) {
        return Ok(());
    }
    let mut writer = store.record_writer(store.writing_generation()?);
    for built in rebuilt {
        perturb(store, &mut writer, built)?;
    }
    writer.finish()?;
    Ok(())
}

/// Does nothing outside a test build.
#[cfg(not(test))]
#[inline]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the sibling this stands in for can fail, and the caller is the same either way"
)]
pub(super) fn perturb_all(
    store: &WritableRepository,
    rebuilt: &mut [RebuiltDefinition],
) -> Result<()> {
    let _ = (store, rebuilt);
    Ok(())
}

/// Rewrites one rebuilt definition's `:index`, in place of the record the
/// builder produced.
#[cfg(test)]
fn perturb<Sink: SegmentSink>(
    store: &WritableRepository,
    writer: &mut RecordWriter<Sink>,
    built: &mut RebuiltDefinition,
) -> Result<()> {
    let Some(perturbation) = PERTURBATION.with(|cell| *cell.borrow()) else {
        return Ok(());
    };
    let definition_node = crate::content::node::NodeState::new(store, built.rebuilt_record);
    let Some(index) = definition_node.child_node(crate::index::INDEX_CONTENT_NODE_NAME)? else {
        return Ok(());
    };

    let new_index = match perturbation {
        SubtreePerturbation::SpliceForgedEntries(count) => {
            let mut edits = crate::writer::commit::ChildEdits::new();
            for serial in 0..count {
                let flag = writer.write_string("true")?;
                let leaf = writer.write_node(
                    None,
                    &[],
                    &ChildNodesToWrite::Zero,
                    &[PropertyToWrite {
                        name: "match".to_owned(),
                        property_type: crate::PropertyType::Boolean,
                        values: PropertyValuesToWrite::Single(flag),
                    }],
                )?;
                let key = writer.write_node(
                    None,
                    &[],
                    &ChildNodesToWrite::One {
                        name: "nowhere".to_owned(),
                        node: leaf,
                    },
                    &[],
                )?;
                edits.insert(format!("froe-forged-{serial}"), Some(key));
            }
            crate::writer::commit::rewrite_node_with_child_edits(
                store,
                writer,
                Some(index.record_identifier()),
                &edits,
            )?
        }
        SubtreePerturbation::AlterOneCount => {
            let own = counter_value(&index, "/", &built.path)?;
            let value = writer.write_string(&(own + 1).to_string())?;
            crate::writer::commit::rewrite_node_with_edits(
                store,
                writer,
                Some(index.record_identifier()),
                &crate::writer::commit::NodeEdits {
                    property_replacements: vec![PropertyToWrite {
                        name: ":cnt".to_owned(),
                        property_type: crate::PropertyType::Long,
                        values: PropertyValuesToWrite::Single(value),
                    }],
                    property_removals: Vec::new(),
                    child_edits: crate::writer::commit::ChildEdits::new(),
                    child_map: None,
                },
            )?
        }
    };

    let mut edits = crate::writer::commit::ChildEdits::new();
    edits.insert(
        crate::index::INDEX_CONTENT_NODE_NAME.to_owned(),
        Some(new_index),
    );
    built.rebuilt_record = crate::writer::commit::rewrite_node_with_child_edits(
        store,
        writer,
        Some(built.rebuilt_record),
        &edits,
    )?;
    Ok(())
}

/// Plan 0006's entry half over the subtree just written.
///
/// The budget is the collected entry count plus one: one more than the walk
/// produced, so a correct index is never cut short and an index that somehow
/// holds more entries than were collected exhausts the budget rather than
/// passing quietly.
fn verify_entries(
    store: &WritableRepository,
    definition: &RebuiltDefinition,
    state_root: RecordIdentifier,
    entries: u64,
) -> Result<()> {
    let definition_node = crate::content::node::NodeState::new(store, definition.rebuilt_record);
    let state_root = crate::content::node::NodeState::new(store, state_root);
    let model = crate::index::IndexDefinition::read(&definition_node, &definition.path)
        .map_err(index_error_to_store_error)?;
    let report = crate::index::property::consistency::check_entries(
        &definition_node,
        &model,
        &state_root,
        crate::index::property::consistency::EntryCheckBudget::of_entries(
            entries.saturating_add(1),
        ),
    )
    .map_err(index_error_to_store_error)?;
    // Every fault is definite here. `check`'s "missing" category, which is
    // the one an operator cannot attribute, is the covered-node half's, and
    // that half is not run.
    if report.has_definite_faults() {
        return Err(Error::InvalidFormat {
            details: format!(
                "the index just rebuilt at {} does not agree with the content it indexes: \
                 {} stale, {} mismatched and {} duplicate entries",
                definition.path,
                report.stale_entries.len(),
                report.mismatched_entries.len(),
                report.duplicate_entries.len(),
            ),
        });
    }
    Ok(())
}

/// The counter's arm, which no general checker can run.
///
/// Three claims. Every node of the mirror resolves in the state root, so the
/// counter describes content that exists. Every `:cnt` is exactly what task
/// 0705's `credited_by_path` recorded for that path, and the mirror holds a
/// node for every credited path and no others — the map is the independent
/// record of what the walk counted, and no walk of the written tree can
/// recover it. And every `:cnt` is at least the sum of its children's, which
/// is the one claim about the counting itself rather than its transcription:
/// a credit reaches a node and all of its ancestors, so a parent's total can
/// never fall below what its children hold.
fn verify_counter(
    store: &WritableRepository,
    definition: &RebuiltDefinition,
    state_root: RecordIdentifier,
    credited_by_path: &BTreeMap<String, i64>,
) -> Result<()> {
    verify_counter_index(
        store,
        definition.rebuilt_record,
        &definition.path,
        state_root,
        credited_by_path,
    )
}

fn verify_counter_index(
    provider: &dyn crate::content::provider::SegmentProvider,
    definition_record: RecordIdentifier,
    definition_path: &str,
    state_root: RecordIdentifier,
    credited_by_path: &BTreeMap<String, i64>,
) -> Result<()> {
    let definition_node = crate::content::node::NodeState::new(provider, definition_record);
    let Some(index) = definition_node.child_node(crate::index::INDEX_CONTENT_NODE_NAME)? else {
        // No `:index` is a real outcome, not an empty tree: nothing hit.
        return Ok(());
    };
    let state_root = crate::content::node::NodeState::new(provider, state_root);
    let mut seen = 0usize;
    verify_counter_iterative(
        index,
        state_root,
        credited_by_path,
        definition_path,
        &mut seen,
    )?;
    if seen != credited_by_path.len() {
        return Err(Error::InvalidFormat {
            details: format!(
                "the counter just rebuilt at {definition_path} holds {seen} counted nodes where \
                 the build credited {}",
                credited_by_path.len(),
            ),
        });
    }
    Ok(())
}

struct CounterFrame<'store> {
    record: RecordIdentifier,
    path: String,
    absolute: String,
    own: i64,
    children_total: i64,
    state_node: crate::content::node::NodeState<'store>,
    children: std::vec::IntoIter<(String, crate::content::node::NodeState<'store>)>,
}

fn enter_counter_frame<'store>(
    node: crate::content::node::NodeState<'store>,
    state_node: Option<crate::content::node::NodeState<'store>>,
    path: String,
    credited_by_path: &BTreeMap<String, i64>,
    definition_path: &str,
    seen: &mut usize,
    ancestors: &mut std::collections::HashSet<RecordIdentifier>,
) -> Result<CounterFrame<'store>> {
    let record = node.record_identifier();
    let absolute = if path.is_empty() {
        "/".to_owned()
    } else {
        path.clone()
    };
    if !ancestors.insert(record) {
        return Err(Error::InvalidFormat {
            details: format!(
                "the counter just rebuilt at {definition_path} contains a record cycle at \
                 {absolute} ({record})"
            ),
        });
    }
    *seen += 1;
    let Some(state_node) = state_node else {
        return Err(Error::InvalidFormat {
            details: format!(
                "the counter just rebuilt at {definition_path} counts {absolute}, which is not a \
                 node of the state it counted"
            ),
        });
    };
    let own = counter_value(&node, &absolute, definition_path)?;
    let Some(credited) = credited_by_path.get(&absolute).copied() else {
        return Err(Error::InvalidFormat {
            details: format!(
                "the counter just rebuilt at {definition_path} counts {absolute}, which the build \
                 credited nothing"
            ),
        });
    };
    if own != credited {
        return Err(Error::InvalidFormat {
            details: format!(
                "the counter just rebuilt at {definition_path} holds {own} at {absolute} where \
                 the build credited it {credited}"
            ),
        });
    }
    let children = node.child_node_entries()?.into_iter();
    Ok(CounterFrame {
        record,
        path,
        absolute,
        own,
        children_total: 0,
        state_node,
        children,
    })
}

/// Walks the counter mirror iteratively with O(1) per-hop state child
/// resolution, verifying every node's `:cnt` and parent/child sum invariant.
fn verify_counter_iterative<'store>(
    root_counter: crate::content::node::NodeState<'store>,
    state_root: crate::content::node::NodeState<'store>,
    credited_by_path: &BTreeMap<String, i64>,
    definition_path: &str,
    seen: &mut usize,
) -> Result<()> {
    let mut ancestors = std::collections::HashSet::new();
    let root_frame = enter_counter_frame(
        root_counter,
        Some(state_root),
        String::new(),
        credited_by_path,
        definition_path,
        seen,
        &mut ancestors,
    )?;
    let mut stack = vec![root_frame];
    while let Some(frame) = stack.last_mut() {
        if let Some((name, child)) = frame.children.next() {
            let child_path = format!("{}/{name}", frame.path);
            let child_state = frame.state_node.child_node(&name)?;
            let child_frame = enter_counter_frame(
                child,
                child_state,
                child_path,
                credited_by_path,
                definition_path,
                seen,
                &mut ancestors,
            )?;
            stack.push(child_frame);
            continue;
        }
        let finished = stack.pop().expect("stack is non-empty");
        ancestors.remove(&finished.record);
        if finished.own < finished.children_total {
            return Err(Error::InvalidFormat {
                details: format!(
                    "the counter just rebuilt at {definition_path} holds {} at {} where its \
                     children hold {}, which a credit that reaches every ancestor cannot produce",
                    finished.own, finished.absolute, finished.children_total
                ),
            });
        }
        if let Some(parent) = stack.last_mut() {
            parent.children_total =
                parent
                    .children_total
                    .checked_add(finished.own)
                    .ok_or_else(|| Error::InvalidFormat {
                        details: format!(
                            "the counter just rebuilt at {definition_path} overflowed child count \
                         total at {}",
                            parent.absolute
                        ),
                    })?;
        }
    }
    Ok(())
}

/// One node's `:cnt`, which every node of a counter mirror carries.
fn counter_value(
    node: &crate::content::node::NodeState<'_>,
    path: &str,
    definition_path: &str,
) -> Result<i64> {
    let property = node.property(":cnt")?;
    let Some(value) = property
        .as_ref()
        .and_then(|property| crate::index::converting_long(Some(property)))
    else {
        return Err(Error::InvalidFormat {
            details: format!(
                "the counter just rebuilt at {definition_path} has no readable :cnt at \
                 {path}, which every node of a counter mirror carries"
            ),
        });
    };
    Ok(value)
}

/// The same verification after a fresh reopen, plus the head identity, the
/// spine that reaches each rebuilt definition, and the single journal line.
///
/// The reopen is what proves the run is durable rather than merely
/// consistent in the session that wrote it: every record is read again
/// through a repository opened from the directory, with none of the writing
/// session's caches.
pub(super) fn verify_after_reopen(
    directory: &Path,
    published: RecordIdentifier,
    rebuilt: &[RebuiltDefinition],
    journal_lines_before: usize,
) -> Result<()> {
    let journal_lines_after =
        crate::journal::read_journal_regular_file(&directory.join("journal.log"))?.len();
    if journal_lines_after != journal_lines_before + 1 {
        return Err(Error::InvalidFormat {
            details: format!(
                "the reindex left {journal_lines_after} journal lines where it found \
                 {journal_lines_before}, and a run appends exactly one"
            ),
        });
    }

    let repository = crate::store::Repository::open_regular(directory)?;
    if repository.head_record_identifier() != published {
        return Err(Error::InvalidFormat {
            details: format!(
                "the reopened store's head is {} rather than the {published} just \
                 published",
                repository.head_record_identifier()
            ),
        });
    }
    for definition in rebuilt {
        crate::tooling::check::verify_node_tree(&repository, definition.rebuilt_record)?;
        // The spine: the head has to *reach* the rebuilt definition, not
        // merely hold a readable copy of it somewhere in the store.
        let reached = repository
            .node_at_path(&definition.path)?
            .map(|node| node.record_identifier());
        if reached != Some(definition.rebuilt_record) {
            return Err(Error::InvalidFormat {
                details: match reached {
                    Some(record) => format!(
                        "the published head reaches {record} at {}, not the {} the run \
                         built",
                        definition.path, definition.rebuilt_record
                    ),
                    None => format!(
                        "the published head does not reach {} at all",
                        definition.path
                    ),
                },
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    struct MultiChunkReader {
        remaining: usize,
        chunk_size: usize,
        emit_interrupt: bool,
    }

    impl std::io::Read for MultiChunkReader {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.emit_interrupt {
                self.emit_interrupt = false;
                return Err(std::io::Error::from(std::io::ErrorKind::Interrupted));
            }
            let take = self.remaining.min(buf.len()).min(self.chunk_size);
            buf[..take].fill(0x5a);
            self.remaining -= take;
            Ok(take)
        }
    }

    #[test]
    fn stream_drain_byte_count_reads_empty_and_multi_chunk_over_64_kib() {
        assert_eq!(
            super::stream_drain_byte_count(std::io::empty()).expect("drain empty"),
            0
        );
        let expected_bytes = 150 * 1024 + 13;
        let reader = MultiChunkReader {
            remaining: expected_bytes,
            chunk_size: 29 * 1024,
            emit_interrupt: true,
        };
        assert_eq!(
            super::stream_drain_byte_count(reader).expect("drain >64 KiB stream"),
            expected_bytes as u64
        );
    }

    fn write_counter_chain(
        depth: usize,
        root_cnt_override: Option<i64>,
        deep_cnt_override: Option<i64>,
    ) -> (
        crate::writer::memory_segments::MemorySegments,
        super::RecordIdentifier,
        super::RecordIdentifier,
        super::BTreeMap<String, i64>,
    ) {
        use std::fmt::Write as _;

        use super::{
            BTreeMap, ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite, RecordIdentifier,
        };

        let mut writer = crate::writer::content_edit::fixture::writer();
        let mut credited = BTreeMap::new();
        let mut paths = Vec::with_capacity(depth + 1);
        let mut current = String::new();
        paths.push("/".to_owned());
        for level in 0..depth {
            let _ = write!(current, "/n{level}");
            paths.push(current.clone());
        }

        let mut counter_child: Option<(String, RecordIdentifier)> = None;
        let mut state_child: Option<(String, RecordIdentifier)> = None;
        for (idx, path) in paths.iter().enumerate().rev() {
            let cnt = if idx == 0 {
                root_cnt_override.unwrap_or(10)
            } else if idx == depth {
                deep_cnt_override.unwrap_or(5)
            } else {
                10
            };
            credited.insert(path.clone(), cnt);
            let cnt_value = writer.write_string(&cnt.to_string()).unwrap();
            let counter_children = match counter_child.take() {
                Some((name, node)) => ChildNodesToWrite::One { name, node },
                None => ChildNodesToWrite::Zero,
            };
            let counter_node = writer
                .write_node(
                    None,
                    &[],
                    &counter_children,
                    &[PropertyToWrite {
                        name: ":cnt".to_owned(),
                        property_type: crate::PropertyType::Long,
                        values: PropertyValuesToWrite::Single(cnt_value),
                    }],
                )
                .unwrap();
            let state_children = match state_child.take() {
                Some((name, node)) => ChildNodesToWrite::One { name, node },
                None => ChildNodesToWrite::Zero,
            };
            let state_node = writer.write_node(None, &[], &state_children, &[]).unwrap();

            if idx > 0 {
                let name = format!("n{}", idx - 1);
                counter_child = Some((name.clone(), counter_node));
                state_child = Some((name, state_node));
            } else {
                let definition_record = writer
                    .write_node(
                        None,
                        &[],
                        &ChildNodesToWrite::One {
                            name: crate::index::INDEX_CONTENT_NODE_NAME.to_owned(),
                            node: counter_node,
                        },
                        &[],
                    )
                    .unwrap();
                let segments = writer.finish().unwrap();
                return (segments, definition_record, state_node, credited);
            }
        }
        unreachable!("depth >= 0 always visits idx == 0")
    }

    #[test]
    fn verify_counter_handles_deep_tree_and_catches_mismatches_sum_violations_and_cycles() {
        const DEPTH: usize = 4_000;

        // 1. Deep counter tree verifies cleanly on a constrained 256 KiB stack.
        let (segments, def_record, state_root, credited) = write_counter_chain(DEPTH, None, None);
        let handle = std::thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(move || {
                super::verify_counter_index(
                    &segments,
                    def_record,
                    "/oak:index/counter",
                    state_root,
                    &credited,
                )
            })
            .expect("spawn constrained-stack thread");
        handle
            .join()
            .expect("deep counter verification must not overflow the stack")
            .expect("deep counter tree should verify cleanly");

        // 2. Credited-map mismatch on a deep node is caught.
        let (segments, def_record, state_root, mut credited) =
            write_counter_chain(200, None, Some(5));
        let mut deepest_path = String::new();
        for level in 0..200 {
            use std::fmt::Write as _;
            let _ = write!(deepest_path, "/n{level}");
        }
        credited.insert(deepest_path, 6);
        let mismatch_err = super::verify_counter_index(
            &segments,
            def_record,
            "/oak:index/counter",
            state_root,
            &credited,
        )
        .expect_err("mismatch must fail");
        assert!(
            mismatch_err
                .to_string()
                .contains("where the build credited it"),
            "unexpected error: {mismatch_err}"
        );

        // 3. Parent/child sum violation (own < children_total) is caught.
        let (segments, def_record, state_root, credited) = write_counter_chain(10, Some(5), None);
        let sum_err = super::verify_counter_index(
            &segments,
            def_record,
            "/oak:index/counter",
            state_root,
            &credited,
        )
        .expect_err("sum violation must fail");
        assert!(
            sum_err
                .to_string()
                .contains("which a credit that reaches every ancestor cannot produce"),
            "unexpected error: {sum_err}"
        );

        // 4. Ancestor RecordIdentifier cycle is rejected cleanly.
        let (segments, def_record, state_root, credited) = write_counter_chain(1, None, None);
        let def_node = crate::content::node::NodeState::new(&segments, def_record);
        let index_node = def_node
            .child_node(crate::index::INDEX_CONTENT_NODE_NAME)
            .unwrap()
            .unwrap();
        let mut seen = 0usize;
        let mut ancestors = std::collections::HashSet::new();
        ancestors.insert(index_node.record_identifier());
        let cycle_err = super::enter_counter_frame(
            index_node,
            Some(crate::content::node::NodeState::new(&segments, state_root)),
            String::new(),
            &credited,
            "/oak:index/counter",
            &mut seen,
            &mut ancestors,
        )
        .err()
        .expect("ancestor cycle must be rejected");
        assert!(
            cycle_err.to_string().contains("record cycle"),
            "unexpected error: {cycle_err}"
        );
    }
}
