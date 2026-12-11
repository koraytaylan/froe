//! `search::api::LeafReaderView` over one segment, joining its files, terms,
//! norms and doc values, and the composite's statistics across leaves
//! (`maxDoc` including deletions, `numDocs`, summed `docFreq`), opened over a
//! definition's `:data` (and `:suggest-data`) through `OakDirectory`.
//!
//! Task 1342 (`assemble-the-leaf-reader`) of plan 0013, to plan 0013's
//! `ARCHITECTURE.md` § Interfaces and QI §5.1, §5.4.1, §5.12–§5.13.
//!
//! # The reader
//!
//! [`IndexReaderView`] is the `DirectoryReader` Oak's `DefaultIndexReader`
//! opens (`DirectoryReader.open(directory)`, QI §5.1): the commit
//! [`find_segments_file`] settles on, one `SegmentReader` per entry in
//! `segments_N` order with its `docBase`, and each leaf's producers opened
//! **once, when the reader opens**, as `SegmentReader`'s constructor opens
//! them (`SegmentCoreReaders`: the postings format's fields producer, the
//! norms producer when a field has norms; `initDocValuesProducers` when a
//! field has doc values). `StandardDirectoryReader.open` constructs the
//! segment readers from the last to the first, so the producers open in
//! that order too. A file a producer cannot read therefore fails the open,
//! as it fails Lucene's — and, through `FindSegmentsFile`, falls back to
//! the previous commit when the directory lists one.
//!
//! [`LeafView`] is one leaf as the searcher sees it
//! (`AtomicReaderContext`): `maxDoc`, `docBase`, live documents, field
//! infos, terms, norms, doc values by name (`getDVField`'s semantics, from
//! `doc_values`) and stored documents.
//!
//! # Statistics
//!
//! Scoring statistics are the composite's, deleted documents included
//! (QI §5.4.1):
//!
//! * [`IndexReaderView::term_statistics`] is `IndexSearcher.termStatistics`
//!   over `TermContext.build`: every leaf whose field has terms and holds
//!   the term adds its `docFreq` (a Java `int` sum) and its
//!   `totalTermFreq`, which becomes `-1` once any leaf answers `-1`;
//! * [`IndexReaderView::collection_statistics`] is
//!   `IndexSearcher.collectionStatistics` over `MultiTerms`: `maxDoc` is the
//!   composite's, and `docCount`, `sumTotalTermFreq` and `sumDocFreq` sum
//!   the leaves that have the field's terms, `-1` when any of them is `-1`;
//!   a field no leaf has terms for is `0, 0, 0`.
//!
//! # Indexed fields
//!
//! [`IndexReaderView::indexed_fields`] is `MultiFields.getIndexedFields`,
//! which `addReferenceConstraint` iterates to build one `SHOULD` clause per
//! field (QI §3.5.4): a `java.util.HashSet<String>` filled from
//! `getMergedFieldInfos` — every leaf's `FieldInfos` in field-number order
//! added to a fresh `FieldInfos.Builder`, which renumbers the merged fields
//! (`FieldNumbers.addOrGet`) — in merged-number order, keeping the fields
//! any leaf indexes. Its iteration order is the `HashSet`'s
//! (`java_hash::JavaHashSet`), not name order.
//!
//! # A terms enum not positioned on a term
//!
//! [`LeafReaderView::terms`] hands out an enum before its first term. Its
//! `postings` answers [`SearchError::Corrupt`] until a `seek_exact`,
//! `seek_ceil` or `next` positions it on a term: Lucene's
//! `SegmentTermsEnum.docs` asserts a positioned enum, and every caller in
//! the searcher, the multi-term rewrites and the highlighters positions it
//! first, so no Oak path asks. It is the misuse mapping the scoring tasks
//! use (`Corrupt("scorer misuse: …")`), not a state an index can be in.

#![allow(
    dead_code,
    reason = "the leaf view of plan 0013; the scoring (1346–1349), Lucene query (1354–1359) and \
              suggester (1362) tasks are its callers"
)]

#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::content::node::NodeState;
use crate::content::provider::SegmentProvider;
use crate::index::definition::IndexDefinition;
use crate::index::lucene::codec::field_infos::{DocValuesType, FieldInfo};
use crate::index::lucene::directory::OakDirectory;
use crate::index::lucene::search::api::{
    BinaryValues, LeafReaderView, NumericValues, PostingsFlags, SearchError, SortedSetValues,
    SortedValues, TermPostings, TermsEnum,
};
use crate::index::lucene::search::reader::doc_values::{
    DocValuesReader, DocsWithField, NormsReader,
};
use crate::index::lucene::search::reader::segment::{
    CompositeSegments, SearchDirectory, SegmentReader, find_segments_file, read_commit,
};
use crate::index::lucene::search::reader::terms::{FieldTerms, SegmentTerms};
use crate::index::lucene::segment_reader::StoredDocument;
use crate::java_hash::JavaHashSet;

/// Opens the Lucene directory `child_name` (`:data`, `:suggest-data`, or a
/// mount's) under a definition node through `OakDirectory`, reading
/// external chunks from `data_store` as `froe query --data-store` names it:
/// `None` when the child is absent, as `DefaultIndexReaderFactory` then
/// opens no reader.
///
/// Open the reader over it with [`IndexReaderView::open`].
///
/// # Errors
///
/// The data store or the directory node cannot be read. The store's error
/// is carried as [`SearchError::Io`], which
/// `search::reader::segment::index_error` recovers.
pub(crate) fn open_index_directory<'provider>(
    provider: &'provider dyn SegmentProvider,
    definition_node: &NodeState<'provider>,
    definition: &IndexDefinition,
    child_name: &str,
    data_store: Option<&Path>,
) -> Result<Option<OakDirectory<'provider>>, SearchError> {
    OakDirectory::open_with_data_store(
        provider,
        definition_node,
        definition,
        child_name,
        data_store,
    )
    .map_err(|error| SearchError::Io(std::io::Error::other(error)))
}

/// `IndexSearcher.termStatistics(term, termContext)` (QI §5.4.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TermStatistics {
    /// `docFreq()`: the documents holding the term across every leaf,
    /// deleted ones included — `TermContext`'s `int` sum, widened.
    pub(crate) doc_freq: i64,
    /// `totalTermFreq()`: its occurrences across every leaf, `-1` when a
    /// leaf holding it omits frequencies.
    pub(crate) total_term_freq: i64,
}

/// `IndexSearcher.collectionStatistics(field)` (QI §5.4.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CollectionStatistics {
    /// `maxDoc()`: the composite's, deleted documents included.
    pub(crate) max_doc: i64,
    /// `docCount()`: the documents holding any term of the field.
    pub(crate) doc_count: i64,
    /// `sumTotalTermFreq()`, `-1` once a leaf answers `-1`.
    pub(crate) sum_total_term_freq: i64,
    /// `sumDocFreq()`, `-1` once a leaf answers `-1`.
    pub(crate) sum_doc_freq: i64,
}

/// One field of `MultiFields.getMergedFieldInfos`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MergedField {
    /// `name`.
    pub(crate) name: String,
    /// The number the merging builder gave it.
    pub(crate) number: i32,
    /// `isIndexed()`: indexed in any leaf ("once indexed, always index").
    pub(crate) indexed: bool,
    /// `getDocValuesType()`.
    pub(crate) doc_values: Option<DocValuesType>,
}

/// `DocValuesType.toString()`.
const fn doc_values_type_name(kind: DocValuesType) -> &'static str {
    match kind {
        DocValuesType::Numeric => "NUMERIC",
        DocValuesType::Binary => "BINARY",
        DocValuesType::Sorted => "SORTED",
        DocValuesType::SortedSet => "SORTED_SET",
    }
}

/// `MultiFields.getMergedFieldInfos`: each leaf's fields, in its
/// field-number order (`FieldInfos.iterator`), added to a fresh
/// `FieldInfos.Builder`; the result in merged-number order.
///
/// A name seen first takes its leaf's number when no earlier field holds
/// it, else the lowest number never handed out (`FieldNumbers.addOrGet`).
/// A name seen again becomes indexed if this leaf indexes it
/// (`FieldInfo.update`) and takes this leaf's doc-values type if it had
/// none (`setDocValuesType`).
///
/// # Errors
///
/// Two leaves giving a field different doc-values types: Lucene's
/// `IllegalArgumentException`, which Oak's writer never lets reach a
/// commit (its global field numbers refuse the second type).
pub(crate) fn merge_field_infos<'f>(
    leaves: impl IntoIterator<Item = Vec<&'f FieldInfo>>,
) -> Result<Vec<MergedField>, SearchError> {
    let mut by_name: HashMap<String, MergedField> = HashMap::new();
    let mut taken: HashSet<i32> = HashSet::new();
    let mut lowest_unassigned = -1i32;
    for mut fields in leaves {
        fields.sort_by_key(|field| field.number);
        for field in fields {
            if let Some(merged) = by_name.get_mut(&field.name) {
                if field.indexed {
                    merged.indexed = true;
                }
                if let Some(kind) = field.doc_values {
                    match merged.doc_values {
                        Some(current) if current != kind => {
                            return Err(SearchError::Corrupt(format!(
                                "cannot change DocValues type from {} to {} for field \"{}\"",
                                doc_values_type_name(current),
                                doc_values_type_name(kind),
                                field.name
                            )));
                        }
                        _ => merged.doc_values = Some(kind),
                    }
                }
                continue;
            }
            let number = if field.number != -1 && !taken.contains(&field.number) {
                field.number
            } else {
                loop {
                    lowest_unassigned = lowest_unassigned.checked_add(1).ok_or_else(|| {
                        SearchError::Corrupt("more fields than field numbers".to_owned())
                    })?;
                    if !taken.contains(&lowest_unassigned) {
                        break lowest_unassigned;
                    }
                }
            };
            taken.insert(number);
            by_name.insert(
                field.name.clone(),
                MergedField {
                    name: field.name.clone(),
                    number,
                    indexed: field.indexed,
                    doc_values: field.doc_values,
                },
            );
        }
    }
    let mut merged: Vec<MergedField> = by_name.into_values().collect();
    merged.sort_by_key(|field| field.number);
    Ok(merged)
}

/// A segment's producers, opened with its reader: Lucene's
/// `SegmentCoreReaders.fields` and `normsProducer`, and the reader's
/// doc-values producers.
struct LeafProducers {
    terms: SegmentTerms,
    norms: Option<NormsReader>,
    doc_values: DocValuesReader,
}

impl LeafProducers {
    /// Opens them in `SegmentReader`'s order: postings, norms, doc values.
    fn open(segment: &SegmentReader<'_>) -> Result<Self, SearchError> {
        let terms = SegmentTerms::open(segment)?;
        let norms = NormsReader::open(segment)?;
        let doc_values = DocValuesReader::open(segment)?;
        Ok(Self {
            terms,
            norms,
            doc_values,
        })
    }
}

/// The `DirectoryReader` over a Lucene directory's latest commit, with
/// every leaf's producers open (QI §5.1).
pub(crate) struct IndexReaderView<'directory> {
    composite: CompositeSegments<'directory>,
    producers: Vec<LeafProducers>,
}

impl<'directory> IndexReaderView<'directory> {
    /// `DirectoryReader.open(directory)`: `None` when the directory holds
    /// no commit (`IndexNotFoundException`).
    ///
    /// # Errors
    ///
    /// The commit [`find_segments_file`] settles on, or any file of its
    /// segments, cannot be read.
    pub(crate) fn open(
        directory: &'directory dyn SearchDirectory,
    ) -> Result<Option<Self>, SearchError> {
        find_segments_file(directory, |commit_name| {
            let composite =
                CompositeSegments::over_commit(directory, read_commit(directory, commit_name)?)?;
            // `StandardDirectoryReader.open` constructs the last segment's
            // reader first.
            let mut producers = Vec::with_capacity(composite.leaves().len());
            for segment in composite.leaves().iter().rev() {
                producers.push(LeafProducers::open(segment)?);
            }
            producers.reverse();
            Ok(Self {
                composite,
                producers,
            })
        })
    }

    /// The segments, with the commit read.
    pub(crate) const fn composite(&self) -> &CompositeSegments<'directory> {
        &self.composite
    }

    /// `leaves().size()`.
    pub(crate) fn leaf_count(&self) -> usize {
        self.producers.len()
    }

    /// The leaf whose `ord` is `ord`.
    pub(crate) fn leaf(&self, ord: usize) -> Option<LeafView<'_>> {
        Some(LeafView {
            segment: self.composite.leaves().get(ord)?,
            producers: self.producers.get(ord)?,
            ord,
        })
    }

    /// `leaves()`, in `segments_N` order.
    pub(crate) fn leaves(&self) -> impl ExactSizeIterator<Item = LeafView<'_>> {
        self.composite
            .leaves()
            .iter()
            .zip(&self.producers)
            .enumerate()
            .map(|(ord, (segment, producers))| LeafView {
                segment,
                producers,
                ord,
            })
    }

    /// `maxDoc()`: every leaf's, deleted documents included.
    pub(crate) const fn max_doc(&self) -> i32 {
        self.composite.max_doc()
    }

    /// `numDocs()`: every leaf's live documents.
    pub(crate) fn num_docs(&self) -> i32 {
        self.composite.num_docs()
    }

    /// `IndexSearcher.termStatistics` over `TermContext.build(context,
    /// term)`: the term's `docFreq` and `totalTermFreq` summed over the
    /// leaves holding it (QI §5.4.1).
    ///
    /// # Errors
    ///
    /// A terms dictionary that cannot be read.
    pub(crate) fn term_statistics(
        &self,
        field: &str,
        term: &[u8],
    ) -> Result<TermStatistics, SearchError> {
        let mut doc_freq = 0i32;
        let mut total_term_freq = 0i64;
        for leaf in self.leaves() {
            let Some(terms) = leaf.field_terms(field) else {
                continue;
            };
            let mut terms = terms.iterator()?;
            if !terms.seek_exact(term)? {
                continue;
            }
            // `TermContext.register`.
            doc_freq = doc_freq.wrapping_add(terms.doc_freq());
            let leaf_total = terms.total_term_freq();
            total_term_freq = if total_term_freq >= 0 && leaf_total >= 0 {
                total_term_freq.wrapping_add(leaf_total)
            } else {
                -1
            };
        }
        Ok(TermStatistics {
            doc_freq: i64::from(doc_freq),
            total_term_freq,
        })
    }

    /// `IndexReader.docFreq(term)` (`BaseCompositeReader` summing its
    /// leaves'), which `MoreLikeThis` asks: the `docFreq` of
    /// [`Self::term_statistics`].
    ///
    /// # Errors
    ///
    /// As [`Self::term_statistics`].
    pub(crate) fn doc_freq(&self, field: &str, term: &[u8]) -> Result<i32, SearchError> {
        let mut doc_freq = 0i32;
        for leaf in self.leaves() {
            let Some(terms) = leaf.field_terms(field) else {
                continue;
            };
            let mut terms = terms.iterator()?;
            if terms.seek_exact(term)? {
                doc_freq = doc_freq.wrapping_add(terms.doc_freq());
            }
        }
        Ok(doc_freq)
    }

    /// `IndexSearcher.collectionStatistics(field)` over
    /// `MultiFields.getTerms` (QI §5.4.1).
    pub(crate) fn collection_statistics(&self, field: &str) -> CollectionStatistics {
        let mut any = false;
        let mut doc_count = Some(0i32);
        let mut sum_total_term_freq = Some(0i64);
        let mut sum_doc_freq = Some(0i64);
        for leaf in self.leaves() {
            let Some(terms) = leaf.field_terms(field) else {
                continue;
            };
            any = true;
            let statistics = terms.statistics();
            // `MultiTerms`: `-1` from any sub is the answer.
            doc_count = doc_count
                .filter(|_| statistics.doc_count != -1)
                .map(|sum| sum.wrapping_add(statistics.doc_count));
            sum_total_term_freq = sum_total_term_freq
                .filter(|_| statistics.sum_total_term_freq != -1)
                .map(|sum| sum.wrapping_add(statistics.sum_total_term_freq));
            sum_doc_freq = sum_doc_freq
                .filter(|_| statistics.sum_doc_freq != -1)
                .map(|sum| sum.wrapping_add(statistics.sum_doc_freq));
        }
        let max_doc = i64::from(self.max_doc());
        if !any {
            return CollectionStatistics {
                max_doc,
                doc_count: 0,
                sum_total_term_freq: 0,
                sum_doc_freq: 0,
            };
        }
        CollectionStatistics {
            max_doc,
            doc_count: doc_count.map_or(-1, i64::from),
            sum_total_term_freq: sum_total_term_freq.unwrap_or(-1),
            sum_doc_freq: sum_doc_freq.unwrap_or(-1),
        }
    }

    /// `MultiFields.getMergedFieldInfos(reader)`.
    ///
    /// # Errors
    ///
    /// As [`merge_field_infos`].
    pub(crate) fn merged_field_infos(&self) -> Result<Vec<MergedField>, SearchError> {
        merge_field_infos(self.composite.leaves().iter().map(|segment| {
            segment
                .field_infos()
                .iter()
                .map(|read| &read.info)
                .collect()
        }))
    }

    /// `MultiFields.getIndexedFields(reader)`: the merged fields any leaf
    /// indexes, inserted in merged-number order into a `HashSet<String>`,
    /// whose iteration order `addReferenceConstraint` builds its clauses
    /// in (QI §3.5.4).
    ///
    /// # Errors
    ///
    /// As [`merge_field_infos`].
    pub(crate) fn indexed_fields(&self) -> Result<JavaHashSet<String>, SearchError> {
        let mut fields = JavaHashSet::new();
        for field in self.merged_field_infos()? {
            if field.indexed {
                fields.insert(field.name);
            }
        }
        Ok(fields)
    }

    /// `IndexReader.document(docID)` for a composite document id
    /// (`BaseCompositeReader`: the leaf by `ReaderUtil.subIndex`).
    ///
    /// # Errors
    ///
    /// An id outside `0..maxDoc` (Lucene's `IllegalArgumentException`), or
    /// stored fields that cannot be read.
    pub(crate) fn document(&self, doc: i32) -> Result<StoredDocument, SearchError> {
        let Some((ord, local)) = self.composite.leaf_of(doc) else {
            return Err(SearchError::Corrupt(format!(
                "docID must be >= 0 and < maxDoc={} (got docID={doc})",
                self.max_doc()
            )));
        };
        self.composite.leaves()[ord].document(local)
    }
}

/// One leaf of an [`IndexReaderView`]: its `AtomicReaderContext`.
#[derive(Clone, Copy)]
pub(crate) struct LeafView<'reader> {
    segment: &'reader SegmentReader<'reader>,
    producers: &'reader LeafProducers,
    ord: usize,
}

impl<'reader> LeafView<'reader> {
    /// `ord`: the leaf's index in `leaves()`.
    pub(crate) const fn ord(&self) -> usize {
        self.ord
    }

    /// The segment.
    pub(crate) const fn segment(&self) -> &'reader SegmentReader<'reader> {
        self.segment
    }

    /// `numDocs()`: `maxDoc` less the commit's deletion count.
    pub(crate) const fn num_docs(&self) -> i32 {
        self.segment.num_docs()
    }

    /// `fields().terms(field)`: the field's terms with their statistics,
    /// or `None` when the segment indexed no term of it.
    pub(crate) fn field_terms(&self, field: &str) -> Option<FieldTerms<'reader>> {
        self.producers.terms.terms(self.segment, field)
    }

    /// `FieldInfo.getDocValuesType()` of `field`, `None` when the segment
    /// lacks it or it has no doc values: what `FieldCacheImpl` checks
    /// before raising QI §5.7.3's type mismatch.
    pub(crate) fn doc_values_type(&self, field: &str) -> Option<DocValuesType> {
        DocValuesReader::doc_values_type(self.segment.field_infos(), field)
    }

    /// `getDocsWithField(field)`.
    ///
    /// # Errors
    ///
    /// A malformed doc-values entry.
    pub(crate) fn docs_with_field(
        &self,
        field: &str,
    ) -> Result<Option<DocsWithField<'reader>>, SearchError> {
        self.producers
            .doc_values
            .docs_with_field(self.segment.field_infos(), field)
    }
}

impl LeafReaderView for LeafView<'_> {
    fn max_doc(&self) -> i32 {
        self.segment.max_doc()
    }

    fn doc_base(&self) -> i32 {
        self.segment.doc_base()
    }

    fn is_live(&self, doc: i32) -> bool {
        self.segment.is_live(doc)
    }

    fn field(&self, name: &str) -> Option<&FieldInfo> {
        self.segment.field(name)
    }

    fn terms(&self, field: &str) -> Result<Option<Box<dyn TermsEnum + '_>>, SearchError> {
        match self.field_terms(field) {
            Some(terms) => Ok(Some(Box::new(terms.iterator()?))),
            None => Ok(None),
        }
    }

    fn norms(&self, field: &str) -> Result<Option<Box<dyn NumericValues + '_>>, SearchError> {
        // The producer is absent only when no field of the segment has
        // norms, so `field` has none either.
        match &self.producers.norms {
            Some(norms) => norms.norms(self.segment.field_infos(), field),
            None => Ok(None),
        }
    }

    fn numeric_doc_values(
        &self,
        field: &str,
    ) -> Result<Option<Box<dyn NumericValues + '_>>, SearchError> {
        self.producers
            .doc_values
            .numeric(self.segment.field_infos(), field)
    }

    fn binary_doc_values(
        &self,
        field: &str,
    ) -> Result<Option<Box<dyn BinaryValues + '_>>, SearchError> {
        self.producers
            .doc_values
            .binary(self.segment.field_infos(), field)
    }

    fn sorted_doc_values(
        &self,
        field: &str,
    ) -> Result<Option<Box<dyn SortedValues + '_>>, SearchError> {
        self.producers
            .doc_values
            .sorted(self.segment.field_infos(), field)
    }

    fn sorted_set_doc_values(
        &self,
        field: &str,
    ) -> Result<Option<Box<dyn SortedSetValues + '_>>, SearchError> {
        self.producers
            .doc_values
            .sorted_set(self.segment.field_infos(), field)
    }

    fn document(&self, doc: i32) -> Result<StoredDocument, SearchError> {
        self.segment.document(doc)
    }

    fn field_by_number(&self, number: i32) -> Option<&FieldInfo> {
        self.segment
            .field_infos()
            .by_number(number)
            .map(|read| &read.info)
    }

    /// `SegmentReader.numDocs()`: `maxDoc` less the commit's deletion
    /// count.
    fn num_docs(&self) -> i32 {
        self.segment.num_docs()
    }

    /// Streams the postings straight from the segment, which they borrow
    /// rather than the enum that found them.
    fn term_postings(
        &self,
        field: &str,
        term: &[u8],
        flags: PostingsFlags,
    ) -> Result<Option<TermPostings<'_>>, SearchError> {
        let Some(terms) = self.field_terms(field) else {
            return Ok(None);
        };
        let mut terms = terms.iterator()?;
        if !terms.seek_exact(term)? {
            return Ok(None);
        }
        Ok(Some(TermPostings {
            doc_freq: terms.doc_freq(),
            postings: Box::new(terms.segment_postings(flags)?),
        }))
    }
}
