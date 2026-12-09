//! One batch, end to end, against any segment source: resolve, write the
//! content, run the hooks over what was written, maintain the synchronous
//! indexes, write their storage. Nothing is published here.
//!
//! A batch is cut at its save boundaries (`write-session-semantics.md`
//! §0): each segment — the transient operations between two boundaries, or
//! a `copy`, which commits on its own — is resolved over the head the
//! previous segment committed, written, checked by the hooks and indexed
//! exactly as an Oak commit would be, and its result is the next segment's
//! base. A segment Oak's commit would fail refuses the whole batch. The
//! last segment's head is the one the caller publishes, so the batch is
//! still one head move.
//!
//! The same sequence serves the lockless dry run — written into memory
//! over a read-only store ([`StagedSegments`]) — and the apply under the
//! lock, written into the store's fresh archives. Each writer is finished
//! before the next stage reads what it wrote, because a record can only be
//! read, or referenced by a later segment, once its segment is in the
//! store.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::sync::{Arc, RwLock};

use crate::content::node::NodeState;
use crate::content::provider::SegmentProvider;
use crate::content::template::{Template, read_template};
use crate::content::value::read_string;
use crate::error::Result;
use crate::segment::identifier::SegmentIdentifier;
use crate::segment::parsed_segment::ParsedSegment;
use crate::segment::record::RecordIdentifier;
use crate::segment::view::{SegmentBytes, SegmentView};
use crate::writer::content_edit::hooks::Hooks;
use crate::writer::content_edit::index_maintenance::{IndexReport, maintain};
use crate::writer::content_edit::model::{ContentPath, Operation, save_segments};
use crate::writer::content_edit::problem::EditResult;
use crate::writer::content_edit::session::values::{GeneratedValue, SessionValues};
use crate::writer::content_edit::tree::{
    ChangeScope, CommitWrites, ContentChange, DataStore, EditTree, WrittenBinary, commit_writes,
};
use crate::writer::record_writer::{RecordWriter, SegmentSink};
use crate::writer::segment_builder::BuiltSegment;

/// What a batch produced, before publication.
#[derive(Clone, Debug)]
pub struct StagedBatch {
    /// The head the batch was resolved against.
    pub head_before: RecordIdentifier,
    /// The super-root to publish; `None` when the batch changes nothing.
    pub head_after: Option<RecordIdentifier>,
    /// Every content change from `head_before` to `head_after`, in path
    /// order: across save boundaries, each path once, with its record
    /// before the batch and after it.
    pub changes: Vec<ContentChange>,
    /// The synchronous index deltas and the definitions left to lanes.
    pub index: IndexReport,
    /// The binaries written from files or inline content.
    pub binaries: Vec<WrittenBinary>,
    /// Every value the session or a commit generated — identifiers, times,
    /// the user id, counter values — in the order they were drawn.
    pub generated: Vec<GeneratedValue>,
}

/// Where a batch's new binary content goes (`write-registration-and-blobs.md`
/// §6.2, §6.5).
#[derive(Clone, Copy, Debug)]
pub(crate) enum NewBinaries<'data_store> {
    /// Into segments: the store shows no external blob store.
    Segments,
    /// Nowhere: the store uses an external blob store and none is named,
    /// so new binary content is refused (**R-external-blob-store**).
    Refused,
    /// From 16 512 bytes on, into this `FileDataStore`.
    DataStore(&'data_store DataStore),
}

/// Resolves, writes and checks `operations` over `head`, segment by
/// segment, with the session's user and clock from `session`. `new_writer`
/// opens a writer whose records `provider` can read once it is finished.
pub(crate) fn stage<Sink: SegmentSink>(
    provider: &dyn SegmentProvider,
    head: RecordIdentifier,
    operations: &[Operation],
    new_binaries: NewBinaries<'_>,
    session: &SessionValues,
    new_writer: &mut dyn FnMut() -> Result<RecordWriter<Sink>>,
) -> EditResult<StagedBatch> {
    let batch = Batch {
        provider,
        head,
        operations,
        new_binaries,
        session,
    };
    let mut base = head;
    let mut commits = Vec::new();
    for segment in save_segments(operations) {
        if let Some(commit) = batch.commit_segment(base, segment, new_writer)? {
            base = commit.head;
            commits.push(commit);
        }
    }
    batch.combine(base, commits)
}

/// The batch being staged.
struct Batch<'batch> {
    provider: &'batch dyn SegmentProvider,
    head: RecordIdentifier,
    operations: &'batch [Operation],
    new_binaries: NewBinaries<'batch>,
    session: &'batch SessionValues,
}

/// What one segment's commit wrote.
struct SegmentCommit {
    head: RecordIdentifier,
    changes: Vec<ContentChange>,
    index: IndexReport,
    binaries: Vec<WrittenBinary>,
    generated: Vec<GeneratedValue>,
}

impl Batch<'_> {
    /// One Oak commit: the `segment`'s operations over `base`, written,
    /// checked by the hooks, completed by the editors' own writes, with the
    /// synchronous indexes maintained. `None` when the segment changes
    /// nothing.
    fn commit_segment<Sink: SegmentSink>(
        &self,
        base: RecordIdentifier,
        segment: Range<usize>,
        new_writer: &mut dyn FnMut() -> Result<RecordWriter<Sink>>,
    ) -> EditResult<Option<SegmentCommit>> {
        let provider = self.provider;
        let mut tree = EditTree::new(provider, base)?;
        tree.set_batch_head(self.head);
        tree.set_session_values(self.session.clone());
        if matches!(self.new_binaries, NewBinaries::Refused) {
            tree.refuse_new_binaries();
        }
        for index in segment {
            tree.apply(index, &self.operations[index])?;
        }
        let mut generated = tree.take_generated();
        let mut writer = new_writer()?;
        let data_store = match self.new_binaries {
            NewBinaries::DataStore(data_store) => Some(data_store),
            NewBinaries::Segments | NewBinaries::Refused => None,
        };
        let Some(written) = tree.write_with_data_store(&mut writer, data_store)? else {
            writer.finish()?;
            return Ok(None);
        };
        writer.finish()?;
        drop(tree);

        let defaults = Hooks::new(provider, written.root)?.check(&written.changes)?;

        let mut values = self.session.clone();
        let mut writer = new_writer()?;
        let rewritten = commit_writes(
            provider,
            written.head,
            written.root,
            &CommitWrites {
                defaults: &defaults,
                changes: &written.changes,
            },
            &mut values,
            &mut writer,
        )?;
        writer.finish()?;
        generated.extend(values.take_log());
        let (head, root, changes) = match rewritten {
            Some(rewritten) => {
                let changes = net_changes(
                    provider,
                    base,
                    rewritten.head,
                    &[&written.changes, &rewritten.changes],
                )?;
                (rewritten.head, rewritten.root, changes)
            }
            None => (written.head, written.root, written.changes),
        };

        let mut index_values = self.session.clone();
        let (index_tree, index) = maintain(
            provider,
            base,
            root,
            &changes,
            &mut index_values,
            new_writer,
        )?;
        generated.extend(index_values.take_log());
        let mut writer = new_writer()?;
        let indexed = index_tree.write(&mut writer)?;
        writer.finish()?;
        Ok(Some(SegmentCommit {
            head: indexed.map_or(head, |indexed| indexed.head),
            changes,
            index,
            binaries: written.binaries,
            generated,
        }))
    }

    /// The batch's result from its segments' commits, `head_after` the
    /// last one's head.
    fn combine(
        &self,
        head_after: RecordIdentifier,
        commits: Vec<SegmentCommit>,
    ) -> EditResult<StagedBatch> {
        let mut staged = StagedBatch {
            head_before: self.head,
            head_after: None,
            changes: Vec::new(),
            index: IndexReport::default(),
            binaries: Vec::new(),
            generated: Vec::new(),
        };
        if commits.is_empty() {
            return Ok(staged);
        }
        staged.head_after = Some(head_after);
        staged.changes = if commits.len() == 1 {
            commits[0].changes.clone()
        } else {
            let lists: Vec<&[ContentChange]> = commits
                .iter()
                .map(|commit| commit.changes.as_slice())
                .collect();
            net_changes(self.provider, self.head, head_after, &lists)?
        };
        for commit in commits {
            absorb_index_report(&mut staged.index, commit.index);
            staged.binaries.extend(commit.binaries);
            staged.generated.extend(commit.generated);
        }
        Ok(staged)
    }
}

/// The changes several successive commits make, as one change list from
/// `head_before` to `head_after`: every path any commit changed, a subtree
/// change subsuming the changes below it, each with the record the path
/// held before the first commit and holds after the last, in path order.
/// A path that ends where it began is dropped.
pub(crate) fn net_changes(
    provider: &dyn SegmentProvider,
    head_before: RecordIdentifier,
    head_after: RecordIdentifier,
    lists: &[&[ContentChange]],
) -> Result<Vec<ContentChange>> {
    let mut scopes: BTreeMap<String, (ContentPath, ChangeScope)> = BTreeMap::new();
    for change in lists.iter().flat_map(|list| list.iter()) {
        scopes
            .entry(change.path.as_str().to_owned())
            .and_modify(|(_, scope)| {
                if change.scope == ChangeScope::Subtree {
                    *scope = ChangeScope::Subtree;
                }
            })
            .or_insert_with(|| (change.path.clone(), change.scope));
    }
    let subtrees: Vec<ContentPath> = scopes
        .values()
        .filter(|(_, scope)| *scope == ChangeScope::Subtree)
        .map(|(path, _)| path.clone())
        .collect();
    let root_before = content_root(provider, head_before)?;
    let root_after = content_root(provider, head_after)?;
    let mut changes = Vec::new();
    for (path, scope) in scopes.into_values() {
        if subtrees
            .iter()
            .any(|subtree| *subtree != path && path.is_same_or_descendant_of(subtree))
        {
            continue;
        }
        let before = crate::writer::content_edit::snapshot::node_at(root_before, &path)?
            .map(|node| node.record_identifier());
        let after = crate::writer::content_edit::snapshot::node_at(root_after, &path)?
            .map(|node| node.record_identifier());
        if before != after {
            changes.push(ContentChange {
                path,
                before,
                after,
                scope,
            });
        }
    }
    Ok(changes)
}

fn content_root(provider: &dyn SegmentProvider, head: RecordIdentifier) -> Result<NodeState<'_>> {
    NodeState::new(provider, head)
        .child_node("root")?
        .ok_or_else(|| crate::error::Error::InvalidFormat {
            details: "the super-root has no \"root\" child node".to_owned(),
        })
}

/// Folds a later commit's index report into the batch's: each
/// definition's entries in commit order, the lane and skip lists merged.
fn absorb_index_report(batch: &mut IndexReport, later: IndexReport) {
    for delta in later.maintained {
        match batch
            .maintained
            .iter_mut()
            .find(|existing| existing.path == delta.path)
        {
            Some(existing) => {
                existing.removed.extend(delta.removed);
                existing.added.extend(delta.added);
            }
            None => batch.maintained.push(delta),
        }
    }
    batch.on_lane.extend(later.on_lane);
    batch.on_lane.sort();
    batch.on_lane.dedup();
    batch.skipped.extend(later.skipped);
    batch.skipped.sort();
    batch.skipped.dedup();
    batch.rebuilt.extend(later.rebuilt);
    batch.actions.extend(later.actions);
}

type StagedSegment = (Arc<ParsedSegment>, Arc<Vec<u8>>);

/// Segments written in memory over a read-only store: the dry run's
/// target, read back through the same provider interface as the store.
///
/// Bulk segments — binary content, up to 256 KiB each — are counted and
/// dropped rather than kept: no stage after the content write reads binary
/// bytes (a binary contributes no index key, and its length lives in the
/// data segment's value record), so the dry run's memory is bounded by the
/// node records it writes, not by the size of the binaries in the batch.
pub(crate) struct StagedSegments<'base> {
    base: &'base dyn SegmentProvider,
    written: RwLock<HashMap<SegmentIdentifier, StagedSegment>>,
    discarded: RwLock<HashSet<SegmentIdentifier>>,
}

impl<'base> StagedSegments<'base> {
    pub(crate) fn new(base: &'base dyn SegmentProvider) -> Self {
        Self {
            base,
            written: RwLock::new(HashMap::new()),
            discarded: RwLock::new(HashSet::new()),
        }
    }

    /// How many segments are held in memory, and how many bulk segments
    /// were written and dropped.
    #[cfg(test)]
    pub(crate) fn counts(&self) -> (usize, usize) {
        (
            self.written
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .len(),
            self.discarded
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .len(),
        )
    }

    /// What was written, so a test can move it into a memory store and
    /// chain commits over it.
    #[cfg(test)]
    pub(crate) fn into_written(self) -> Vec<(SegmentIdentifier, Arc<ParsedSegment>, Vec<u8>)> {
        self.written
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .into_iter()
            .map(|(identifier, (parsed, bytes))| {
                let bytes = Arc::try_unwrap(bytes).unwrap_or_else(|shared| shared.as_ref().clone());
                (identifier, parsed, bytes)
            })
            .collect()
    }

    /// The sink a [`RecordWriter`] writes into.
    pub(crate) fn sink(&self) -> StagedSink<'_, 'base> {
        StagedSink { staged: self }
    }
}

/// Writes into [`StagedSegments`].
pub(crate) struct StagedSink<'staged, 'base> {
    staged: &'staged StagedSegments<'base>,
}

impl SegmentSink for StagedSink<'_, '_> {
    fn write_segment(&mut self, segment: BuiltSegment) -> Result<()> {
        if segment.identifier.is_bulk_segment() {
            self.staged
                .discarded
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(segment.identifier);
            return Ok(());
        }
        let parsed = Arc::new(ParsedSegment::parse(segment.identifier, &segment.bytes)?);
        self.staged
            .written
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(segment.identifier, (parsed, Arc::new(segment.bytes)));
        Ok(())
    }
}

impl SegmentProvider for StagedSegments<'_> {
    fn segment(&self, segment_identifier: SegmentIdentifier) -> Result<SegmentView<'_>> {
        if let Some((structure, bytes)) = self
            .written
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&segment_identifier)
        {
            return Ok(SegmentView {
                structure: Arc::clone(structure),
                bytes: SegmentBytes::Shared(Arc::clone(bytes)),
            });
        }
        if self
            .discarded
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&segment_identifier)
        {
            return Err(crate::error::Error::InvalidFormat {
                details: format!(
                    "binary segment {segment_identifier} was written by the dry run and not kept \
                     in memory"
                ),
            });
        }
        self.base.segment(segment_identifier)
    }

    fn string(&self, record_identifier: RecordIdentifier) -> Result<Arc<str>> {
        read_string(self, record_identifier).map(Arc::from)
    }

    fn template(&self, record_identifier: RecordIdentifier) -> Result<Arc<Template>> {
        read_template(self, record_identifier).map(Arc::new)
    }
}
