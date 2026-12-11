//! `WeightedSpanTermExtractor` as `QueryScorer(query)` runs it (QI §6.2.2),
//! ported from the Apache-licensed Lucene 4.7.2 sources `oak-lucene`
//! 1.90.0 inlines: `highlight/WeightedSpanTermExtractor.java`,
//! `highlight/WeightedSpanTerm.java`, and the span classes it turns
//! phrases into — `search/spans/{SpanTermQuery,SpanOrQuery,SpanNearQuery,
//! TermSpans,NearSpansOrdered,NearSpansUnordered}.java` over
//! `util/PriorityQueue.java` (in `memory_index`).
//!
//! The scorer has no field, so every term of the query counts whatever its
//! field, keyed by its text. Prohibited clauses are skipped. A term query
//! weighs its boost; a phrase becomes a `SpanNearQuery` whose matches in
//! the one-document [`MemoryIndex`] make its terms position-sensitive; a
//! multi-term query is rewritten against that index with
//! `SCORING_BOOLEAN_QUERY_REWRITE` (the caller's [`ScoringRewrite`] hook)
//! and its terms extracted.

use std::collections::{BTreeMap, HashMap};

use super::memory_index::{MemoryIndex, PriorityQueue, ShadowedLeaf, TermSpans, offset_limited};
use super::{HighlightError, MAX_DOC_CHARS_TO_ANALYZE, ScoringRewrite};
use crate::index::lucene::analysis::Token;
use crate::index::lucene::analysis::custom::AnalysisError;
use crate::index::lucene::search::api::{
    ConstantScoreInner, NO_MORE_DOCS, Occur, Query, SearchError, Term,
};
use crate::index::lucene::search::text::query_text::term_text;

/// `WeightedSpanTerm`: a term's weight and, for a term from a span query,
/// the position spans it scores in.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct WeightedSpanTerm {
    /// `weight`.
    pub(super) weight: f32,
    /// `positionSensitive`.
    pub(super) position_sensitive: bool,
    /// `positionSpans`: `(start, end)`, both inclusive, in insertion
    /// order.
    pub(super) spans: Vec<(i32, i32)>,
}

impl WeightedSpanTerm {
    /// `checkPosition`.
    pub(super) fn check_position(&self, position: i32) -> bool {
        self.spans
            .iter()
            .any(|&(start, end)| position >= start && position <= end)
    }
}

/// The extractor's `PositionCheckingMap`, keyed by the exact UTF-16 of the
/// term's Java text: `QueryScorer.getTokenScore` looks up
/// `termAtt.toString()`, whose unpaired surrogate is no U+FFFD.
pub(super) type WeightedTerms = HashMap<Vec<u16>, WeightedSpanTerm>;

/// `Term.text()`, as the UTF-16 units of the Java string it returns.
fn text_units(bytes: &[u8]) -> Vec<u16> {
    term_text(bytes).encode_utf16().collect()
}

/// `PositionCheckingMap.put`: the new value replaces the old, and stays
/// position-insensitive if the old one was.
fn put(terms: &mut WeightedTerms, key: Vec<u16>, value: WeightedSpanTerm) {
    let mut value = value;
    if let Some(previous) = terms.get(&key)
        && !previous.position_sensitive
    {
        value.position_sensitive = false;
    }
    terms.insert(key, value);
}

/// What `getWeightedSpanTerms` extracted, and what its token stream became.
pub(super) struct Extraction {
    /// The weighted terms.
    pub(super) terms: WeightedTerms,
    /// `Some(count)` when the extractor built its memory index: the stream
    /// was wrapped in `CachingTokenFilter(OffsetLimitTokenFilter(…))`,
    /// and highlighting replays its first `count` tokens. `None` when it
    /// highlights the analyzer's stream itself.
    pub(super) cached: Option<usize>,
}

/// `getWeightedSpanTerms(query, tokenStream, null)` with
/// `setExpandMultiTermQuery(true)` and the highlighter's
/// `maxDocCharsToAnalyze`.
///
/// A `failure` the analyzer raises after `tokens` surfaces here when the
/// memory index's offset-limited pull reaches it (`MemoryIndex.addField`
/// rethrows it).
pub(super) fn extract(
    query: &Query,
    tokens: &[Token],
    failure: Option<&AnalysisError>,
    multi_term: &mut ScoringRewrite<'_>,
) -> Result<Extraction, HighlightError> {
    let mut extractor = Extractor {
        tokens,
        failure,
        index: None,
        multi_term,
    };
    let mut terms = WeightedTerms::new();
    extractor.extract(query, &mut terms)?;
    Ok(Extraction {
        terms,
        cached: extractor.index.map(|(_, count)| count),
    })
}

struct Extractor<'a, 'h, 'r> {
    tokens: &'a [Token],
    failure: Option<&'a AnalysisError>,
    /// The memory index once `getLeafContext` built it, with how many
    /// tokens it cached.
    index: Option<(MemoryIndex, usize)>,
    multi_term: &'h mut ScoringRewrite<'r>,
}

/// A span query as the extractor builds them: the term's field plays no
/// part, as the memory index answers every field.
enum SpanQuery {
    /// `SpanTermQuery`: the term's bytes.
    Term(Vec<u8>),
    /// `SpanOrQuery`.
    Or(Vec<SpanQuery>),
    /// `SpanNearQuery`.
    Near {
        clauses: Vec<SpanQuery>,
        slop: i32,
        in_order: bool,
    },
}

impl SpanQuery {
    /// Whether `collectSpanQueryFields` finds a field: some `SpanTermQuery`
    /// is reachable. The extractor reads spans once per field it finds,
    /// and every pass yields the same spans, so one pass stands for all.
    fn has_field(&self) -> bool {
        match self {
            Self::Term(_) => true,
            Self::Or(clauses) | Self::Near { clauses, .. } => clauses.iter().any(Self::has_field),
        }
    }

    /// `extractTerms`, in clause order.
    fn terms<'s>(&'s self, into: &mut Vec<&'s [u8]>) {
        match self {
            Self::Term(bytes) => into.push(bytes),
            Self::Or(clauses) | Self::Near { clauses, .. } => {
                for clause in clauses {
                    clause.terms(into);
                }
            }
        }
    }
}

impl Extractor<'_, '_, '_> {
    /// `extract(query, terms)`.
    fn extract(&mut self, query: &Query, terms: &mut WeightedTerms) -> Result<(), HighlightError> {
        match query {
            Query::Boolean { clauses, .. } => {
                for (clause, occur) in clauses {
                    if *occur != Occur::MustNot {
                        self.extract(clause, terms)?;
                    }
                }
            }
            Query::Phrase {
                terms: phrase,
                positions,
                slop,
                boost,
            } => {
                let slop = phrase_slop(*slop, positions);
                let near = SpanQuery::Near {
                    clauses: phrase
                        .iter()
                        .map(|term| SpanQuery::Term(term.bytes.clone()))
                        .collect(),
                    slop,
                    in_order: slop == 0,
                };
                self.extract_span_terms(terms, &near, *boost)?;
            }
            Query::Term { term, boost } => {
                let weighted = WeightedSpanTerm {
                    weight: *boost,
                    position_sensitive: false,
                    spans: Vec::new(),
                };
                put(terms, text_units(&term.bytes), weighted);
            }
            Query::ConstantScore { inner, .. } => {
                // `getQuery()` is null for a filter.
                if let ConstantScoreInner::Query(inner) = inner {
                    self.extract(inner, terms)?;
                }
            }
            Query::MultiPhrase {
                term_arrays,
                positions,
                slop,
                boost,
                ..
            } => {
                if let Some(near) = multi_phrase_spans(term_arrays, positions, *slop)? {
                    self.extract_span_terms(terms, &near, *boost)?;
                }
            }
            Query::Prefix { .. }
            | Query::Wildcard { .. }
            | Query::TermRange { .. }
            | Query::NumericRange { .. }
            | Query::Fuzzy { .. }
            | Query::Regexp { .. } => {
                let index = &leaf(&mut self.index, self.tokens, self.failure)?.0;
                let rewritten = (self.multi_term)(query, &ShadowedLeaf::new(index))
                    .map_err(HighlightError::Search)?;
                self.extract(&rewritten, terms)?;
            }
            Query::MatchAll { .. } => {
                // `rewrite` returns the query itself, so nothing is
                // extracted; asking for the reader still builds the index.
                leaf(&mut self.index, self.tokens, self.failure)?;
            }
            Query::MoreLikeThis { .. } => {
                return Err(HighlightError::Search(SearchError::NotBuilt(
                    "the mlt? query resolved before highlighting (tasks 1355, 1359)",
                )));
            }
        }
        Ok(())
    }

    /// `extractWeightedSpanTerms(terms, spanQuery)`.
    fn extract_span_terms(
        &mut self,
        terms: &mut WeightedTerms,
        query: &SpanQuery,
        boost: f32,
    ) -> Result<(), HighlightError> {
        if !query.has_field() {
            return Ok(());
        }
        let index = &leaf(&mut self.index, self.tokens, self.failure)?.0;
        let mut spans = Spans::of(query, index);
        let mut positions = Vec::new();
        while spans.next() {
            positions.push((spans.start(), spans.end().wrapping_sub(1)));
        }
        if positions.is_empty() {
            return Ok(());
        }
        let mut query_terms = Vec::new();
        query.terms(&mut query_terms);
        // `extractTerms` fills a set.
        let mut seen = Vec::new();
        query_terms.retain(|bytes| {
            let fresh = !seen.contains(bytes);
            if fresh {
                seen.push(*bytes);
            }
            fresh
        });
        for bytes in query_terms {
            let text = text_units(bytes);
            if let Some(existing) = terms.get_mut(&text) {
                existing.spans.extend_from_slice(&positions);
            } else {
                let weighted = WeightedSpanTerm {
                    weight: boost,
                    position_sensitive: true,
                    spans: positions.clone(),
                };
                terms.insert(text, weighted);
            }
        }
        Ok(())
    }
}

/// `getLeafContext`: the memory index over the offset-limited, cached
/// stream, built once.
fn leaf<'x>(
    index: &'x mut Option<(MemoryIndex, usize)>,
    tokens: &[Token],
    failure: Option<&AnalysisError>,
) -> Result<&'x (MemoryIndex, usize), HighlightError> {
    if index.is_none() {
        let (count, pulls_past) = offset_limited(tokens, MAX_DOC_CHARS_TO_ANALYZE);
        if pulls_past && let Some(failure) = failure {
            return Err(HighlightError::Analysis(failure.clone()));
        }
        *index = Some((MemoryIndex::new(&tokens[..count]), count));
    }
    Ok(index.as_ref().expect("built above"))
}

/// The phrase's slop plus its largest position increment when that exceeds
/// one (Java `int` arithmetic).
fn phrase_slop(slop: i32, positions: &[i32]) -> i32 {
    let Some((&first, rest)) = positions.split_first() else {
        return slop;
    };
    let mut last = first;
    let mut largest = 0i32;
    for &position in rest {
        let increment = position.wrapping_sub(last);
        if increment > largest {
            largest = increment;
        }
        last = position;
    }
    if largest > 1 {
        slop.wrapping_add(largest)
    } else {
        slop
    }
}

/// The `SpanNearQuery` of `SpanOrQuery`s a `MultiPhraseQuery` becomes, or
/// `None` when it has no positions.
///
/// Lucene allocates one list per position up to the largest
/// (`new List[maxPosition + 1]`), so a negative length throws
/// `NegativeArraySizeException` and a negative position
/// `ArrayIndexOutOfBoundsException`.
fn multi_phrase_spans(
    term_arrays: &[Vec<Term>],
    positions: &[i32],
    slop: i32,
) -> Result<Option<SpanQuery>, HighlightError> {
    let Some(&final_position) = positions.last() else {
        return Ok(None);
    };
    let mut max_position = final_position;
    for &position in &positions[..positions.len() - 1] {
        if position > max_position {
            max_position = position;
        }
    }
    if max_position == i32::MAX || max_position < -1 {
        return Err(HighlightError::Runtime("NegativeArraySizeException"));
    }
    let mut disjuncts: BTreeMap<i32, Vec<SpanQuery>> = BTreeMap::new();
    for (terms, &position) in term_arrays.iter().zip(positions) {
        if position < 0 {
            return Err(HighlightError::Runtime("ArrayIndexOutOfBoundsException"));
        }
        let disjunct = disjuncts.entry(position).or_default();
        disjunct.extend(terms.iter().map(|term| SpanQuery::Term(term.bytes.clone())));
    }
    let gaps = (max_position + 1) - disjuncts.len() as i32;
    let clauses = disjuncts.into_values().map(SpanQuery::Or).collect();
    Ok(Some(SpanQuery::Near {
        clauses,
        slop: slop.wrapping_add(gaps),
        in_order: slop == 0,
    }))
}

/// `Spans` over the one document. Every span that is positioned sits on
/// document 0, so the classes' document-alignment steps (`toSameDoc`,
/// `skipTo`) never move anything and are reduced to that fact.
enum Spans<'i> {
    /// `TermSpans`, or `EMPTY_TERM_SPANS` for an absent term (`None`).
    Term(Option<TermSpans<'i>>),
    /// The anonymous `Spans` of `SpanOrQuery`.
    Or(OrSpans<'i>),
    /// `NearSpansOrdered`.
    Ordered(Box<OrderedSpans<'i>>),
    /// `NearSpansUnordered`.
    Unordered(Box<UnorderedSpans<'i>>),
}

impl<'i> Spans<'i> {
    /// `query.getSpans(context, liveDocs, termContexts)`.
    fn of(query: &SpanQuery, index: &'i MemoryIndex) -> Self {
        match query {
            SpanQuery::Term(bytes) => {
                Self::Term(index.occurrences(bytes).map(|occurrences| TermSpans {
                    occurrences,
                    doc: -1,
                    freq: 0,
                    count: 0,
                    position: 0,
                }))
            }
            SpanQuery::Or(clauses) | SpanQuery::Near { clauses, .. } if clauses.len() == 1 => {
                Self::of(&clauses[0], index)
            }
            SpanQuery::Or(clauses) => Self::Or(OrSpans {
                subs: clauses
                    .iter()
                    .map(|clause| Self::of(clause, index))
                    .collect(),
                queue: None,
            }),
            SpanQuery::Near { clauses, .. } if clauses.is_empty() => Self::Or(OrSpans {
                subs: Vec::new(),
                queue: None,
            }),
            SpanQuery::Near {
                clauses,
                slop,
                in_order: true,
            } => Self::Ordered(Box::new(OrderedSpans {
                subs: clauses
                    .iter()
                    .map(|clause| Self::of(clause, index))
                    .collect(),
                allowed_slop: *slop,
                first_time: true,
                more: false,
                in_same_doc: false,
                match_start: -1,
                match_end: -1,
            })),
            SpanQuery::Near {
                clauses,
                slop,
                in_order: false,
            } => {
                let cells: Vec<Spans<'i>> = clauses
                    .iter()
                    .map(|clause| Self::of(clause, index))
                    .collect();
                Self::Unordered(Box::new(UnorderedSpans {
                    lengths: vec![-1; cells.len()],
                    list: Vec::new(),
                    cells,
                    slop: *slop,
                    total_length: 0,
                    queue: PriorityQueue::default(),
                    max: None,
                    more: true,
                    first_time: true,
                }))
            }
        }
    }

    fn next(&mut self) -> bool {
        match self {
            Self::Term(None) => false,
            Self::Term(Some(spans)) => spans.next(),
            Self::Or(spans) => spans.next(),
            Self::Ordered(spans) => spans.next(),
            Self::Unordered(spans) => spans.next(),
        }
    }

    fn doc(&self) -> i32 {
        match self {
            Self::Term(None) => NO_MORE_DOCS,
            Self::Term(Some(spans)) => spans.doc,
            Self::Or(spans) => spans.top().map_or(NO_MORE_DOCS, Spans::doc),
            // `matchDoc` is the one document once a match is found.
            Self::Ordered(_) => 0,
            Self::Unordered(spans) => spans.min().map_or(NO_MORE_DOCS, Spans::doc),
        }
    }

    fn start(&self) -> i32 {
        match self {
            Self::Term(None) => -1,
            Self::Term(Some(spans)) => spans.position,
            Self::Or(spans) => spans.top().map_or(-1, Spans::start),
            Self::Ordered(spans) => spans.match_start,
            Self::Unordered(spans) => spans.min().map_or(-1, Spans::start),
        }
    }

    fn end(&self) -> i32 {
        match self {
            Self::Term(None) => -1,
            Self::Term(Some(spans)) => spans.position.wrapping_add(1),
            Self::Or(spans) => spans.top().map_or(-1, Spans::end),
            Self::Ordered(spans) => spans.match_end,
            Self::Unordered(spans) => spans.max.map_or(-1, |max| spans.cells[max].end()),
        }
    }
}

/// `NearSpansOrdered.docSpansOrdered(start1, end1, start2, end2)`.
const fn ordered(start1: i32, end1: i32, start2: i32, end2: i32) -> bool {
    if start1 == start2 {
        end1 < end2
    } else {
        start1 < start2
    }
}

/// `docSpansOrdered(spans1, spans2)`, documents aside.
fn spans_ordered(first: &Spans<'_>, second: &Spans<'_>) -> bool {
    ordered(first.start(), first.end(), second.start(), second.end())
}

/// The queues' `lessThan`: document, then [`spans_ordered`].
fn spans_less(first: &Spans<'_>, second: &Spans<'_>) -> bool {
    if first.doc() == second.doc() {
        spans_ordered(first, second)
    } else {
        first.doc() < second.doc()
    }
}

/// `SpanOrQuery`'s spans: the clauses' spans merged through a `SpanQueue`.
struct OrSpans<'i> {
    subs: Vec<Spans<'i>>,
    queue: Option<PriorityQueue>,
}

impl<'i> OrSpans<'i> {
    fn top(&self) -> Option<&Spans<'i>> {
        let top = self.queue.as_ref()?.top()?;
        self.subs.get(top)
    }

    fn next(&mut self) -> bool {
        let subs = &mut self.subs;
        let Some(queue) = &mut self.queue else {
            // `initSpanQueue(-1)`.
            let mut queue = PriorityQueue::default();
            for index in 0..subs.len() {
                if subs[index].next() {
                    queue.add(index, &|a, b| spans_less(&subs[a], &subs[b]));
                }
            }
            let found = queue.size() != 0;
            self.queue = Some(queue);
            return found;
        };
        let Some(top) = queue.top() else {
            return false;
        };
        if subs[top].next() {
            queue.update_top(&|a, b| spans_less(&subs[a], &subs[b]));
            return true;
        }
        queue.pop(&|a, b| spans_less(&subs[a], &subs[b]));
        queue.size() != 0
    }
}

/// `NearSpansOrdered`.
struct OrderedSpans<'i> {
    subs: Vec<Spans<'i>>,
    allowed_slop: i32,
    first_time: bool,
    more: bool,
    in_same_doc: bool,
    match_start: i32,
    match_end: i32,
}

impl OrderedSpans<'_> {
    fn next(&mut self) -> bool {
        if self.first_time {
            self.first_time = false;
            for sub in &mut self.subs {
                if !sub.next() {
                    self.more = false;
                    return false;
                }
            }
            self.more = true;
        }
        // `advanceAfterOrdered`; `toSameDoc` finds every sub-span on the
        // one document.
        while self.more {
            self.in_same_doc = true;
            if self.stretch_to_order() && self.shrink_to_after_shortest_match() {
                return true;
            }
        }
        false
    }

    fn stretch_to_order(&mut self) -> bool {
        let mut i = 1;
        while self.in_same_doc && i < self.subs.len() {
            while !spans_ordered(&self.subs[i - 1], &self.subs[i]) {
                if !self.subs[i].next() {
                    self.in_same_doc = false;
                    self.more = false;
                    break;
                }
            }
            i += 1;
        }
        self.in_same_doc
    }

    fn shrink_to_after_shortest_match(&mut self) -> bool {
        let last = &self.subs[self.subs.len() - 1];
        self.match_start = last.start();
        self.match_end = last.end();
        let mut match_slop = 0i32;
        let mut last_start = self.match_start;
        let mut last_end = self.match_end;
        for i in (0..self.subs.len() - 1).rev() {
            let previous = &mut self.subs[i];
            let mut previous_start = previous.start();
            let mut previous_end = previous.end();
            loop {
                if !previous.next() {
                    self.in_same_doc = false;
                    self.more = false;
                    break;
                }
                let (start, end) = (previous.start(), previous.end());
                if !ordered(start, end, last_start, last_end) {
                    break;
                }
                previous_start = start;
                previous_end = end;
            }
            if self.match_start > previous_end {
                match_slop = match_slop.wrapping_add(self.match_start.wrapping_sub(previous_end));
            }
            self.match_start = previous_start;
            last_start = previous_start;
            last_end = previous_end;
        }
        match_slop <= self.allowed_slop
    }
}

/// `NearSpansUnordered`: its cells in query order, the cell list (by index)
/// and the `CellQueue`.
struct UnorderedSpans<'i> {
    cells: Vec<Spans<'i>>,
    /// Each cell's current length, `-1` before its first position.
    lengths: Vec<i32>,
    /// The linked list `first → … → last`, in order; it is only ever
    /// built in query order here, as the document never changes.
    list: Vec<usize>,
    slop: i32,
    total_length: i32,
    queue: PriorityQueue,
    max: Option<usize>,
    more: bool,
    first_time: bool,
}

impl<'i> UnorderedSpans<'i> {
    fn min(&self) -> Option<&Spans<'i>> {
        self.queue.top().and_then(|top| self.cells.get(top))
    }

    /// `SpansCell.next()`: `adjust(spans.next())`.
    fn cell_next(&mut self, cell: usize) -> bool {
        let condition = self.cells[cell].next();
        if self.lengths[cell] != -1 {
            self.total_length = self.total_length.wrapping_sub(self.lengths[cell]);
        }
        if condition {
            let spans = &self.cells[cell];
            self.lengths[cell] = spans.end().wrapping_sub(spans.start());
            self.total_length = self.total_length.wrapping_add(self.lengths[cell]);
            let is_max = self.max.is_none_or(|max| {
                let max = &self.cells[max];
                spans.doc() > max.doc() || (spans.doc() == max.doc() && spans.end() > max.end())
            });
            if is_max {
                self.max = Some(cell);
            }
        }
        self.more = condition;
        condition
    }

    fn next(&mut self) -> bool {
        if self.first_time {
            // `initList(true)`, then `listToQueue()`.
            let mut i = 0;
            while self.more && i < self.cells.len() {
                self.more = self.cell_next(i);
                if self.more {
                    self.list.push(i);
                }
                i += 1;
            }
            self.queue.clear();
            let cells = &self.cells;
            for &cell in &self.list {
                self.queue
                    .add(cell, &|a, b| spans_less(&cells[a], &cells[b]));
            }
            self.first_time = false;
        } else if self.more {
            self.advance_min();
        }
        while self.more {
            if self.at_match() {
                return true;
            }
            self.advance_min();
        }
        false
    }

    /// `more = min().next(); if (more) queue.updateTop();`.
    fn advance_min(&mut self) {
        let Some(min) = self.queue.top() else {
            self.more = false;
            return;
        };
        if self.cell_next(min) {
            let cells = &self.cells;
            self.queue
                .update_top(&|a, b| spans_less(&cells[a], &cells[b]));
        } else {
            self.more = false;
        }
    }

    fn at_match(&self) -> bool {
        let (Some(min), Some(max)) = (self.min(), self.max.map(|max| &self.cells[max])) else {
            return false;
        };
        min.doc() == max.doc()
            && max
                .end()
                .wrapping_sub(min.start())
                .wrapping_sub(self.total_length)
                <= self.slop
    }
}

#[cfg(test)]
#[allow(clippy::float_cmp, reason = "the weights are exact boosts")]
mod tests {
    use super::*;

    fn key(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn tokens(words: &str) -> Vec<Token> {
        let mut offset = 0;
        words
            .split(' ')
            .map(|word| {
                let start = offset;
                offset += word.len() as i32 + 1;
                Token {
                    term: word.to_owned(),
                    term_utf16: word.encode_utf16().collect(),
                    position_increment: 1,
                    start_offset: start,
                    end_offset: start + word.len() as i32,
                    token_type: "<ALPHANUM>".to_owned(),
                    payload: None,
                }
            })
            .collect()
    }

    fn term(text: &str) -> Term {
        Term {
            field: ":fulltext".to_owned(),
            bytes: text.as_bytes().to_vec(),
        }
    }

    fn spans_of(query: &SpanQuery, words: &str) -> Vec<(i32, i32)> {
        let index = MemoryIndex::new(&tokens(words));
        let mut spans = Spans::of(query, &index);
        let mut found = Vec::new();
        while spans.next() {
            found.push((spans.start(), spans.end()));
        }
        found
    }

    fn near(words: &[&str], slop: i32, in_order: bool) -> SpanQuery {
        SpanQuery::Near {
            clauses: words
                .iter()
                .map(|word| SpanQuery::Term(word.as_bytes().to_vec()))
                .collect(),
            slop,
            in_order,
        }
    }

    fn no_rewrite(
        _: &Query,
        _: &dyn crate::index::lucene::search::api::LeafReaderView,
    ) -> Result<Query, SearchError> {
        Err(SearchError::NotBuilt("test"))
    }

    // The span expectations are what Lucene 4.7.2's `SpanNearQuery` spans
    // over a `MemoryIndex` (the image's `oak-lucene` bundle) return for the
    // same whitespace-split texts: the `spans` rows of
    // `crates/froe-cli/tests/interop/judge/HighlightVectors.java`.
    #[test]
    fn ordered_spans_find_the_shortest_matches() {
        let text = "a b a b c a x b";
        assert_eq!(
            spans_of(&near(&["a", "b"], 0, true), text),
            vec![(0, 2), (2, 4)]
        );
        // Slop 1 also takes "a x b".
        assert_eq!(
            spans_of(&near(&["a", "b"], 1, true), text),
            vec![(0, 2), (2, 4), (5, 8)]
        );
        assert_eq!(spans_of(&near(&["a", "z"], 3, true), text), vec![]);
        assert_eq!(
            spans_of(&near(&["a", "a"], 0, true), "a a a"),
            vec![(0, 2), (1, 3)]
        );
    }

    #[test]
    fn unordered_spans_match_either_order_within_slop() {
        let text = "b a x a b";
        assert_eq!(
            spans_of(&near(&["a", "b"], 0, false), text),
            vec![(0, 2), (3, 5)]
        );
        assert_eq!(
            spans_of(&near(&["a", "b"], 1, false), text),
            vec![(0, 2), (3, 5)]
        );
        assert_eq!(
            spans_of(&near(&["a", "b", "c"], 2, false), "a b c a b c b a"),
            vec![(0, 3), (1, 4), (2, 5), (3, 6), (4, 8), (5, 8)]
        );
        assert_eq!(
            spans_of(&near(&["a", "b", "c"], 1, true), "c b a x a b"),
            vec![]
        );
    }

    #[test]
    fn or_spans_merge_in_position_order() {
        let query = SpanQuery::Or(vec![
            SpanQuery::Term(b"b".to_vec()),
            SpanQuery::Term(b"a".to_vec()),
            SpanQuery::Term(b"q".to_vec()),
        ]);
        assert_eq!(spans_of(&query, "a b c a"), vec![(0, 1), (1, 2), (3, 4)]);
        assert_eq!(spans_of(&SpanQuery::Or(Vec::new()), "a"), vec![]);
    }

    #[test]
    fn phrase_slop_adds_the_largest_gap() {
        assert_eq!(phrase_slop(0, &[0, 1, 2]), 0);
        assert_eq!(phrase_slop(0, &[0, 2]), 2);
        assert_eq!(phrase_slop(1, &[0, 3, 4, 6]), 4);
        assert_eq!(phrase_slop(2, &[]), 2);
    }

    #[test]
    fn terms_queries_and_phrases_extract_weights_and_spans() {
        let query = Query::Boolean {
            clauses: vec![
                (
                    Query::Phrase {
                        terms: vec![term("quick"), term("fox")],
                        positions: vec![0, 1],
                        slop: 0,
                        boost: 2.0,
                    },
                    Occur::Must,
                ),
                (
                    Query::Term {
                        term: term("dog"),
                        boost: 0.5,
                    },
                    Occur::Should,
                ),
                (
                    Query::Term {
                        term: term("cat"),
                        boost: 1.0,
                    },
                    Occur::MustNot,
                ),
            ],
            disable_coord: false,
            minimum_should_match: 0,
            boost: 1.0,
        };
        let tokens = tokens("the quick fox saw a quick dog and a cat fox");
        let extraction = extract(&query, &tokens, None, &mut no_rewrite).expect("extracts");
        assert_eq!(extraction.cached, Some(tokens.len()));
        let terms = extraction.terms;
        assert_eq!(terms.len(), 3);
        let quick = &terms[&key("quick")];
        assert!(quick.position_sensitive);
        assert_eq!(quick.weight, 2.0);
        assert_eq!(quick.spans, vec![(1, 2)]);
        assert_eq!(terms[&key("fox")].spans, vec![(1, 2)]);
        assert!(!terms[&key("dog")].position_sensitive);
        assert_eq!(terms[&key("dog")].weight, 0.5);
        assert!(!terms.contains_key(&key("cat")));
    }

    #[test]
    fn a_term_query_keeps_a_phrase_term_position_insensitive() {
        let phrase = Query::Phrase {
            terms: vec![term("a"), term("b")],
            positions: vec![0, 1],
            slop: 0,
            boost: 3.0,
        };
        let a = Query::Term {
            term: term("a"),
            boost: 1.5,
        };
        let tokens = tokens("a b a");
        let boolean = |clauses: Vec<Query>| Query::Boolean {
            clauses: clauses.into_iter().map(|q| (q, Occur::Should)).collect(),
            disable_coord: false,
            minimum_should_match: 0,
            boost: 1.0,
        };
        // Term first: the phrase adds spans but keeps its weight and its
        // insensitivity.
        let terms = extract(
            &boolean(vec![a.clone(), phrase.clone()]),
            &tokens,
            None,
            &mut no_rewrite,
        )
        .expect("extracts")
        .terms;
        assert_eq!(terms[&key("a")].weight, 1.5);
        assert!(!terms[&key("a")].position_sensitive);
        assert_eq!(terms[&key("a")].spans, vec![(0, 1)]);
        // Phrase first: the term query replaces it whole.
        let terms = extract(&boolean(vec![phrase, a]), &tokens, None, &mut no_rewrite)
            .expect("extracts")
            .terms;
        assert_eq!(terms[&key("a")].weight, 1.5);
        assert!(!terms[&key("a")].position_sensitive);
        assert!(terms[&key("a")].spans.is_empty());
        assert!(terms[&key("b")].position_sensitive);
    }

    #[test]
    fn multi_phrase_becomes_a_near_of_ors_with_gaps_in_the_slop() {
        let Some(SpanQuery::Near {
            clauses,
            slop,
            in_order,
        }) = multi_phrase_spans(
            &[vec![term("a"), term("b")], vec![term("c")], vec![term("d")]],
            &[0, 3, 0],
            0,
        )
        .expect("valid positions")
        else {
            panic!("a near query");
        };
        assert_eq!(clauses.len(), 2);
        // Positions 1 and 2 are gaps; the order stays exact (slop 0).
        assert_eq!(slop, 2);
        assert!(in_order);
        assert!(matches!(
            multi_phrase_spans(&[vec![term("a")]], &[-1], 0),
            Err(HighlightError::Runtime("ArrayIndexOutOfBoundsException"))
        ));
        assert!(
            multi_phrase_spans(&[], &[], 0)
                .expect("no positions")
                .is_none()
        );
    }

    #[test]
    fn term_and_filter_queries_build_no_index() {
        let query = Query::ConstantScore {
            inner: ConstantScoreInner::MultiTermFilter(Box::new(Query::Prefix {
                prefix: term("f"),
                boost: 1.0,
            })),
            boost: 1.0,
        };
        let extraction = extract(&query, &tokens("fox"), None, &mut no_rewrite).expect("extracts");
        assert!(extraction.terms.is_empty());
        assert_eq!(extraction.cached, None);
        let all = extract(
            &Query::MatchAll { boost: 1.0 },
            &tokens("fox"),
            None,
            &mut no_rewrite,
        )
        .expect("extracts");
        assert_eq!(all.cached, Some(1));
    }
}
