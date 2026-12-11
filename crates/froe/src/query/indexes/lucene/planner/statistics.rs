//! `LuceneIndexStatistics`: the reader statistics the planner costs a plan
//! with (QI §3.4, QE §6.5.3).
//!
//! oak-lucene 1.90.0 computes them once per searcher
//! (`LuceneIndexNodeManager.SearcherHolder`): `numDocs = reader.numDocs()`,
//! and for every field of `MultiFields.getFields(reader)` that
//! `FieldNames.isPropertyField` accepts, or that is `:nullProps`,
//! `reader.getDocCount(field)` — Lucene 4.7.2's `BaseCompositeReader`
//! summing each leaf's `AtomicReader.getDocCount` (`0` for a leaf without
//! the field's terms, otherwise `Terms.getDocCount()`, which counts
//! deleted documents: it is a terms-dictionary statistic). A field no leaf
//! has terms for is absent from the map; `getDocCountFor` then answers `0`
//! for a property-shaped name and `-1` for any other.
//!
//! froe answers the same lookups lazily, leaf by leaf, rather than
//! enumerating the fields first: a name `getFields` would not list sums to
//! `0`, which is what the absent entry answers. Oak's two failure paths
//! (`getFields` or one field's `getDocCount` throwing an `IOException`)
//! cannot happen over a reader froe has opened: every leaf's terms
//! producer was read when the reader opened, so the statistics are always
//! "safely initialized".

use crate::index::lucene::search::reader::view::IndexReaderView;

/// `FieldNames.NULL_PROPS`.
pub(crate) const NULL_PROPS: &str = ":nullProps";

/// `FieldNames.ANALYZED_FIELD_PREFIX`.
const ANALYZED_FIELD_PREFIX: &str = "full:";

/// `FieldNames.FULLTEXT_RELATIVE_NODE`.
const FULLTEXT_RELATIVE_NODE: &str = "fullnode:";

/// One leaf's `getDocCount` of every field, by name.
type LeafDocCounts = Vec<std::collections::HashMap<String, i32>>;

/// The statistics of one index node's searcher.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct IndexStatistics {
    /// `numDocs()`: the live documents of every leaf.
    num_docs: i32,
    /// Each leaf's fields with terms and their `Terms.getDocCount()`.
    leaves: LeafDocCounts,
}

impl IndexStatistics {
    /// The statistics of `reader`; `None` is the searcher of an index node
    /// opened without a persisted reader (a hybrid definition before its
    /// first asynchronous cycle, whose near-real-time reader is empty in a
    /// restarted JVM, QI §3.1.1): no document and no field.
    pub(crate) fn of(reader: Option<&IndexReaderView<'_>>) -> Self {
        let Some(reader) = reader else {
            return Self::default();
        };
        let leaves = reader
            .leaves()
            .map(|leaf| {
                leaf.segment()
                    .field_infos()
                    .iter()
                    .filter_map(|field| {
                        let name = &field.info.name;
                        let terms = leaf.field_terms(name)?;
                        Some((name.clone(), terms.statistics().doc_count))
                    })
                    .collect()
            })
            .collect();
        Self {
            num_docs: reader.num_docs(),
            leaves,
        }
    }

    /// Statistics with the given counts, for tests: one leaf.
    #[cfg(test)]
    pub(crate) fn with_counts(num_docs: i32, counts: &[(&str, i32)]) -> Self {
        Self {
            num_docs,
            leaves: vec![
                counts
                    .iter()
                    .map(|(name, count)| ((*name).to_owned(), *count))
                    .collect(),
            ],
        }
    }

    /// `numDocs()`.
    pub(crate) const fn num_docs(&self) -> i32 {
        self.num_docs
    }

    /// `getDocCountFor(field)`: the documents holding a term of `field`,
    /// deleted ones included, for a property field or `:nullProps`; `0`
    /// for a property field no leaf has terms for, `-1` for any other
    /// name.
    pub(crate) fn doc_count_for(&self, field: &str) -> i32 {
        if !is_property_field(field) && field != NULL_PROPS {
            return -1;
        }
        let mut total = 0i32;
        let mut listed = false;
        for leaf in &self.leaves {
            if let Some(count) = leaf.get(field) {
                // `BaseCompositeReader.getDocCount`: an `int` sum.
                total = total.wrapping_add(*count);
                listed = true;
            }
        }
        if listed || is_property_field(field) {
            total
        } else {
            -1
        }
    }
}

/// `FieldNames.isPropertyField(field)`: not analyzed (`full:`), not a
/// relative node's full text (`fullnode:`), not hidden (`:`), not a facet
/// (`*_facet`).
pub(crate) fn is_property_field(field: &str) -> bool {
    !field.starts_with(ANALYZED_FIELD_PREFIX)
        && !field.starts_with(FULLTEXT_RELATIVE_NODE)
        && !field.starts_with(':')
        && !field.ends_with("_facet")
}
