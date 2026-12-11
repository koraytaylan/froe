//! The postings-highlighter path of Oak's excerpts: Lucene 4.7.2's
//! `PostingsHighlighter` with its defaults, over the offsets the index
//! recorded, the JDK's sentence `BreakIterator` and the BM25 passage
//! scorer in float.
//!
//! QI §6.2.2 (step 1) specifies how Oak calls it:
//! `postingsHighlighter.highlightFields(names, query, searcher, {docID},
//! {1, …})` on a `new PostingsHighlighter()`. Ported from the
//! Apache-licensed `highlighter/…/postingshighlight/PostingsHighlighter.java`
//! of Lucene 4.7.2, which the image's `oak-lucene` 1.90.0 bundle carries
//! unchanged, with the defaults that constructor leaves in place:
//!
//! * `maxLength = DEFAULT_MAX_LENGTH = 10000` UTF-16 units of stored text
//!   per field, the values of a multi-valued field joined with `' '`;
//! * `getBreakIterator` — `BreakIterator.getSentenceInstance(Locale.ROOT)`,
//!   [`break_iterator`], a black-box model of the image's JDK;
//! * `getScorer` — `new PassageScorer()` and `getFormatter` —
//!   `new DefaultPassageFormatter()` ([`passage_scorer`]);
//! * `getIndexAnalyzer` returns `null`, so no multi-term query highlights:
//!   only the terms `query.rewrite(EMPTY_INDEXREADER).extractTerms(…)`
//!   yields, field by field.
//!
//! [`highlight_fields`] is that call. What Oak does with its answer (the
//! `HashMap` iteration, `Arrays.toString`, the `<b>` test and the column
//! names) is `return-lucene-excerpts`' (task 1359 of plan 0013).
//!
//! # Text is UTF-16
//!
//! Stored values, offsets, sentence boundaries and the formatted snippet
//! are Java `String`s and `char` indexes. A value cut at `maxLength` can
//! end in half a surrogate pair, which the snippet then carries, so
//! snippets are UTF-16 units.
#![allow(
    dead_code,
    reason = "return-lucene-excerpts (task 1359 of plan 0013) is its caller"
)]

pub(crate) mod break_iterator;
pub(crate) mod passage_scorer;

#[cfg(test)]
mod tests;

use std::cmp::Ordering;
use std::collections::BTreeSet;

use crate::index::lucene::search::api::{
    ConstantScoreInner, LeafReaderView, Occur, Postings, PostingsFlags, Query, SearchError, Term,
};
use crate::index::lucene::search::reader::view::IndexReaderView;
use crate::index::lucene::search::text::query_text::rewrite;
use crate::index::lucene::writer::StoredValue;
use crate::java_hash::JavaHashMap;
use break_iterator::SentenceBreakIterator;
use passage_scorer::{Passage, PassageScorer};

/// `PostingsHighlighter.DEFAULT_MAX_LENGTH`: how much of a field's stored
/// text is highlighted.
pub(crate) const DEFAULT_MAX_LENGTH: usize = 10_000;

/// `UnicodeUtil.BIG_TERM`: the ceiling of a field's slice of the query
/// terms.
const BIG_TERM: [u8; 10] = [0xFF; 10];

/// What `highlightFields` threw. Oak catches every one and logs it at
/// debug level; the step then contributes nothing (QI §6.2.2).
#[derive(Debug)]
pub(crate) enum PostingsHighlightError {
    /// `IllegalArgumentException`, with Lucene's message: a field indexed
    /// without offsets, or malformed arguments.
    IllegalArgument(String),
    /// `UnsupportedOperationException`: `Query.extractTerms` of a query
    /// class that does not override it.
    UnsupportedOperation,
    /// Reading the index failed (an `IOException`).
    Search(SearchError),
}

impl std::fmt::Display for PostingsHighlightError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::IllegalArgument(message) => f.write_str(message),
            Self::UnsupportedOperation => f.write_str("java.lang.UnsupportedOperationException"),
            Self::Search(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for PostingsHighlightError {}

impl From<SearchError> for PostingsHighlightError {
    fn from(error: SearchError) -> Self {
        Self::Search(error)
    }
}

/// One field's snippets: `String[]`, one entry per requested document in
/// the order the caller listed them, `None` for Java's `null` (no
/// passage: the field is absent from the document or has no stored text).
pub(crate) type Snippets = Vec<Option<Vec<u16>>>;

/// `highlightFields(fields, query, searcher, docids, maxPassages)`: the
/// snippets of each field for each document, in a `java.util.HashMap`
/// keyed by field name ([`JavaHashMap`] iterates as the image's does).
///
/// `query` is the query Oak searched with. A field named twice is
/// highlighted twice, and the later highlight replaces the earlier under
/// its key, as `HashMap.put` does.
///
/// # Errors
///
/// [`PostingsHighlightError`], where Lucene throws.
pub(crate) fn highlight_fields(
    fields: &[String],
    query: &Query,
    reader: &IndexReaderView<'_>,
    doc_ids: &[i32],
    max_passages: &[i32],
) -> Result<JavaHashMap<Snippets>, PostingsHighlightError> {
    if fields.is_empty() {
        return Err(PostingsHighlightError::IllegalArgument(
            "fieldsIn must not be empty".to_owned(),
        ));
    }
    if fields.len() != max_passages.len() {
        return Err(PostingsHighlightError::IllegalArgument(
            "invalid number of maxPassagesIn".to_owned(),
        ));
    }
    let rewritten = rewrite(query.clone(), &mut rewrite_without_terms)?;
    let mut query_terms = BTreeSet::new();
    extract_terms(&rewritten, &mut query_terms)?;

    // Sorted copies: documents for sequential reads, fields (with their
    // passage counts) by `String.compareTo` with a stable merge sort.
    let mut sorted_docs = doc_ids.to_vec();
    sorted_docs.sort_unstable();
    let mut sorted_fields: Vec<(&String, i32)> =
        fields.iter().zip(max_passages.iter().copied()).collect();
    sorted_fields.sort_by(|left, right| compare_java_strings(left.0, right.0));
    let names: Vec<&str> = sorted_fields
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    let contents = load_field_values(reader, &names, &sorted_docs, DEFAULT_MAX_LENGTH)?;

    let mut highlights = JavaHashMap::new();
    for (at, &(field, passages)) in sorted_fields.iter().enumerate() {
        // `queryTerms.subSet(new Term(field, ""), new Term(field, BIG_TERM))`.
        let terms: Vec<&[u8]> = query_terms
            .iter()
            .filter(|term| term.field == *field && term.bytes.as_slice() < BIG_TERM.as_slice())
            .map(|term| term.bytes.as_slice())
            .collect();
        let field_highlights =
            highlight_field(field, &contents[at], &terms, &sorted_docs, reader, passages)?;
        let result: Snippets = doc_ids
            .iter()
            .map(|doc| {
                field_highlights
                    .iter()
                    .find(|(highlighted, _)| highlighted == doc)
                    .map(|(_, snippet)| snippet.clone())
            })
            .collect();
        highlights.insert(field.clone(), result);
    }
    Ok(highlights)
}

/// The multi-term step of `rewrite(EMPTY_INDEXREADER)`: no leaf, so no
/// term. `CONSTANT_SCORE_AUTO_REWRITE_DEFAULT` answers
/// `new ConstantScoreQuery(new BooleanQuery(true))` with the query's
/// boost; a fuzzy query's `TopTermsScoringBooleanQueryRewrite` answers the
/// bare `new BooleanQuery(true)`.
#[expect(
    clippy::unnecessary_wraps,
    reason = "a MultiTermRewrite hook answers a Result"
)]
fn rewrite_without_terms(query: &Query) -> Result<Option<Query>, SearchError> {
    let empty = Query::Boolean {
        clauses: Vec::new(),
        disable_coord: true,
        minimum_should_match: 0,
        boost: 1.0,
    };
    Ok(Some(match query {
        Query::Fuzzy { .. } => empty,
        other => Query::ConstantScore {
            inner: ConstantScoreInner::Query(Box::new(empty)),
            boost: other.boost(),
        },
    }))
}

/// `Query.extractTerms(terms)` of a rewritten query into a
/// `TreeSet<Term>`.
fn extract_terms(query: &Query, terms: &mut BTreeSet<Term>) -> Result<(), PostingsHighlightError> {
    match query {
        Query::Term { term, .. } => {
            terms.insert(term.clone());
        }
        Query::Boolean { clauses, .. } => {
            for (clause, occur) in clauses {
                if *occur != Occur::MustNot {
                    extract_terms(clause, terms)?;
                }
            }
        }
        Query::Phrase { terms: phrase, .. } => terms.extend(phrase.iter().cloned()),
        Query::MultiPhrase { term_arrays, .. } => {
            for array in term_arrays {
                terms.extend(array.iter().cloned());
            }
        }
        Query::ConstantScore { inner, .. } => {
            if let ConstantScoreInner::Query(inner) = inner {
                extract_terms(inner, terms)?;
            }
        }
        Query::MatchAll { .. } => {}
        // Rewritten away above; `MultiTermQuery` does not override
        // `extractTerms`.
        Query::Prefix { .. }
        | Query::Wildcard { .. }
        | Query::TermRange { .. }
        | Query::NumericRange { .. }
        | Query::Fuzzy { .. }
        | Query::Regexp { .. } => return Err(PostingsHighlightError::UnsupportedOperation),
        Query::MoreLikeThis { .. } => {
            return Err(PostingsHighlightError::Search(SearchError::NotBuilt(
                "the mlt? query resolved before highlighting (tasks 1355, 1359)",
            )));
        }
        // `extractTerms` of a `null` clause query; the rewrite before it
        // already throws the same.
        Query::Null => {
            return Err(PostingsHighlightError::Search(SearchError::NullPointer(
                "BooleanQuery.extractTerms of a null clause query",
            )));
        }
    }
    Ok(())
}

/// `String.compareTo`: UTF-16 code units, unsigned.
fn compare_java_strings(left: &str, right: &str) -> Ordering {
    left.encode_utf16().cmp(right.encode_utf16())
}

/// `Arrays.binarySearch(fields, name)` over the sorted names: the index of
/// a name equal to `name`, probing midpoints `(low + high) >>> 1` — which
/// of several equal names it lands on is what `LimitedStoredFieldVisitor`
/// fills.
fn binary_search(names: &[&str], name: &str) -> Option<usize> {
    // `low..=high` is the range still searched; `high` is one past it here
    // so that it never goes below zero.
    let (mut low, mut high) = (0_usize, names.len());
    while low < high {
        let mid = (low + high - 1) / 2;
        match compare_java_strings(names[mid], name) {
            Ordering::Less => low = mid + 1,
            Ordering::Greater => high = mid,
            Ordering::Equal => return Some(mid),
        }
    }
    None
}

/// `loadFieldValues`: per field, per document, the stored string values
/// the `LimitedStoredFieldVisitor` collects — joined with `' '` (a
/// separator only after something and while under `max_length`), cut at
/// `max_length` units. A stored value that is not a string is skipped.
fn load_field_values(
    reader: &IndexReaderView<'_>,
    names: &[&str],
    docs: &[i32],
    max_length: usize,
) -> Result<Vec<Vec<Vec<u16>>>, PostingsHighlightError> {
    let mut contents = vec![vec![Vec::new(); docs.len()]; names.len()];
    for (at, &doc) in docs.iter().enumerate() {
        let (ord, local) = reader.composite().leaf_of(doc).ok_or_else(|| {
            PostingsHighlightError::IllegalArgument(format!(
                "docID must be >= 0 and < maxDoc={} (got docID={doc})",
                reader.max_doc()
            ))
        })?;
        let leaf = reader
            .leaf(ord)
            .ok_or_else(|| SearchError::Corrupt("a leaf the composite lists".to_owned()))?;
        let infos = leaf.segment().field_infos();
        let mut builders: Vec<Vec<u16>> = vec![Vec::new(); names.len()];
        for (number, value) in leaf.document(local)?.fields {
            let Some(info) = infos.by_number(number) else {
                return Err(SearchError::Corrupt(format!(
                    "a stored field numbered {number} the segment does not declare"
                ))
                .into());
            };
            let Some(current) = binary_search(names, &info.info.name) else {
                continue;
            };
            let StoredValue::Text(value) = value else {
                continue;
            };
            let builder = &mut builders[current];
            if !builder.is_empty() && builder.len() < max_length {
                builder.push(u16::from(b' '));
            }
            let value: Vec<u16> = value.encode_utf16().collect();
            if builder.len() + value.len() > max_length {
                let room = max_length.saturating_sub(builder.len());
                builder.extend_from_slice(&value[..room]);
            } else {
                builder.extend_from_slice(&value);
            }
        }
        for (field, builder) in builders.into_iter().enumerate() {
            contents[field][at] = builder;
        }
    }
    Ok(contents)
}

/// `highlightField`: the formatted snippet of each document (sorted ids)
/// that has content and the field's terms in its leaf.
fn highlight_field(
    field: &str,
    contents: &[Vec<u16>],
    terms: &[&[u8]],
    docs: &[i32],
    reader: &IndexReaderView<'_>,
    max_passages: i32,
) -> Result<Vec<(i32, Vec<u16>)>, PostingsHighlightError> {
    let mut highlights = Vec::new();
    for (content, &doc) in contents.iter().zip(docs) {
        if content.is_empty() {
            continue;
        }
        let mut sentences = SentenceBreakIterator::new(content);
        let Some((ord, local)) = reader.composite().leaf_of(doc) else {
            continue;
        };
        let leaf = reader
            .leaf(ord)
            .ok_or_else(|| SearchError::Corrupt("a leaf the composite lists".to_owned()))?;
        if leaf.terms(field)?.is_none() {
            continue;
        }
        let content_length = i32::try_from(content.len()).map_err(|_| {
            SearchError::Corrupt("stored text longer than a Java string".to_owned())
        })?;
        let mut passages = highlight_doc(
            field,
            terms,
            content_length,
            &mut sentences,
            local,
            &leaf,
            max_passages,
        )?;
        if passages.is_empty() {
            passages = empty_highlight(&mut sentences, max_passages);
        }
        if !passages.is_empty() {
            highlights.push((doc, passage_scorer::format(&passages, content)));
        }
    }
    Ok(highlights)
}

/// `"field '" + field + "' was indexed without offsets, cannot highlight"`.
fn without_offsets(field: &str) -> PostingsHighlightError {
    PostingsHighlightError::IllegalArgument(format!(
        "field '{field}' was indexed without offsets, cannot highlight"
    ))
}

/// One term's postings in the document, as `OffsetsEnum`: `position` is
/// how many positions have been read.
struct OffsetsEnum<'a> {
    postings: Box<dyn Postings + 'a>,
    position: i32,
    id: usize,
}

/// `highlightDoc`: sentences as miniature documents, each scored
/// `norm(start) * sum(weight * tf)` over the matches it holds; the best
/// `n`, ascending by start offset, their matches sorted.
fn highlight_doc(
    field: &str,
    terms: &[&[u8]],
    content_length: i32,
    sentences: &mut SentenceBreakIterator<'_>,
    doc: i32,
    leaf: &dyn LeafReaderView,
    n: i32,
) -> Result<Vec<Passage>, PostingsHighlightError> {
    let scorer = PassageScorer::default();
    let mut weights = vec![0.0_f32; terms.len()];
    // One terms enum per term, each positioned on its term, so that every
    // postings enum can borrow its own.
    let mut enums = Vec::with_capacity(terms.len());
    for term in terms {
        let Some(mut terms_enum) = leaf.terms(field)? else {
            return Ok(Vec::new());
        };
        let found = terms_enum.seek_exact(term)?;
        enums.push(found.then_some(terms_enum));
    }
    let mut live: Vec<OffsetsEnum<'_>> = Vec::new();
    for (id, terms_enum) in enums.iter().enumerate() {
        let Some(terms_enum) = terms_enum else {
            continue;
        };
        let mut postings = match terms_enum.postings(PostingsFlags::Offsets) {
            Ok(postings) => postings,
            Err(SearchError::NoPositions(_)) => return Err(without_offsets(field)),
            Err(error) => return Err(error.into()),
        };
        if postings.advance(doc)? == doc {
            weights[id] = scorer.weight(content_length, postings.freq());
            postings.next_position()?;
            live.push(OffsetsEnum {
                postings,
                position: 1,
                id,
            });
        }
    }

    // The offsets queue: least `(startOffset, id)` first; the sentinel
    // (`EMPTY`, id `Integer.MAX_VALUE`) last.
    let mut queue: Vec<usize> = (0..live.len()).collect();
    let mut passages = PassageQueue::new(n);
    let mut current = Passage::default();
    loop {
        let polled = poll_offsets(&mut queue, &live);
        let Some(index) = polled else {
            // The sentinel: start and end offsets `Integer.MAX_VALUE`.
            finish_current(&mut current, &mut passages, &scorer);
            return Ok(passages.into_sorted());
        };
        let off = &mut live[index];
        let mut start = off.postings.start_offset();
        if start == -1 {
            return Err(without_offsets(field));
        }
        let mut end = off.postings.end_offset();
        // LUCENE-5166: a hit spanning the content limit is dropped; later
        // hits may still be valid.
        if start < content_length && end > content_length {
            continue;
        }
        if start >= current.end_offset {
            finish_current(&mut current, &mut passages, &scorer);
            if start >= content_length {
                return Ok(passages.into_sorted());
            }
            current.start_offset = sentences.preceding(start + 1).max(0);
            current.end_offset = sentences.next().min(content_length);
        }
        let mut tf = 0;
        loop {
            tf += 1;
            current.add_match(start, end, terms[off.id]);
            if off.position == off.postings.freq() {
                break; // removed from the queue
            }
            off.position += 1;
            off.postings.next_position()?;
            start = off.postings.start_offset();
            end = off.postings.end_offset();
            if start >= current.end_offset || end > content_length {
                queue.push(index);
                break;
            }
        }
        current.score += weights[off.id] * scorer.tf(tf, current.end_offset - current.start_offset);
    }
}

/// `pq.poll()` over the live offsets enums: the least by start offset,
/// then id; `None` when only the sentinel is left.
fn poll_offsets(queue: &mut Vec<usize>, live: &[OffsetsEnum<'_>]) -> Option<usize> {
    let at = (0..queue.len()).min_by_key(|&at| {
        let off = &live[queue[at]];
        (off.postings.start_offset(), off.id)
    })?;
    Some(queue.swap_remove(at))
}

/// The "new sentence" step of `highlightDoc`: a placed `current` is
/// scored by its start and offered to the passage queue (or reset when it
/// cannot compete); `current` then holds a fresh or recycled passage.
fn finish_current(current: &mut Passage, passages: &mut PassageQueue, scorer: &PassageScorer) {
    if current.start_offset < 0 {
        return;
    }
    current.score *= scorer.norm(current.start_offset);
    if passages.is_full()
        && passages
            .peek()
            .is_some_and(|least| current.score < least.score)
    {
        current.reset(); // cannot compete
        return;
    }
    let placed = std::mem::take(current);
    if let Some(mut evicted) = passages.offer(placed) {
        evicted.reset();
        *current = evicted;
    }
}

/// `getEmptyHighlight`: the first `max_passages` sentences, unscored
/// (`NaN`) and without matches, from an iterator not yet advanced.
fn empty_highlight(sentences: &mut SentenceBreakIterator<'_>, max_passages: i32) -> Vec<Passage> {
    let mut passages = Vec::new();
    let mut pos = sentences.current();
    while i32::try_from(passages.len()).unwrap_or(i32::MAX) < max_passages {
        let next = sentences.next();
        if next == SentenceBreakIterator::DONE {
            break;
        }
        passages.push(Passage {
            start_offset: pos,
            end_offset: next,
            score: f32::NAN,
            matches: Vec::new(),
        });
        pos = next;
    }
    passages
}

/// `PriorityQueue<Passage>` of capacity hint `n`, least first by score,
/// then start offset (`left.startOffset - right.startOffset`), as a binary
/// heap: an offered passage rises past parents it is strictly less than,
/// and the root's replacement sinks below children strictly less than it.
struct PassageQueue {
    heap: Vec<Passage>,
    n: usize,
}

impl PassageQueue {
    fn new(n: i32) -> Self {
        Self {
            heap: Vec::new(),
            n: usize::try_from(n).unwrap_or(0),
        }
    }

    fn compare(left: &Passage, right: &Passage) -> Ordering {
        if left.score < right.score {
            Ordering::Less
        } else if left.score > right.score {
            Ordering::Greater
        } else {
            left.start_offset.cmp(&right.start_offset)
        }
    }

    fn is_full(&self) -> bool {
        self.heap.len() == self.n
    }

    fn peek(&self) -> Option<&Passage> {
        self.heap.first()
    }

    /// `offer(passage)`, then `poll()` when the queue grew past `n`: the
    /// passage polled.
    fn offer(&mut self, passage: Passage) -> Option<Passage> {
        self.heap.push(passage);
        let mut at = self.heap.len() - 1;
        while at > 0 {
            let parent = (at - 1) / 2;
            if Self::compare(&self.heap[at], &self.heap[parent]) == Ordering::Less {
                self.heap.swap(at, parent);
                at = parent;
            } else {
                break;
            }
        }
        (self.heap.len() > self.n).then(|| self.poll())
    }

    fn poll(&mut self) -> Passage {
        let tail = self.heap.len() - 1;
        self.heap.swap(0, tail);
        let least = self.heap.pop().expect("a non-empty queue");
        let mut at = 0;
        loop {
            let left = 2 * at + 1;
            if left >= self.heap.len() {
                break;
            }
            let right = left + 1;
            let child = if right < self.heap.len()
                && Self::compare(&self.heap[right], &self.heap[left]) == Ordering::Less
            {
                right
            } else {
                left
            };
            if Self::compare(&self.heap[child], &self.heap[at]) == Ordering::Less {
                self.heap.swap(at, child);
                at = child;
            } else {
                break;
            }
        }
        least
    }

    /// `toArray`, each passage's matches sorted, then the passages sorted
    /// by start offset (a stable sort).
    fn into_sorted(self) -> Vec<Passage> {
        let mut passages = self.heap;
        for passage in &mut passages {
            passage.sort();
        }
        passages.sort_by_key(|passage| passage.start_offset);
        passages
    }
}
