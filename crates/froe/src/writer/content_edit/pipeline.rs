//! One batch, end to end, against any segment source: resolve, write the
//! content, run the hooks over what was written, maintain the synchronous
//! indexes, write their storage. Nothing is published here.
//!
//! The same sequence serves the lockless dry run — written into memory
//! over a read-only store ([`StagedSegments`]) — and the apply under the
//! lock, written into the store's fresh archives. Each writer is finished
//! before the next stage reads what it wrote, because a record can only be
//! read, or referenced by a later segment, once its segment is in the
//! store.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};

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
use crate::writer::content_edit::model::Operation;
use crate::writer::content_edit::problem::EditResult;
use crate::writer::content_edit::tree::{ContentChange, EditTree, WrittenBinary};
use crate::writer::record_writer::{RecordWriter, SegmentSink};
use crate::writer::segment_builder::BuiltSegment;

/// What a batch produced, before publication.
#[derive(Clone, Debug)]
pub struct StagedBatch {
    /// The head the batch was resolved against.
    pub head_before: RecordIdentifier,
    /// The super-root to publish; `None` when the batch changes nothing.
    pub head_after: Option<RecordIdentifier>,
    /// Every content change, in path order.
    pub changes: Vec<ContentChange>,
    /// The synchronous index deltas and the definitions left to lanes.
    pub index: IndexReport,
    /// The binaries written from files or inline content.
    pub binaries: Vec<WrittenBinary>,
}

/// Resolves, writes and checks `operations` over `head`. `new_writer`
/// opens a writer whose records `provider` can read once it is finished.
pub(crate) fn stage<Sink: SegmentSink>(
    provider: &dyn SegmentProvider,
    head: RecordIdentifier,
    operations: &[Operation],
    refuse_new_binaries: bool,
    new_writer: &mut dyn FnMut() -> Result<RecordWriter<Sink>>,
) -> EditResult<StagedBatch> {
    let mut tree = EditTree::new(provider, head)?;
    if refuse_new_binaries {
        tree.refuse_new_binaries();
    }
    for (index, operation) in operations.iter().enumerate() {
        tree.apply(index, operation)?;
    }
    let mut writer = new_writer()?;
    let Some(written) = tree.write(&mut writer)? else {
        writer.finish()?;
        return Ok(StagedBatch {
            head_before: head,
            head_after: None,
            changes: Vec::new(),
            index: IndexReport::default(),
            binaries: Vec::new(),
        });
    };
    writer.finish()?;
    drop(tree);

    Hooks::new(provider, written.root)?.check(&written.changes)?;

    let (index_tree, index) = maintain(provider, head, written.root, &written.changes)?;
    let mut writer = new_writer()?;
    let indexed = index_tree.write(&mut writer)?;
    writer.finish()?;
    let head_after = indexed.map_or(written.head, |indexed| indexed.head);
    Ok(StagedBatch {
        head_before: head,
        head_after: Some(head_after),
        changes: written.changes,
        index,
        binaries: written.binaries,
    })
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
