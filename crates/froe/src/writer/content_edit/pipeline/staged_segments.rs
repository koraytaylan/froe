//! Segments written in memory over a read-only store: the dry run's
//! target, read back through the same provider interface as the store.
//!
//! Data segments — node, template, string and index records — stay in
//! memory. Bulk segments — binary content, up to 256 KiB each — go to a
//! spill file instead, so the dry run's memory is bounded by the node
//! records it writes, not by the size of the binaries in the batch, and
//! every stage after the content write still reads every byte back: the
//! index pass extracts text from a binary the batch set, and a later
//! commit's incremental Lucene session reads the index files an earlier
//! commit of the batch wrote (both a Lucene `:data` file and a binary
//! cross 256 KiB in ordinary batches).
//!
//! The spill file is created on the first bulk segment, in a directory of
//! its own under the system temporary directory, readable by the owner
//! only. On Unix both are unlinked as soon as the file is open, so nothing
//! outlives the process even if it is killed; elsewhere they are removed
//! when the staged segments are dropped.

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use crate::content::provider::SegmentProvider;
use crate::content::template::{Template, read_template};
use crate::content::value::read_string;
use crate::error::{Error, Result};
use crate::segment::identifier::SegmentIdentifier;
use crate::segment::parsed_segment::ParsedSegment;
use crate::segment::record::RecordIdentifier;
use crate::segment::view::{SegmentBytes, SegmentView};
use crate::writer::record_writer::SegmentSink;
use crate::writer::segment_builder::BuiltSegment;

type StagedSegment = (Arc<ParsedSegment>, Arc<Vec<u8>>);

/// How many spilled bulk segments are kept in memory once read back: a
/// binary or an index file is read front to back, so a few recent segments
/// serve the sequential reads without reading the same 256 KiB twice.
const READ_BACK_CACHE: usize = 4;

/// Segments written in memory over a read-only store, the bulk ones
/// spilled to a private temporary file.
pub(crate) struct StagedSegments<'base> {
    base: &'base dyn SegmentProvider,
    written: RwLock<HashMap<SegmentIdentifier, StagedSegment>>,
    spilled: Mutex<Option<Spill>>,
}

impl<'base> StagedSegments<'base> {
    pub(crate) fn new(base: &'base dyn SegmentProvider) -> Self {
        Self {
            base,
            written: RwLock::new(HashMap::new()),
            spilled: Mutex::new(None),
        }
    }

    /// How many segments are held in memory, and how many bulk segments
    /// were spilled to the temporary file.
    #[cfg(test)]
    pub(crate) fn counts(&self) -> (usize, usize) {
        (
            self.written
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .len(),
            self.spilled
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .map_or(0, |spill| spill.extents.len()),
        )
    }

    /// What was written, spilled segments read back, so a test can move it
    /// into a memory store and chain commits over it.
    #[cfg(test)]
    pub(crate) fn into_written(self) -> Vec<(SegmentIdentifier, Arc<ParsedSegment>, Vec<u8>)> {
        let mut segments: Vec<_> = self
            .written
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner)
            .into_iter()
            .map(|(identifier, (parsed, bytes))| {
                let bytes = Arc::try_unwrap(bytes).unwrap_or_else(|shared| shared.as_ref().clone());
                (identifier, parsed, bytes)
            })
            .collect();
        if let Some(mut spill) = self
            .spilled
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner)
        {
            let identifiers: Vec<SegmentIdentifier> = spill.order.clone();
            for identifier in identifiers {
                let (parsed, bytes) = spill
                    .read(identifier)
                    .expect("a spilled segment reads back")
                    .expect("a spilled segment is recorded");
                segments.push((identifier, parsed, bytes.as_ref().clone()));
            }
        }
        segments
    }

    /// The sink a [`crate::writer::record_writer::RecordWriter`] writes
    /// into.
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
            let mut spilled = self
                .staged
                .spilled
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let spill = match spilled.as_mut() {
                Some(spill) => spill,
                None => spilled.insert(Spill::create()?),
            };
            return spill.append(segment.identifier, &segment.bytes);
        }
        let parsed = Arc::new(ParsedSegment::parse(segment.identifier, &segment.bytes)?);
        self.staged
            .written
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(segment.identifier, (parsed, Arc::new(segment.bytes)));
        Ok(())
    }
}

impl SegmentProvider for StagedSegments<'_> {
    fn segment(&self, segment_identifier: SegmentIdentifier) -> Result<SegmentView<'_>> {
        if let Some((structure, bytes)) = self
            .written
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&segment_identifier)
        {
            return Ok(SegmentView {
                structure: Arc::clone(structure),
                bytes: SegmentBytes::Shared(Arc::clone(bytes)),
            });
        }
        if segment_identifier.is_bulk_segment()
            && let Some(spill) = self
                .spilled
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_mut()
            && let Some((structure, bytes)) = spill.read(segment_identifier)?
        {
            return Ok(SegmentView {
                structure,
                bytes: SegmentBytes::Shared(bytes),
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

/// The spill file: bulk segments appended, each found again by its
/// extent.
struct Spill {
    file: File,
    end: u64,
    extents: HashMap<SegmentIdentifier, (u64, usize)>,
    #[cfg(test)]
    order: Vec<SegmentIdentifier>,
    /// The most recently read segments, newest last.
    recent: VecDeque<(SegmentIdentifier, StagedSegment)>,
    /// The file and its directory, when they could not be unlinked while
    /// open: removed on drop.
    leftover: Option<(PathBuf, PathBuf)>,
}

impl Spill {
    /// A new spill file in a new owner-only directory under the system
    /// temporary directory.
    fn create() -> Result<Self> {
        let directory = private_directory()?;
        let path = directory.join("bulk-segments");
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = match options.open(&path) {
            Ok(file) => file,
            Err(error) => {
                let _ = std::fs::remove_dir(&directory);
                return Err(error.into());
            }
        };
        // Unlinked at once where an open file may be: the descriptor keeps
        // the bytes, and nothing is left behind however the process ends.
        let leftover = if std::fs::remove_file(&path).is_ok() {
            let _ = std::fs::remove_dir(&directory);
            None
        } else {
            Some((path, directory))
        };
        Ok(Self {
            file,
            end: 0,
            extents: HashMap::new(),
            #[cfg(test)]
            order: Vec::new(),
            recent: VecDeque::new(),
            leftover,
        })
    }

    fn append(&mut self, identifier: SegmentIdentifier, bytes: &[u8]) -> Result<()> {
        self.file.seek(SeekFrom::Start(self.end))?;
        self.file.write_all(bytes)?;
        self.extents.insert(identifier, (self.end, bytes.len()));
        #[cfg(test)]
        self.order.push(identifier);
        self.end += bytes.len() as u64;
        Ok(())
    }

    /// The spilled segment `identifier`, `None` when it was not spilled.
    fn read(&mut self, identifier: SegmentIdentifier) -> Result<Option<StagedSegment>> {
        if let Some((_, segment)) = self.recent.iter().find(|(id, _)| *id == identifier) {
            return Ok(Some(segment.clone()));
        }
        let Some(&(offset, length)) = self.extents.get(&identifier) else {
            return Ok(None);
        };
        self.file.seek(SeekFrom::Start(offset))?;
        let mut bytes = vec![0u8; length];
        self.file.read_exact(&mut bytes).map_err(|error| Error::InvalidFormat {
            details: format!("bulk segment {identifier} could not be read back from the dry run's spill file: {error}"),
        })?;
        let segment = (
            Arc::new(ParsedSegment::parse(identifier, &bytes)?),
            Arc::new(bytes),
        );
        if self.recent.len() == READ_BACK_CACHE {
            self.recent.pop_front();
        }
        self.recent.push_back((identifier, segment.clone()));
        Ok(Some(segment))
    }
}

impl Drop for Spill {
    fn drop(&mut self) {
        if let Some((path, directory)) = self.leftover.take() {
            let _ = std::fs::remove_file(path);
            let _ = std::fs::remove_dir(directory);
        }
    }
}

/// A new directory under the system temporary directory that only the
/// owner can enter, under a name no one could have prepared: created, not
/// reused, so a link planted in its place makes the creation fail.
fn private_directory() -> Result<PathBuf> {
    let mut random = [0u8; 16];
    crate::writer::identifier_generator::random_bytes(&mut random)?;
    let name = crate::sha256::lower_hex(&random);
    let directory = std::env::temp_dir().join(format!("froe-staged-{name}"));
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&directory)?;
    Ok(directory)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::writer::memory_segments::MemorySegments;

    #[test]
    fn a_spilled_bulk_segment_reads_back_and_leaves_no_file() {
        let base = MemorySegments::default();
        let staged = StagedSegments::new(&base);
        let identifiers: Vec<SegmentIdentifier> = (0..6)
            .map(|_| crate::writer::identifier_generator::new_bulk_segment_identifier())
            .collect();
        for (index, identifier) in identifiers.iter().enumerate() {
            let bytes = vec![u8::try_from(index).unwrap(); 256 * 1024];
            staged
                .sink()
                .write_segment(BuiltSegment {
                    identifier: *identifier,
                    bytes,
                    generation: crate::writer::content_edit::fixture::GENERATION,
                    referenced_segments: Vec::new(),
                    binary_reference_identifiers: Vec::new(),
                })
                .unwrap();
        }
        assert_eq!(staged.counts(), (0, 6));
        // Out of order, past the read-back cache, and again.
        for index in [5, 0, 3, 1, 2, 4, 0] {
            let view = staged.segment(identifiers[index]).unwrap();
            assert_eq!(view.bytes.len(), 256 * 1024);
            assert!(view.bytes.iter().all(|&byte| usize::from(byte) == index));
        }
        #[cfg(unix)]
        {
            let leftover = staged
                .spilled
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .leftover
                .is_some();
            assert!(!leftover, "the spill file was unlinked once open");
        }
    }
}
