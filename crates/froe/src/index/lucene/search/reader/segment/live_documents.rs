//! A segment's live documents: `SegmentReader.getLiveDocs()`, the
//! `Lucene40LiveDocsFormat` `BitVector` its commit entry's deletion
//! generation names, or `null` when the generation is `-1` (QI §5.1).
//!
//! The `.del` parser is `segment_reader`'s. The file sits beside the
//! segment, never inside its compound file, and is read whole: it holds a
//! bit per document at most.

use super::{SearchDirectory, from_lucene, from_record};
use crate::index::lucene::read::Reader;
use crate::index::lucene::search::api::SearchError;
use crate::index::lucene::segment_reader::read_live_bits;
use crate::index::lucene::segments::SegmentEntry;

/// The live bits of one segment: `BitVector`'s bytes, document `n` at bit
/// `n % 8` of byte `n / 8`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LiveDocuments {
    bits: Option<Vec<u8>>,
}

impl LiveDocuments {
    /// Every document live: a segment without deletions.
    pub(crate) const fn all() -> Self {
        Self { bits: None }
    }

    /// The bits, set when live.
    pub(crate) const fn from_bits(bits: Vec<u8>) -> Self {
        Self { bits: Some(bits) }
    }

    /// Reads the deletions file `entry` names, if any.
    ///
    /// # Errors
    ///
    /// A deletions file that is absent, unreadable or malformed, or one
    /// longer than a bit per document could need.
    pub(crate) fn read(
        directory: &dyn SearchDirectory,
        entry: &SegmentEntry,
    ) -> Result<Self, SearchError> {
        if entry.deletion_generation < -1 {
            return Err(SearchError::Corrupt(format!(
                "segment {} has deletion generation {}",
                entry.name, entry.deletion_generation
            )));
        }
        let Some(name) = entry.deletions_file_name() else {
            return Ok(Self::all());
        };
        let file = directory.open_file(&name)?;
        // The header, the size, the count and a byte per eight documents —
        // or, sparse, at most a gap and a byte per eight — so anything
        // longer is not this segment's.
        let document_count = u64::try_from(entry.info.document_count).unwrap_or(0);
        let bound = 64 + 6 * document_count.div_ceil(8);
        if file.length() > bound {
            return Err(SearchError::Corrupt(format!(
                "{name} is {} bytes for {document_count} documents",
                file.length()
            )));
        }
        let mut reader = Reader::new(file.reader(), name.clone(), file.length());
        let length = usize::try_from(file.length()).unwrap_or(usize::MAX);
        let bytes = reader.read_exact(length).map_err(from_lucene)?;
        let bits = read_live_bits(&name, &bytes, entry.info.document_count)
            .map_err(|error| from_record(&error))?;
        Ok(Self::from_bits(bits))
    }

    /// Whether `doc` is live; a document past the bits is not.
    pub(crate) fn is_live(&self, doc: i32) -> bool {
        match &self.bits {
            None => true,
            Some(bits) => usize::try_from(doc)
                .ok()
                .and_then(|at| bits.get(at / 8).map(|byte| byte & (1 << (at % 8)) != 0))
                .unwrap_or(false),
        }
    }

    /// Whether the segment has deletions (`getLiveDocs() != null`).
    pub(crate) const fn has_deletions(&self) -> bool {
        self.bits.is_some()
    }

    /// The bits, `None` without deletions.
    pub(crate) fn bits(&self) -> Option<&[u8]> {
        self.bits.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_deletions_means_every_document_is_live() {
        let live = LiveDocuments::all();
        assert!(!live.has_deletions());
        assert!(live.is_live(0) && live.is_live(1 << 20));
    }

    #[test]
    fn bits_answer_per_document_and_nothing_past_them() {
        let live = LiveDocuments::from_bits(vec![0b0000_0101]);
        assert!(live.has_deletions());
        assert_eq!(
            (0..10).map(|doc| live.is_live(doc)).collect::<Vec<_>>(),
            [
                true, false, true, false, false, false, false, false, false, false
            ]
        );
        assert!(!live.is_live(-1));
    }
}
