//! Block-tree terms and postings for search: seek-exact, seek-ceil and
//! ordered `next` with `docFreq` and `totalTermFreq`; postings with
//! frequencies, live-document filtering and `advance`; positions, payload
//! and offset lengths; per-field `docCount` and summed statistics.
//!
//! Task 1340 (`read-terms-and-postings`) of plan 0013 fills it, to QI §5.13
//! gaps 2–4 and 8 and `docs/analysis/lucene-4-7-codec.md` §6 and §7.
//!
//! [`SegmentTerms`] is Lucene's `BlockTreeTermsReader` with its
//! `Lucene41PostingsReader`, opened once per segment: every `.tim` field
//! directory and every `.doc` format table, checked as their constructors
//! check them. [`FieldTerms`] is one field's `Terms` — its statistics and a
//! [`block_tree::BlockTreeTermsEnum`] — and the enum hands out
//! [`postings::SegmentPostings`], which skip the segment's deleted
//! documents because `Weight::scorer` passes no `acceptDocs` (plan 0013
//! STATUS, from 1305).
//!
//! The formats are the ones froe's writer writes and its whole-segment
//! decoder (`segment_reader::postings`) and `term_lookup` read; this is the
//! random-access shape a search needs, read through
//! `search::reader::segment::SegmentFiles` rather than whole files in
//! memory. The terms index (`.tip`) is not read: a field's root block is in
//! its directory entry, a sub-block's first block is its entry's backward
//! pointer, and a floor block's followers are written right after it, so
//! every seek walks blocks from the root. The answers are the ones the
//! transducer gives; only the number of blocks read differs. Likewise the
//! skip list (§6.6) is not read: `advance` steps through the documents,
//! which QI §5.13 gap 2 notes is correct and only slower.
//!
//! Every size and count a file supplies is checked against the file before
//! it drives an allocation, and every walk is bounded; corrupt input is a
//! [`SearchError`], never a panic.

#![allow(
    dead_code,
    reason = "the terms reader of plan 0013; the leaf view (1342) and the multi-term rewrite \
              (1345) are its callers"
)]

pub(crate) mod block_tree;
pub(crate) mod postings;
#[cfg(test)]
mod tests;

use crate::index::lucene::codec::postings::IndexOptions;
use crate::index::lucene::search::api::SearchError;
use crate::index::lucene::search::reader::segment::SegmentReader;
use crate::index::lucene::search::reader::segment::field_infos::{
    has_frequencies, has_offsets, has_payloads, has_positions, index_options,
};
use crate::index::lucene::segment_reader::ReadFieldInfo;

use block_tree::{BlockTreeTermsEnum, FieldEntry, PostingsFiles};

/// `Lucene41PostingsFormat.BLOCK_SIZE`: documents and positions per packed
/// block (`lucene-4-7-codec.md` §6).
pub(crate) const BLOCK_SIZE: usize = 128;

/// One field's `Terms` statistics, as the `.tim` field directory records
/// them (`lucene-4-7-codec.md` §7.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FieldStatistics {
    /// `size()`: the number of distinct terms.
    pub(crate) size: i64,
    /// `getSumTotalTermFreq()`: every term's `totalTermFreq` summed, `-1`
    /// for a `DOCS_ONLY` field.
    pub(crate) sum_total_term_freq: i64,
    /// `getSumDocFreq()`: every term's `docFreq` summed.
    pub(crate) sum_doc_freq: i64,
    /// `getDocCount()`: the documents holding at least one term of the
    /// field, deleted documents included.
    pub(crate) doc_count: i32,
}

/// The shape a field's term metadata and postings take: what
/// `Lucene41PostingsReader` derives from the field's `FieldInfo` and the
/// directory's `longsSize`.
#[derive(Clone, Copy, Debug)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "the field's flags, as Lucene41PostingsReader reads them"
)]
pub(crate) struct TermShape {
    /// Frequencies are recorded (anything but `DOCS_ONLY`).
    pub(crate) frequencies: bool,
    /// Positions are recorded.
    pub(crate) positions: bool,
    /// Offsets are recorded.
    pub(crate) offsets: bool,
    /// Payloads are recorded (`FieldInfo.hasPayloads()`).
    pub(crate) payloads: bool,
    /// `longsSize`: the metadata longs per term.
    pub(crate) long_count: usize,
}

impl TermShape {
    /// The shape of `field`, with `long_count` from its directory entry.
    pub(crate) fn of(field: &ReadFieldInfo, long_count: usize) -> Self {
        Self {
            frequencies: has_frequencies(field),
            positions: has_positions(field),
            offsets: has_offsets(field),
            payloads: has_payloads(field),
            long_count,
        }
    }

    /// How many metadata longs `Lucene41PostingsWriter.setField` asks for:
    /// the document pointer, the position pointer with positions, and the
    /// payload pointer with payloads or offsets.
    pub(crate) const fn longs_needed(&self) -> usize {
        if !self.positions {
            1
        } else if self.payloads || self.offsets {
            3
        } else {
            2
        }
    }
}

/// A segment's terms dictionaries and postings files, opened:
/// `BlockTreeTermsReader` and `Lucene41PostingsReader` for every postings
/// format the segment's files carry (one, `Lucene41`, under each codec Oak
/// writes; the per-field suffix `_Lucene41_0` under `Lucene46`).
#[derive(Debug)]
pub(crate) struct SegmentTerms {
    files: Vec<PostingsFiles>,
    fields: Vec<FieldEntry>,
}

impl SegmentTerms {
    /// Opens the terms of `segment`: every `.tim` file's headers and field
    /// directory, and the headers and `ForUtil` table of the `.doc`, `.pos`
    /// and `.pay` beside it.
    ///
    /// # Errors
    ///
    /// A missing or malformed file, a field the directory lists twice or
    /// the segment does not know, or statistics Lucene's constructor
    /// refuses.
    pub(crate) fn open(segment: &SegmentReader<'_>) -> Result<Self, SearchError> {
        let stems: Vec<String> = segment
            .files()
            .names()
            .into_iter()
            .filter_map(|name| name.strip_suffix(".tim"))
            .map(str::to_owned)
            .collect();
        let mut files = Vec::with_capacity(stems.len());
        let mut fields: Vec<FieldEntry> = Vec::new();
        for stem in stems {
            let at = files.len();
            let postings = PostingsFiles::open(segment, &stem)?;
            for entry in block_tree::read_directory(segment, &postings, at)? {
                if fields.iter().any(|known| known.number == entry.number) {
                    return Err(SearchError::Corrupt(format!(
                        "duplicate field: {} in segment {}",
                        entry.number,
                        segment.name()
                    )));
                }
                fields.push(entry);
            }
            files.push(postings);
        }
        Ok(Self { files, fields })
    }

    /// `Fields.terms(field)`: the field's terms, or `None` when the segment
    /// indexed no term of it.
    pub(crate) fn terms<'a>(
        &'a self,
        segment: &'a SegmentReader<'a>,
        field: &str,
    ) -> Option<FieldTerms<'a>> {
        let info = segment.field_infos().by_name(field)?;
        let entry = self
            .fields
            .iter()
            .find(|entry| entry.number == info.info.number)?;
        Some(FieldTerms {
            segment,
            info,
            entry,
            files: &self.files[entry.files],
        })
    }

    /// The numbers of the fields with terms, in directory order.
    pub(crate) fn field_numbers(&self) -> impl Iterator<Item = i32> + '_ {
        self.fields.iter().map(|entry| entry.number)
    }
}

/// One field's `Terms` in one segment.
#[derive(Clone, Copy)]
pub(crate) struct FieldTerms<'a> {
    segment: &'a SegmentReader<'a>,
    info: &'a ReadFieldInfo,
    entry: &'a FieldEntry,
    files: &'a PostingsFiles,
}

impl<'a> FieldTerms<'a> {
    /// The field's statistics.
    pub(crate) const fn statistics(&self) -> FieldStatistics {
        self.entry.statistics
    }

    /// The field's `.fnm` record.
    pub(crate) const fn field(&self) -> &'a ReadFieldInfo {
        self.info
    }

    /// `FieldInfo.getIndexOptions()`.
    pub(crate) fn index_options(&self) -> Option<IndexOptions> {
        index_options(self.info)
    }

    /// `hasFreqs()`.
    pub(crate) fn has_frequencies(&self) -> bool {
        has_frequencies(self.info)
    }

    /// `hasPositions()`.
    pub(crate) fn has_positions(&self) -> bool {
        has_positions(self.info)
    }

    /// `hasOffsets()`.
    pub(crate) fn has_offsets(&self) -> bool {
        has_offsets(self.info)
    }

    /// `hasPayloads()`.
    pub(crate) fn has_payloads(&self) -> bool {
        has_payloads(self.info)
    }

    /// `iterator(null)`: an enum positioned before the first term.
    ///
    /// # Errors
    ///
    /// The `.tim` file cannot be opened.
    pub(crate) fn iterator(&self) -> Result<BlockTreeTermsEnum<'a>, SearchError> {
        BlockTreeTermsEnum::new(self.segment, self.info, self.entry, self.files)
    }
}
