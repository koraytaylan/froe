//! The one-document in-memory index `WeightedSpanTermExtractor` builds over
//! the token stream it highlights (QI §6.2.2), ported from the
//! Apache-licensed Lucene 4.7.2 sources `oak-lucene` 1.90.0 inlines:
//! `memory/MemoryIndex.java` (`new MemoryIndex(true)`, `addField`),
//! `highlight/WeightedSpanTermExtractor.java` (`getLeafContext`,
//! `DelegatingAtomicReader`) and `highlight/OffsetLimitTokenFilter.java`.
//!
//! The extractor wraps the stream in
//! `CachingTokenFilter(OffsetLimitTokenFilter(stream, 51200))` before it
//! indexes it, so the index — and the highlighting pass that replays the
//! cache afterwards — sees only the tokens [`offset_limited`] keeps.
//! `DelegatingAtomicReader` answers every field with the one field the
//! tokens went into (`shadowed_field`), so a query term matches whatever
//! field it names; [`ShadowedLeaf`] is that reader as a
//! [`LeafReaderView`].
//!
//! The span classes read it here too: [`TermSpans`]
//! (`search/spans/TermSpans.java`) walks a term's occurrences, and
//! [`PriorityQueue`] (`util/PriorityQueue.java`) is the heap their
//! disjunctions and unordered matches merge through.

use crate::index::lucene::analysis::Token;
use crate::index::lucene::codec::field_infos::FieldInfo;
use crate::index::lucene::search::api::{
    BinaryValues, DocIdSetIterator, LeafReaderView, NO_MORE_DOCS, NumericValues, Postings,
    PostingsFlags, SearchError, SeekStatus, SortedSetValues, SortedValues, TermsEnum,
};
use crate::index::lucene::segment_reader::StoredDocument;

/// How many leading tokens `OffsetLimitTokenFilter(stream, limit)` lets
/// through, and whether it pulls once more past the last of `tokens` —
/// the pull at which a failing stream throws.
///
/// Before each pull the filter checks `offsetCount < offsetLimit`; each
/// token it passes adds `endOffset - startOffset` (Java `int`) to the
/// count.
pub(super) fn offset_limited(tokens: &[Token], limit: i32) -> (usize, bool) {
    let mut count = 0i32;
    for (index, token) in tokens.iter().enumerate() {
        if count >= limit {
            return (index, false);
        }
        count = count.wrapping_add(token.end_offset.wrapping_sub(token.start_offset));
    }
    (tokens.len(), count < limit)
}

/// One occurrence of a term: `MemoryIndex` writes the position and, with
/// `storeOffsets`, both offsets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Occurrence {
    /// The position: `-1` plus every increment so far.
    pub(super) position: i32,
    /// `startOffset()`.
    pub(super) start_offset: i32,
    /// `endOffset()`.
    pub(super) end_offset: i32,
}

/// `new MemoryIndex(true)` after `addField("shadowed_field", stream)`:
/// each distinct term's UTF-8 bytes with its occurrences, terms in
/// unsigned byte order (`BytesRefHash.sort` with the UTF-8-as-Unicode
/// comparator).
#[derive(Clone, Debug, Default)]
pub(super) struct MemoryIndex {
    terms: Vec<(Vec<u8>, Vec<Occurrence>)>,
}

impl MemoryIndex {
    /// Indexes `tokens`: positions start at `-1` and add each token's
    /// increment (Java `int`); offsets are the token's own (`offsetGap`
    /// plays no part in a field's first value).
    pub(super) fn new(tokens: &[Token]) -> Self {
        let mut terms: Vec<(Vec<u8>, Vec<Occurrence>)> = Vec::new();
        let mut position = -1i32;
        for token in tokens {
            position = position.wrapping_add(token.position_increment);
            let occurrence = Occurrence {
                position,
                start_offset: token.start_offset,
                end_offset: token.end_offset,
            };
            let bytes = token.term.as_bytes();
            match terms.binary_search_by(|(term, _)| term.as_slice().cmp(bytes)) {
                Ok(index) => terms[index].1.push(occurrence),
                Err(index) => terms.insert(index, (bytes.to_vec(), vec![occurrence])),
            }
        }
        Self { terms }
    }

    /// The occurrences of the term with these bytes, in token order, or
    /// `None` when the document does not hold it.
    pub(super) fn occurrences(&self, bytes: &[u8]) -> Option<&[Occurrence]> {
        self.terms
            .binary_search_by(|(term, _)| term.as_slice().cmp(bytes))
            .ok()
            .map(|index| self.terms[index].1.as_slice())
    }
}

/// `DelegatingAtomicReader` over a [`MemoryIndex`]: one live document,
/// and every field's terms are the shadowed field's.
///
/// A `MemoryIndex` that received no token keeps no field, so its terms
/// are `None` for every field. It stores no field values and no doc
/// values; `getFieldInfos` throws in Lucene, so [`LeafReaderView::field`]
/// knows no field. Its norms are never consulted by a rewrite, so it
/// answers none.
#[derive(Clone, Copy, Debug)]
pub(super) struct ShadowedLeaf<'a> {
    index: &'a MemoryIndex,
}

impl<'a> ShadowedLeaf<'a> {
    /// The reader over `index`.
    pub(super) const fn new(index: &'a MemoryIndex) -> Self {
        Self { index }
    }
}

impl LeafReaderView for ShadowedLeaf<'_> {
    fn max_doc(&self) -> i32 {
        1
    }

    fn doc_base(&self) -> i32 {
        0
    }

    fn is_live(&self, doc: i32) -> bool {
        doc == 0
    }

    fn field(&self, _name: &str) -> Option<&FieldInfo> {
        None
    }

    fn terms(&self, _field: &str) -> Result<Option<Box<dyn TermsEnum + '_>>, SearchError> {
        if self.index.terms.is_empty() {
            return Ok(None);
        }
        Ok(Some(Box::new(MemoryTermsEnum {
            terms: &self.index.terms,
            current: None,
        })))
    }

    fn norms(&self, _field: &str) -> Result<Option<Box<dyn NumericValues + '_>>, SearchError> {
        Ok(None)
    }

    fn numeric_doc_values(
        &self,
        _field: &str,
    ) -> Result<Option<Box<dyn NumericValues + '_>>, SearchError> {
        Ok(None)
    }

    fn binary_doc_values(
        &self,
        _field: &str,
    ) -> Result<Option<Box<dyn BinaryValues + '_>>, SearchError> {
        Ok(None)
    }

    fn sorted_doc_values(
        &self,
        _field: &str,
    ) -> Result<Option<Box<dyn SortedValues + '_>>, SearchError> {
        Ok(None)
    }

    fn sorted_set_doc_values(
        &self,
        _field: &str,
    ) -> Result<Option<Box<dyn SortedSetValues + '_>>, SearchError> {
        Ok(None)
    }

    fn document(&self, _doc: i32) -> Result<StoredDocument, SearchError> {
        Ok(StoredDocument { fields: Vec::new() })
    }
}

/// `MemoryTermsEnum` over the sorted terms.
struct MemoryTermsEnum<'a> {
    terms: &'a [(Vec<u8>, Vec<Occurrence>)],
    /// The term the enum is on; `None` before the first `next` or after
    /// the end.
    current: Option<usize>,
}

impl MemoryTermsEnum<'_> {
    fn entry(&self) -> Option<&(Vec<u8>, Vec<Occurrence>)> {
        self.current.and_then(|index| self.terms.get(index))
    }
}

impl TermsEnum for MemoryTermsEnum<'_> {
    fn seek_exact(&mut self, term: &[u8]) -> Result<bool, SearchError> {
        match self
            .terms
            .binary_search_by(|(bytes, _)| bytes.as_slice().cmp(term))
        {
            Ok(index) => {
                self.current = Some(index);
                Ok(true)
            }
            Err(_) => Ok(false),
        }
    }

    fn seek_ceil(&mut self, term: &[u8]) -> Result<SeekStatus, SearchError> {
        match self
            .terms
            .binary_search_by(|(bytes, _)| bytes.as_slice().cmp(term))
        {
            Ok(index) => {
                self.current = Some(index);
                Ok(SeekStatus::Found)
            }
            Err(index) if index < self.terms.len() => {
                self.current = Some(index);
                Ok(SeekStatus::NotFound)
            }
            Err(_) => {
                self.current = None;
                Ok(SeekStatus::End)
            }
        }
    }

    fn next(&mut self) -> Result<Option<&[u8]>, SearchError> {
        let next = self.current.map_or(0, |index| index + 1);
        if next < self.terms.len() {
            self.current = Some(next);
            Ok(Some(self.terms[next].0.as_slice()))
        } else {
            self.current = Some(self.terms.len());
            Ok(None)
        }
    }

    fn term(&self) -> &[u8] {
        self.entry().map_or(&[], |(bytes, _)| bytes.as_slice())
    }

    fn doc_freq(&self) -> i32 {
        1
    }

    fn total_term_freq(&self) -> i64 {
        self.entry()
            .map_or(0, |(_, occurrences)| occurrences.len() as i64)
    }

    fn postings(&self, _flags: PostingsFlags) -> Result<Box<dyn Postings + '_>, SearchError> {
        let occurrences = self
            .entry()
            .map_or(&[][..], |(_, occurrences)| occurrences.as_slice());
        Ok(Box::new(MemoryPostings {
            occurrences,
            doc: -1,
            next: 0,
        }))
    }
}

/// `MemoryDocsAndPositionsEnum`: document 0, then the positions with
/// their offsets.
struct MemoryPostings<'a> {
    occurrences: &'a [Occurrence],
    doc: i32,
    /// How many positions `next_position` has handed out.
    next: usize,
}

impl MemoryPostings<'_> {
    fn current(&self) -> Option<&Occurrence> {
        self.next
            .checked_sub(1)
            .and_then(|index| self.occurrences.get(index))
    }
}

impl DocIdSetIterator for MemoryPostings<'_> {
    fn doc_id(&self) -> i32 {
        self.doc
    }

    fn next_doc(&mut self) -> Result<i32, SearchError> {
        self.doc = if self.doc == -1 { 0 } else { NO_MORE_DOCS };
        Ok(self.doc)
    }

    fn advance(&mut self, target: i32) -> Result<i32, SearchError> {
        self.doc = if self.doc == -1 && target <= 0 {
            0
        } else {
            NO_MORE_DOCS
        };
        Ok(self.doc)
    }

    fn cost(&self) -> i64 {
        1
    }
}

impl Postings for MemoryPostings<'_> {
    fn freq(&self) -> i32 {
        self.occurrences.len() as i32
    }

    fn next_position(&mut self) -> Result<i32, SearchError> {
        let occurrence = self.occurrences.get(self.next).ok_or_else(|| {
            SearchError::Corrupt("next_position past the document's frequency".to_owned())
        })?;
        self.next += 1;
        Ok(occurrence.position)
    }

    fn start_offset(&self) -> i32 {
        self.current()
            .map_or(-1, |occurrence| occurrence.start_offset)
    }

    fn end_offset(&self) -> i32 {
        self.current()
            .map_or(-1, |occurrence| occurrence.end_offset)
    }
}

/// Lucene's `PriorityQueue` over indices, its `lessThan` supplied per call:
/// a binary heap in `heap[1..=size]`, whose order among equal elements the
/// span classes depend on.
#[derive(Default)]
pub(super) struct PriorityQueue {
    heap: Vec<usize>,
}

impl PriorityQueue {
    pub(super) fn size(&self) -> usize {
        self.heap.len().saturating_sub(1)
    }

    pub(super) fn top(&self) -> Option<usize> {
        self.heap.get(1).copied()
    }

    pub(super) fn clear(&mut self) {
        self.heap.clear();
    }

    pub(super) fn add(&mut self, element: usize, less: &dyn Fn(usize, usize) -> bool) {
        if self.heap.is_empty() {
            self.heap.push(usize::MAX);
        }
        self.heap.push(element);
        // upHeap
        let mut i = self.size();
        let node = self.heap[i];
        let mut j = i >> 1;
        while j > 0 && less(node, self.heap[j]) {
            self.heap[i] = self.heap[j];
            i = j;
            j >>= 1;
        }
        self.heap[i] = node;
    }

    pub(super) fn pop(&mut self, less: &dyn Fn(usize, usize) -> bool) {
        let size = self.size();
        if size > 0 {
            self.heap[1] = self.heap[size];
            self.heap.pop();
            self.down_heap(less);
        }
    }

    pub(super) fn update_top(&mut self, less: &dyn Fn(usize, usize) -> bool) {
        self.down_heap(less);
    }

    fn down_heap(&mut self, less: &dyn Fn(usize, usize) -> bool) {
        let size = self.size();
        if size == 0 {
            return;
        }
        let mut i = 1;
        let node = self.heap[i];
        let mut j = i << 1;
        let mut k = j + 1;
        if k <= size && less(self.heap[k], self.heap[j]) {
            j = k;
        }
        while j <= size && less(self.heap[j], node) {
            self.heap[i] = self.heap[j];
            i = j;
            j = i << 1;
            k = j + 1;
            if k <= size && less(self.heap[k], self.heap[j]) {
                j = k;
            }
        }
        self.heap[i] = node;
    }
}

/// `TermSpans` over the term's occurrences in document 0.
pub(super) struct TermSpans<'i> {
    pub(super) occurrences: &'i [Occurrence],
    pub(super) doc: i32,
    pub(super) freq: usize,
    pub(super) count: usize,
    pub(super) position: i32,
}

impl TermSpans<'_> {
    pub(super) fn next(&mut self) -> bool {
        if self.count == self.freq {
            // `postings.nextDoc()`: document 0 once, then the end.
            if self.doc != -1 {
                self.doc = NO_MORE_DOCS;
                return false;
            }
            self.doc = 0;
            self.freq = self.occurrences.len();
            self.count = 0;
        }
        self.position = self.occurrences[self.count].position;
        self.count += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(term: &str, position_increment: i32, start: i32, end: i32) -> Token {
        Token {
            term: term.to_owned(),
            term_utf16: term.encode_utf16().collect(),
            position_increment,
            start_offset: start,
            end_offset: end,
            token_type: "<ALPHANUM>".to_owned(),
            payload: None,
        }
    }

    #[test]
    fn offset_limit_counts_token_lengths_before_each_pull() {
        let tokens = [
            token("ab", 1, 0, 2),
            token("cd", 1, 3, 5),
            token("e", 1, 6, 7),
        ];
        // 0 < 4 pulls "ab" (2), 2 < 4 pulls "cd" (4), 4 >= 4 stops.
        assert_eq!(offset_limited(&tokens, 4), (2, false));
        // 4 < 5 pulls "e" (5) and stops before a fourth pull.
        assert_eq!(offset_limited(&tokens, 5), (3, false));
        // 4 < 6 pulls "e" (5); 5 < 6 pulls once more past the end.
        assert_eq!(offset_limited(&tokens, 6), (3, true));
        assert_eq!(offset_limited(&[], 1), (0, true));
    }

    #[test]
    fn positions_offsets_and_term_order() {
        let tokens = [
            token("b", 1, 0, 1),
            token("a", 1, 2, 3),
            token("b", 0, 2, 3),
            token("é", 3, 4, 5),
        ];
        let index = MemoryIndex::new(&tokens);
        let terms: Vec<&[u8]> = index.terms.iter().map(|(t, _)| t.as_slice()).collect();
        assert_eq!(terms, vec![&b"a"[..], b"b", "é".as_bytes()]);
        let positions = |term: &str| -> Vec<i32> {
            index
                .occurrences(term.as_bytes())
                .unwrap_or_default()
                .iter()
                .map(|o| o.position)
                .collect()
        };
        assert_eq!(positions("b"), vec![0, 1]);
        assert_eq!(positions("a"), vec![1]);
        assert_eq!(positions("é"), vec![4]);
        assert!(index.occurrences(b"c").is_none());
    }

    #[test]
    fn the_shadowed_leaf_answers_every_field() {
        let index = MemoryIndex::new(&[token("fox", 1, 0, 3), token("fog", 1, 4, 7)]);
        let leaf = ShadowedLeaf::new(&index);
        let mut terms = leaf
            .terms(":fulltext")
            .expect("in memory")
            .expect("the shadowed field");
        assert_eq!(terms.next().expect("in memory"), Some(&b"fog"[..]));
        assert_eq!(terms.next().expect("in memory"), Some(&b"fox"[..]));
        assert_eq!(terms.next().expect("in memory"), None);
        assert_eq!(terms.seek_ceil(b"foy").expect("in memory"), SeekStatus::End);
        assert_eq!(
            terms.seek_ceil(b"fop").expect("in memory"),
            SeekStatus::NotFound
        );
        assert_eq!(terms.term(), b"fox");
        assert!(terms.seek_exact(b"fog").expect("in memory"));
        assert_eq!(terms.total_term_freq(), 1);
        let mut postings = terms.postings(PostingsFlags::Offsets).expect("in memory");
        assert_eq!(postings.next_doc().expect("in memory"), 0);
        assert_eq!(postings.next_position().expect("in memory"), 1);
        assert_eq!((postings.start_offset(), postings.end_offset()), (4, 7));
        assert_eq!(postings.next_doc().expect("in memory"), NO_MORE_DOCS);
        let empty = MemoryIndex::new(&[]);
        assert!(
            ShadowedLeaf::new(&empty)
                .terms("any")
                .expect("in memory")
                .is_none()
        );
    }
}
