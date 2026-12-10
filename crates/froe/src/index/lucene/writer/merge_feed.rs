//! What `SegmentMerger` feeds the codec's consumers, fed to this writer
//! instead of inverted documents: the merged field infos, every live
//! document's stored fields (or whole compressed chunks), its postings,
//! doc values and norms, renumbered.
//!
//! Lucene's merge goes through the same consumers a flush does, so a
//! merged segment is the segment a flush of the same per-document data
//! writes — with the one exception of the compressed stored fields'
//! bulk chunk copy, which [`LuceneIndexWriter::copy_stored_chunk`]
//! reproduces.

use std::collections::BTreeMap;

use crate::error::{Error, Result};
use crate::external_sort::SortedRuns;
use crate::index::lucene::codec::field_infos::DocValuesType;
use crate::index::lucene::codec::postings::IndexOptions;
use crate::index::lucene::codec::segment_info::SegmentDirectory;
use crate::index::lucene::writer::codec::AnyStoredFieldsWriter;
use crate::index::lucene::writer::inverted::{FieldState, PostingPosition, PostingRecord};
use crate::index::lucene::writer::{DocValue, LuceneIndexWriter, StoredValue, borrow_stored};

/// One field of the merged `FieldInfos`.
#[derive(Clone, Debug)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "the flags of Lucene's FieldInfo, as SegmentMerger merges them"
)]
pub struct MergedFieldInfo {
    /// Its name.
    pub name: String,
    /// Its index-wide number.
    pub number: i32,
    /// `isIndexed`.
    pub indexed: bool,
    /// Its index options, the least any segment had.
    pub options: IndexOptions,
    /// `omitsNorms`, sticky.
    pub omit_norms: bool,
    /// Its doc-values type.
    pub doc_values: Option<DocValuesType>,
    /// Whether some segment gave it norms.
    pub norms: bool,
    /// `storePayloads`, sticky.
    pub payloads: bool,
}

/// One live document's postings for one term.
#[derive(Clone, Debug)]
pub struct MergedPosting {
    /// The field's number.
    pub field: i32,
    /// The term.
    pub term: Vec<u8>,
    /// Its frequency.
    pub frequency: i32,
    /// `(position, start offset, end offset, payload)`, a payload only
    /// where one is not empty.
    pub positions: Vec<(i32, i32, i32, Option<Vec<u8>>)>,
}

impl<Directory: SegmentDirectory> LuceneIndexWriter<Directory> {
    /// Declares the merged segment's fields, in `FieldInfos` order, before
    /// any document.
    ///
    /// # Errors
    ///
    /// A field declared twice.
    pub fn declare_merged_fields(&mut self, fields: &[MergedFieldInfo]) -> Result<()> {
        for field in fields {
            if self.by_name.contains_key(&field.name) {
                return Err(Error::InvalidFormat {
                    details: format!("merged field {} declared twice", field.name),
                });
            }
            let mut state = FieldState {
                name: field.name.clone(),
                number: field.number,
                indexed: field.indexed,
                options: field.options,
                omit_norms: field.omit_norms,
                doc_values: field.doc_values,
                visited_documents: 0,
                emitted_documents: 0,
                numeric: None,
                values: None,
                norms: None,
                payloads_seen: field.payloads,
                store_payloads: field.payloads,
            };
            // A field the merged infos give norms or numeric values to
            // gets them for every document, even when no live document
            // carried one.
            if field.norms && field.indexed && !field.omit_norms {
                state.norms = Some(SortedRuns::new(
                    self.field_runs(field.number, "norms"),
                    self.budget.clone(),
                ));
            }
            if field.doc_values == Some(DocValuesType::Numeric) {
                state.numeric = Some(SortedRuns::new(
                    self.field_runs(field.number, "numeric"),
                    self.budget.clone(),
                ));
            }
            self.fields.push(state);
            self.by_name
                .insert(field.name.clone(), self.fields.len() - 1);
        }
        Ok(())
    }

    /// Opens the stored-fields writer, as the first document would.
    fn open_stored(&mut self) -> Result<()> {
        if self.stored.is_none() {
            let data = self.temporary("fdt")?;
            let index = self.temporary("fdx")?;
            self.stored = Some(AnyStoredFieldsWriter::new(self.codec, data, index)?);
        }
        Ok(())
    }

    /// Whether the compressed stored-fields writer sits at a chunk
    /// boundary, and its chunk size; `None` for an uncompressed format.
    ///
    /// # Errors
    ///
    /// A failed temporary file.
    pub fn stored_chunk_state(&mut self) -> Result<Option<(bool, usize)>> {
        self.open_stored()?;
        Ok(match self.stored.as_ref() {
            Some(AnyStoredFieldsWriter::Compressing(writer)) => {
                Some((writer.at_chunk_boundary(), writer.chunk_size()))
            }
            _ => None,
        })
    }

    /// Copies one compressed chunk verbatim; its documents must then be
    /// added with [`Self::add_merged_document`] and `stored: None`.
    ///
    /// # Errors
    ///
    /// An uncompressed format, or a failed write.
    pub fn copy_stored_chunk(
        &mut self,
        field_counts: &[u32],
        lengths: &[u32],
        compressed: &[u8],
    ) -> Result<()> {
        self.open_stored()?;
        match self.stored.as_mut() {
            Some(AnyStoredFieldsWriter::Compressing(writer)) => {
                writer.copy_chunk(field_counts, lengths, compressed)
            }
            _ => Err(Error::InvalidFormat {
                details: "only a compressed stored-fields format copies chunks".to_owned(),
            }),
        }
    }

    /// Adds one live document of a merge: its stored fields (`None` when
    /// a copied chunk already holds them), its postings, doc values and
    /// norms, each keyed by field number.
    ///
    /// # Errors
    ///
    /// A field not declared, or a failed write.
    pub fn add_merged_document(
        &mut self,
        stored: Option<&[(i32, StoredValue)]>,
        postings: Vec<MergedPosting>,
        values: &BTreeMap<i32, DocValue>,
        norms: &BTreeMap<i32, u8>,
    ) -> Result<()> {
        let document = self.document_count;
        if let Some(stored) = stored {
            self.open_stored()?;
            let writer = self.stored.as_mut().ok_or_else(|| Error::InvalidFormat {
                details: "the stored-fields writer did not open".to_owned(),
            })?;
            writer.start_document(stored.len())?;
            for (number, value) in stored {
                writer.write_field(*number, borrow_stored(value))?;
            }
            writer.finish_document()?;
        }
        let mut index_of_number: BTreeMap<i32, usize> = BTreeMap::new();
        for (index, field) in self.fields.iter().enumerate() {
            index_of_number.insert(field.number, index);
        }
        let lookup = |number: &i32| {
            index_of_number
                .get(number)
                .copied()
                .ok_or_else(|| Error::InvalidFormat {
                    details: format!("merged field number {number} was never declared"),
                })
        };
        let mut visited: Vec<usize> = Vec::new();
        for posting in postings {
            let index = lookup(&posting.field)?;
            if !visited.contains(&index) {
                visited.push(index);
                self.fields[index].visited_documents += 1;
            }
            self.postings.push(PostingRecord {
                field_order: super::inverted::field_order_key(&self.fields[index].name),
                field: posting.field,
                term: posting.term,
                document,
                frequency: posting.frequency,
                positions: posting
                    .positions
                    .into_iter()
                    .map(
                        |(position, start_offset, end_offset, payload)| PostingPosition {
                            position,
                            start_offset,
                            end_offset,
                            payload,
                        },
                    )
                    .collect(),
            })?;
        }
        let mut by_index_values = BTreeMap::new();
        for (number, value) in values {
            by_index_values.insert(lookup(number)?, value.clone());
        }
        let mut by_index_norms = BTreeMap::new();
        for (number, norm) in norms {
            by_index_norms.insert(lookup(number)?, *norm);
        }
        self.flush_document_streams(document, &by_index_norms, &by_index_values)?;
        self.document_count = document
            .checked_add(1)
            .ok_or_else(|| Error::InvalidFormat {
                details: "a segment holds fewer documents than an int can count".to_owned(),
            })?;
        Ok(())
    }
}
