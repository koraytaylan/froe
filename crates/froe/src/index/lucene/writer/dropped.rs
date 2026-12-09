//! A document Lucene numbers and then drops.
//!
//! Lucene 4.7.2 `DocFieldProcessor.processDocument` walks a document's
//! fields once before inverting any: each goes through
//! `FieldInfos.Builder.addOrUpdate`, which assigns or reconciles its field
//! number, and then `TwoStoredFieldsConsumers.addField`, whose
//! `DocValuesProcessor` takes its doc value there and then. A field whose
//! doc-value type differs from the segment's throws
//! `IllegalArgumentException` from `addOrUpdate`. That exception is not
//! aborting: `DocumentsWriterPerThread.updateDocument` marks the document's
//! number deleted and counts it, and Oak 1.90.0's
//! `FulltextIndexEditor.addOrUpdate` catches the exception and goes on.
//!
//! So the document stays, deleted, with exactly what the walk reached:
//! the field numbers of the fields before the failing one, and their doc
//! values. Nothing was inverted — no postings, no norm — and its stored
//! fields, buffered but never written, become the empty document
//! `StoredFieldsProcessor.fill` writes for a gap. A field met only there is
//! in the field infos with no postings and, Lucene's `NormsConsumer`
//! having nothing to flush for it, no norms. All of this was checked
//! against the segment Oak 1.90.0's `IndexWriter` writes.

use std::collections::BTreeMap;

use crate::error::{Error, Result};
use crate::index::lucene::codec::segment_info::SegmentDirectory;
use crate::index::lucene::writer::inverted::{LuceneIndexWriter, document_doc_value};
use crate::index::lucene::writer::{DocValue, Document, Field};

impl<Directory: SegmentDirectory> LuceneIndexWriter<Directory> {
    /// Numbers the document and drops it, keeping the doc values of
    /// `reached`, the fields before the one whose type change stopped it.
    pub(super) fn drop_document(&mut self, reached: &[Field]) -> Result<()> {
        let this_document = self.document_count;
        self.write_stored_fields(&Document::new())?;

        let mut order: Vec<&str> = Vec::new();
        let mut groups: BTreeMap<&str, Vec<&Field>> = BTreeMap::new();
        for field in reached {
            if !groups.contains_key(field.name.as_str()) {
                order.push(&field.name);
            }
            groups.entry(&field.name).or_default().push(field);
        }
        let mut values: BTreeMap<usize, DocValue> = BTreeMap::new();
        for name in order {
            if let Some(value) = document_doc_value(name, &groups[name])? {
                values.insert(self.index_of(name)?, value);
            }
        }
        self.flush_document_streams(this_document, &BTreeMap::new(), &values)?;

        self.deleted.push(this_document);
        self.document_count = this_document
            .checked_add(1)
            .ok_or_else(|| Error::InvalidFormat {
                details: "a segment holds fewer documents than an int can count".to_owned(),
            })?;
        Ok(())
    }

    /// How many documents were dropped so far.
    #[must_use]
    pub fn dropped_documents(&self) -> usize {
        self.deleted.len()
    }
}
