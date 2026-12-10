//! `FieldInfos.FieldNumbers`: the field numbers and doc-value types an
//! `IndexWriter` keeps across every segment of the index it opened.
//!
//! A segment flushed into an existing index numbers a field the index
//! already has with the number the index gave it, and a new one with the
//! lowest number no segment uses; a doc-value type a document gives a field
//! must agree with the type any segment gave it, or Lucene throws
//! `IllegalArgumentException("cannot change DocValues type …")` — the
//! non-aborting failure that leaves the document numbered and deleted.

use std::collections::{BTreeMap, BTreeSet};

use crate::index::lucene::codec::field_infos::DocValuesType;

/// The index-wide field numbering, seeded from the segments an
/// `IndexWriter` opened.
#[derive(Clone, Debug, Default)]
pub struct GlobalFieldNumbers {
    numbers: BTreeMap<String, i32>,
    used: BTreeSet<i32>,
    doc_values: BTreeMap<String, DocValuesType>,
    lowest_unassigned: i32,
}

impl GlobalFieldNumbers {
    /// An empty numbering: what a fresh index starts from.
    #[must_use]
    pub fn new() -> Self {
        Self {
            lowest_unassigned: -1,
            ..Self::default()
        }
    }

    /// `addOrGet(name, preferred, dvType)` without its type check, which
    /// [`Self::conflicts`] asks first: the field's number, assigning
    /// `preferred` when it is free, or else the lowest number no field
    /// holds.
    pub fn add_or_get(
        &mut self,
        name: &str,
        preferred: Option<i32>,
        doc_values: Option<DocValuesType>,
    ) -> i32 {
        if let Some(kind) = doc_values {
            self.doc_values.entry(name.to_owned()).or_insert(kind);
        }
        if let Some(number) = self.numbers.get(name) {
            return *number;
        }
        let number = match preferred {
            Some(preferred) if !self.used.contains(&preferred) => preferred,
            _ => {
                loop {
                    self.lowest_unassigned += 1;
                    if !self.used.contains(&self.lowest_unassigned) {
                        break;
                    }
                }
                self.lowest_unassigned
            }
        };
        self.numbers.insert(name.to_owned(), number);
        self.used.insert(number);
        number
    }

    /// The type a field already has, when `doc_values` differs from it.
    #[must_use]
    pub fn conflicts(&self, name: &str, doc_values: DocValuesType) -> Option<DocValuesType> {
        self.doc_values
            .get(name)
            .copied()
            .filter(|current| *current != doc_values)
    }

    /// `setDocValuesType`: a field the segment already had gains a type.
    pub fn set_doc_values(&mut self, name: &str, doc_values: DocValuesType) {
        self.doc_values.insert(name.to_owned(), doc_values);
    }

    /// The number of `name`, if any segment holds it.
    #[must_use]
    pub fn number_of(&self, name: &str) -> Option<i32> {
        self.numbers.get(name).copied()
    }
}
