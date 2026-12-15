//! `PhraseQuery.PhraseWeight` and `MultiPhraseQuery.MultiPhraseWeight`
//! with `ExactPhraseScorer` and `UnionDocsAndPositionsEnum` (QI §5.5.7),
//! ported from `search/PhraseQuery.java`, `search/MultiPhraseQuery.java`
//! and `search/ExactPhraseScorer.java`. The sloppy scorer is in `sloppy`.
//!
//! Both weights are one type here: a `PhraseQuery` is a multi-phrase whose
//! every position holds one term, and the two classes' scorers differ only
//! where a position holds several (a union of their postings).

mod sloppy;

use std::cmp::Ordering;

use super::{SimScorer, complex, compute_weight, no_matching_term, plain};
use crate::index::lucene::search::api::{
    DocIdSetIterator, Explanation, LeafReaderView, NO_MORE_DOCS, Postings, PostingsFlags, Scorer,
    SearchError, Term, Weight,
};
use crate::index::lucene::search::reader::view::IndexReaderView;
use crate::index::lucene::search::scoring::similarity::normalization::IdfStats;
use crate::java_number::float_to_string;

use sloppy::SloppyPhraseScorer;

/// A scorer used as Lucene forbids (a Java `NullPointerException` or
/// out-of-bounds access); nothing in froe does.
fn misuse(what: &str) -> SearchError {
    SearchError::Corrupt(format!("scorer misuse: {what}"))
}

/// `PhraseQuery.PhraseWeight` or `MultiPhraseQuery.MultiPhraseWeight`.
pub(crate) struct PhraseWeight {
    /// The field; `None` for one holding an unpaired surrogate, which no
    /// index holds.
    field: Option<String>,
    /// The terms at each position, in insertion order.
    term_arrays: Vec<Vec<Term>>,
    positions: Vec<i32>,
    slop: i32,
    /// The query's `toString()`, for `explain`.
    text: String,
    idf: Explanation,
    stats: IdfStats,
}

impl PhraseWeight {
    /// `new PhraseWeight(searcher)` for a `PhraseQuery` of at least two
    /// terms (fewer are rewritten away, QI §5.3.1): `terms[i]` at
    /// `positions[i]`, the field the first term's, the idf summed over the
    /// terms in order.
    ///
    /// # Errors
    ///
    /// A terms dictionary that cannot be read, or no terms.
    pub(crate) fn phrase(
        reader: &IndexReaderView<'_>,
        terms: &[Term],
        positions: &[i32],
        slop: i32,
        boost: f32,
        text: String,
    ) -> Result<Self, SearchError> {
        let field = terms
            .first()
            .ok_or_else(|| misuse("a PhraseWeight without terms"))?
            .field
            .as_str()
            .map(str::to_owned);
        let arrays = terms.iter().map(|term| vec![term.clone()]).collect();
        Self::build(reader, field, arrays, positions, slop, boost, text)
    }

    /// `new MultiPhraseWeight(searcher)` for a `MultiPhraseQuery` of at
    /// least two positions (fewer are rewritten away, QI §5.3.1): the idf
    /// summed over every term of every array, in order.
    ///
    /// # Errors
    ///
    /// A terms dictionary that cannot be read.
    pub(crate) fn multi_phrase(
        reader: &IndexReaderView<'_>,
        field: &crate::java_text::JavaText,
        term_arrays: &[Vec<Term>],
        positions: &[i32],
        slop: i32,
        boost: f32,
        text: String,
    ) -> Result<Self, SearchError> {
        Self::build(
            reader,
            field.as_str().map(str::to_owned),
            term_arrays.to_vec(),
            positions,
            slop,
            boost,
            text,
        )
    }

    fn build(
        reader: &IndexReaderView<'_>,
        field: Option<String>,
        term_arrays: Vec<Vec<Term>>,
        positions: &[i32],
        slop: i32,
        boost: f32,
        text: String,
    ) -> Result<Self, SearchError> {
        if term_arrays.is_empty() || term_arrays.len() != positions.len() {
            return Err(misuse("a phrase weight without one position per term"));
        }
        // Every term of a phrase is of its field (`PhraseQuery.add` and
        // `MultiPhraseQuery.add` refuse any other).
        let bytes: Vec<&[u8]> = term_arrays
            .iter()
            .flatten()
            .map(|term| term.bytes.as_slice())
            .collect();
        let (idf, stats) = compute_weight(reader, field.as_deref(), &bytes, boost)?;
        Ok(Self {
            field,
            term_arrays,
            positions: positions.to_vec(),
            slop,
            text,
            idf,
            stats,
        })
    }

    /// `scorer(context, …)`, concretely typed for `explain`.
    fn phrase_scorer<'a>(
        &'a self,
        leaf: &'a dyn LeafReaderView,
    ) -> Result<Option<PhraseScorer<'a>>, SearchError> {
        let Some(field) = self.field.as_deref() else {
            return Ok(None);
        };
        if leaf.terms(field)?.is_none() {
            return Ok(None);
        }
        let mut postings = Vec::with_capacity(self.term_arrays.len());
        for (terms, &position) in self.term_arrays.iter().zip(&self.positions) {
            let (enumerated, doc_freq): (Box<dyn Postings + 'a>, i32) =
                if let [term] = terms.as_slice() {
                    let Some(term_field) = term.field.as_str() else {
                        return Ok(None);
                    };
                    match leaf.term_postings(term_field, &term.bytes, PostingsFlags::Positions)? {
                        Some(found) => (found.postings, found.doc_freq),
                        None => return Ok(None),
                    }
                } else {
                    let (union, doc_freq) = UnionPostings::new(leaf, terms)?;
                    if doc_freq == 0 {
                        return Ok(None);
                    }
                    (Box::new(union), doc_freq)
                };
            postings.push(PostingsAndFreq::new(enumerated, doc_freq, position, terms));
        }
        let sim = SimScorer::new(&self.stats, leaf.norms(field)?);
        if self.slop == 0 {
            // `ArrayUtil.timSort`: stable.
            postings.sort_by(PostingsAndFreq::compare);
            Ok(ExactPhraseScorer::new(postings, sim)?.map(PhraseScorer::Exact))
        } else {
            Ok(Some(PhraseScorer::Sloppy(SloppyPhraseScorer::new(
                postings, self.slop, sim,
            )?)))
        }
    }
}

impl Weight for PhraseWeight {
    fn value_for_normalization(&self) -> f32 {
        self.stats.value_for_normalization()
    }

    fn normalize(&mut self, norm: f32, top_level_boost: f32) {
        self.stats.normalize(norm, top_level_boost);
    }

    fn scorer<'a>(
        &'a self,
        leaf: &'a dyn LeafReaderView,
        _in_order: bool,
        _top_scorer: bool,
    ) -> Result<Option<Box<dyn Scorer + 'a>>, SearchError> {
        Ok(self
            .phrase_scorer(leaf)?
            .map(|scorer| Box::new(scorer) as Box<dyn Scorer + 'a>))
    }

    fn scores_out_of_order(&self) -> bool {
        false
    }

    /// `PhraseWeight.explain` / `MultiPhraseWeight.explain`: the frequency
    /// is the exact count, or the sloppy scorer's `sloppyFreq`.
    fn explain(&self, leaf: &dyn LeafReaderView, doc: i32) -> Result<Explanation, SearchError> {
        let Some(mut scorer) = self.phrase_scorer(leaf)? else {
            return Ok(no_matching_term());
        };
        if scorer.advance(doc)? != doc {
            return Ok(no_matching_term());
        }
        let freq = match &scorer {
            #[expect(
                clippy::cast_precision_loss,
                reason = "Java widens the int frequency to float"
            )]
            PhraseScorer::Exact(exact) => exact.freq as f32,
            PhraseScorer::Sloppy(sloppy) => sloppy.sloppy_freq(),
        };
        let freq = plain(
            freq,
            format!("phraseFreq={}", float_to_string(freq)),
            Vec::new(),
        );
        let sim = match &scorer {
            PhraseScorer::Exact(exact) => &exact.sim,
            PhraseScorer::Sloppy(sloppy) => sloppy.sim(),
        };
        let score = sim.explain(doc, freq, &self.stats, &self.idf)?;
        Ok(complex(
            true,
            score.value,
            format!(
                "weight({} in {doc}) [DefaultSimilarity], result of:",
                self.text
            ),
            vec![score],
        ))
    }
}

/// `PhraseQuery.PostingsAndFreq`.
pub(super) struct PostingsAndFreq<'a> {
    pub(super) postings: Box<dyn Postings + 'a>,
    pub(super) doc_freq: i32,
    pub(super) position: i32,
    /// The position's terms, sorted when there are several.
    pub(super) terms: Vec<Term>,
}

impl<'a> PostingsAndFreq<'a> {
    fn new(postings: Box<dyn Postings + 'a>, doc_freq: i32, position: i32, terms: &[Term]) -> Self {
        let mut terms = terms.to_vec();
        if terms.len() > 1 {
            terms.sort_by(term_compare);
        }
        Self {
            postings,
            doc_freq,
            position,
            terms,
        }
    }

    /// `compareTo`: `docFreq`, then position, then the term count, then the
    /// terms. (Lucene subtracts; neither a `docFreq` nor a phrase position
    /// the parsers build can overflow the difference.)
    fn compare(&self, other: &Self) -> Ordering {
        self.doc_freq
            .cmp(&other.doc_freq)
            .then(self.position.cmp(&other.position))
            .then(self.terms.len().cmp(&other.terms.len()))
            .then_with(|| {
                self.terms
                    .iter()
                    .zip(&other.terms)
                    .map(|(a, b)| term_compare(a, b))
                    .find(|order| order.is_ne())
                    .unwrap_or(Ordering::Equal)
            })
    }
}

/// `Term.compareTo`: the field by `String.compareTo` (UTF-16 units), then
/// the bytes unsigned.
pub(super) fn term_compare(a: &Term, b: &Term) -> Ordering {
    a.field.cmp(&b.field).then_with(|| a.bytes.cmp(&b.bytes))
}

/// The two phrase scorers.
enum PhraseScorer<'a> {
    Exact(ExactPhraseScorer<'a>),
    Sloppy(SloppyPhraseScorer<'a>),
}

impl DocIdSetIterator for PhraseScorer<'_> {
    fn doc_id(&self) -> i32 {
        match self {
            Self::Exact(scorer) => scorer.doc_id,
            Self::Sloppy(scorer) => scorer.doc_id(),
        }
    }

    fn next_doc(&mut self) -> Result<i32, SearchError> {
        match self {
            Self::Exact(scorer) => scorer.next_doc(),
            Self::Sloppy(scorer) => scorer.next_doc(),
        }
    }

    fn advance(&mut self, target: i32) -> Result<i32, SearchError> {
        match self {
            Self::Exact(scorer) => scorer.advance(target),
            Self::Sloppy(scorer) => scorer.advance(target),
        }
    }

    fn cost(&self) -> i64 {
        match self {
            Self::Exact(scorer) => scorer.cost,
            Self::Sloppy(scorer) => scorer.cost(),
        }
    }
}

impl Scorer for PhraseScorer<'_> {
    #[expect(
        clippy::cast_precision_loss,
        reason = "Java widens the int frequency to float"
    )]
    fn score(&mut self) -> Result<f32, SearchError> {
        match self {
            Self::Exact(scorer) => scorer.sim.score(scorer.doc_id, scorer.freq as f32),
            Self::Sloppy(scorer) => scorer.score(),
        }
    }

    /// The exact count of phrase occurrences, or the sloppy scorer's
    /// number of matches.
    fn freq(&self) -> i32 {
        match self {
            Self::Exact(scorer) => scorer.freq,
            Self::Sloppy(scorer) => scorer.num_matches(),
        }
    }
}

/// `ExactPhraseScorer.CHUNK`.
const CHUNK: i32 = 4096;

/// `ExactPhraseScorer.ChunkState`.
struct ChunkState<'a> {
    postings: Box<dyn Postings + 'a>,
    offset: i32,
    use_advance: bool,
    pos_upto: i32,
    pos_limit: i32,
    pos: i32,
    last_pos: i32,
}

impl ChunkState<'_> {
    /// `cs.pos = cs.offset + cs.posEnum.nextPosition()`.
    fn step(&mut self) -> Result<(), SearchError> {
        self.pos = self.offset.wrapping_add(self.postings.next_position()?);
        Ok(())
    }
}

/// `ExactPhraseScorer`: the documents holding every term at its relative
/// position, counted chunk by chunk of 4096 positions.
pub(super) struct ExactPhraseScorer<'a> {
    end_minus_1: usize,
    generation: i32,
    counts: Vec<i32>,
    gens: Vec<i32>,
    cost: i64,
    chunk_states: Vec<ChunkState<'a>>,
    doc_id: i32,
    freq: i32,
    sim: SimScorer<'a>,
}

impl<'a> ExactPhraseScorer<'a> {
    /// The constructor, `None` for its `noDocs` (a non-first term with no
    /// document at all).
    fn new(
        postings: Vec<PostingsAndFreq<'a>>,
        sim: SimScorer<'a>,
    ) -> Result<Option<Self>, SearchError> {
        let first = postings
            .first()
            .ok_or_else(|| misuse("an ExactPhraseScorer without postings"))?;
        let cost = first.postings.cost();
        let rarest = first.doc_freq;
        let end_minus_1 = postings.len() - 1;
        let mut chunk_states = Vec::with_capacity(postings.len());
        for (i, entry) in postings.into_iter().enumerate() {
            let mut state = ChunkState {
                postings: entry.postings,
                offset: entry.position.wrapping_neg(),
                use_advance: entry.doc_freq > rarest.wrapping_mul(5),
                pos_upto: 0,
                pos_limit: 0,
                pos: 0,
                last_pos: 0,
            };
            if i > 0 && state.postings.next_doc()? == NO_MORE_DOCS {
                return Ok(None);
            }
            chunk_states.push(state);
        }
        Ok(Some(Self {
            end_minus_1,
            generation: 0,
            counts: vec![0; CHUNK as usize],
            gens: vec![0; CHUNK as usize],
            cost,
            chunk_states,
            doc_id: -1,
            freq: 0,
            sim,
        }))
    }

    fn next_doc(&mut self) -> Result<i32, SearchError> {
        loop {
            let doc = self.chunk_states[0].postings.next_doc()?;
            if doc == NO_MORE_DOCS {
                self.doc_id = doc;
                return Ok(doc);
            }
            let mut i = 1;
            while i < self.chunk_states.len() {
                let state = &mut self.chunk_states[i];
                let mut doc2 = state.postings.doc_id();
                if state.use_advance {
                    if doc2 < doc {
                        doc2 = state.postings.advance(doc)?;
                    }
                } else {
                    let mut iterations = 0;
                    while doc2 < doc {
                        // The safety net: `advance` after 50 `nextDoc`s.
                        iterations += 1;
                        if iterations == 50 {
                            doc2 = state.postings.advance(doc)?;
                            break;
                        }
                        doc2 = state.postings.next_doc()?;
                    }
                }
                if doc2 > doc {
                    break;
                }
                i += 1;
            }
            if i == self.chunk_states.len() {
                self.doc_id = doc;
                self.freq = self.phrase_freq()?;
                if self.freq != 0 {
                    return Ok(doc);
                }
            }
        }
    }

    fn advance(&mut self, target: i32) -> Result<i32, SearchError> {
        let mut doc = self.chunk_states[0].postings.advance(target)?;
        if doc == NO_MORE_DOCS {
            self.doc_id = NO_MORE_DOCS;
            return Ok(doc);
        }
        loop {
            let mut i = 1;
            while i < self.chunk_states.len() {
                let state = &mut self.chunk_states[i];
                let mut doc2 = state.postings.doc_id();
                if doc2 < doc {
                    doc2 = state.postings.advance(doc)?;
                }
                if doc2 > doc {
                    break;
                }
                i += 1;
            }
            if i == self.chunk_states.len() {
                self.doc_id = doc;
                self.freq = self.phrase_freq()?;
                if self.freq != 0 {
                    return Ok(doc);
                }
            }
            doc = self.chunk_states[0].postings.next_doc()?;
            if doc == NO_MORE_DOCS {
                self.doc_id = doc;
                return Ok(doc);
            }
        }
    }

    /// Marks, in `counts`/`gens`, the chunk's positions where the terms so
    /// far line up, for the first (`stage` 0), middle and last terms;
    /// answers whether a middle term extended any, and adds the last
    /// term's completions to `freq`. `end` is set when a term runs out.
    fn walk(
        &mut self,
        t: usize,
        stage: Stage,
        chunk_start: i64,
        chunk_end: i64,
        end: &mut bool,
    ) -> Result<bool, SearchError> {
        let mut any = false;
        let chunk = &mut self.chunk_states[t];
        while i64::from(chunk.pos) < chunk_end {
            if chunk.pos > chunk.last_pos {
                chunk.last_pos = chunk.pos;
                let index = i64::from(chunk.pos) - chunk_start;
                match stage {
                    Stage::First => {
                        let index = usize::try_from(index)
                            .map_err(|_| misuse("an exact phrase position before its chunk"))?;
                        self.counts[index] = 1;
                        self.gens[index] = self.generation;
                    }
                    Stage::Middle | Stage::Last => {
                        if let Ok(index) = usize::try_from(index)
                            && self.gens[index] == self.generation
                        {
                            let count = &mut self.counts[index];
                            if stage == Stage::Middle && *count == t as i32 {
                                *count += 1;
                                any = true;
                            } else if stage == Stage::Last && *count == self.end_minus_1 as i32 {
                                self.freq += 1;
                            }
                        }
                    }
                }
            }
            if chunk.pos_upto == chunk.pos_limit {
                *end = true;
                break;
            }
            chunk.pos_upto += 1;
            chunk.step()?;
        }
        Ok(any)
    }

    /// `phraseFreq()`.
    fn phrase_freq(&mut self) -> Result<i32, SearchError> {
        self.freq = 0;
        for state in &mut self.chunk_states {
            state.pos_limit = state.postings.freq();
            state.step()?;
            state.pos_upto = 1;
            state.last_pos = -1;
        }
        let mut chunk_start = 0_i64;
        let mut chunk_end = i64::from(CHUNK);
        let mut end = false;
        while !end {
            if chunk_start > i64::from(i32::MAX) {
                break;
            }
            self.generation = self.generation.wrapping_add(1);
            if self.generation == 0 {
                // Wrapped around.
                self.gens.fill(0);
                self.generation += 1;
            }
            self.walk(0, Stage::First, chunk_start, chunk_end, &mut end)?;
            let mut any = true;
            for t in 1..self.end_minus_1 {
                any = self.walk(t, Stage::Middle, chunk_start, chunk_end, &mut end)?;
                if !any {
                    break;
                }
            }
            if any {
                let last = self.end_minus_1;
                self.walk(last, Stage::Last, chunk_start, chunk_end, &mut end)?;
            }
            chunk_start += i64::from(CHUNK);
            chunk_end += i64::from(CHUNK);
        }
        Ok(self.freq)
    }
}

/// Which of `phraseFreq`'s three loops [`ExactPhraseScorer::walk`] runs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    First,
    Middle,
    Last,
}

/// Lucene's `util/PriorityQueue`: a binary min-heap in a 1-based array,
/// whose exact sift order decides which of two equal entries surfaces
/// first, and which an entry changed in place leaves where it was.
pub(super) struct HeapQueue<T> {
    heap: Vec<Option<T>>,
    size: usize,
}

impl<T> HeapQueue<T> {
    /// `new PriorityQueue(maxSize)` without sentinels.
    pub(super) fn new(max_size: usize) -> Self {
        let length = if max_size == 0 { 2 } else { max_size + 1 };
        Self {
            heap: (0..length).map(|_| None).collect(),
            size: 0,
        }
    }

    pub(super) const fn size(&self) -> usize {
        self.size
    }

    /// `top()`: `None` when empty.
    pub(super) fn top(&self) -> Option<&T> {
        self.heap.get(1).and_then(Option::as_ref)
    }

    pub(super) fn top_mut(&mut self) -> Option<&mut T> {
        self.heap.get_mut(1).and_then(Option::as_mut)
    }

    /// `add(element)`.
    pub(super) fn add(&mut self, element: T, less: impl Fn(&T, &T) -> bool) {
        self.size += 1;
        if self.size >= self.heap.len() {
            self.heap.resize_with(self.size + 1, || None);
        }
        self.heap[self.size] = Some(element);
        // upHeap
        let mut i = self.size;
        let node = self.heap[i].take();
        let mut j = i >> 1;
        while j > 0 && less_slot(&less, node.as_ref(), self.heap[j].as_ref()) {
            self.heap[i] = self.heap[j].take();
            i = j;
            j >>= 1;
        }
        self.heap[i] = node;
    }

    /// `pop()`: `None` when empty.
    pub(super) fn pop(&mut self, less: impl Fn(&T, &T) -> bool) -> Option<T> {
        if self.size == 0 {
            return None;
        }
        let result = self.heap[1].take();
        self.heap[1] = self.heap[self.size].take();
        self.size -= 1;
        self.down_heap(&less);
        result
    }

    /// `updateTop()`.
    pub(super) fn update_top(&mut self, less: impl Fn(&T, &T) -> bool) {
        self.down_heap(&less);
    }

    /// `clear()`.
    pub(super) fn clear(&mut self) {
        for slot in &mut self.heap {
            *slot = None;
        }
        self.size = 0;
    }

    fn down_heap(&mut self, less: &impl Fn(&T, &T) -> bool) {
        let mut i = 1;
        let node = self.heap[i].take();
        let mut j = i << 1;
        let mut k = j + 1;
        if k <= self.size && less_slot(less, self.heap[k].as_ref(), self.heap[j].as_ref()) {
            j = k;
        }
        while j <= self.size && less_slot(less, self.heap[j].as_ref(), node.as_ref()) {
            self.heap[i] = self.heap[j].take();
            i = j;
            j = i << 1;
            k = j + 1;
            if k <= self.size && less_slot(less, self.heap[k].as_ref(), self.heap[j].as_ref()) {
                j = k;
            }
        }
        self.heap[i] = node;
    }
}

/// `lessThan` over two heap slots; an empty slot (Java's `null`) is never
/// compared by a heap that is used correctly.
fn less_slot<T>(less: &impl Fn(&T, &T) -> bool, a: Option<&T>, b: Option<&T>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => less(a, b),
        _ => false,
    }
}

/// `UnionDocsAndPositionsEnum`: the postings of a multi-phrase position's
/// terms as one, each document's positions merged and sorted.
struct UnionPostings<'a> {
    /// `_doc`: Java's `0` before the first `nextDoc`, and unchanged once
    /// the queue empties.
    doc: i32,
    freq: i32,
    queue: HeapQueue<Box<dyn Postings + 'a>>,
    positions: Vec<i32>,
    next_position: usize,
    cost: i64,
}

#[expect(
    clippy::borrowed_box,
    reason = "the heap's `lessThan` over the boxed enums it holds"
)]
fn by_doc(a: &Box<dyn Postings + '_>, b: &Box<dyn Postings + '_>) -> bool {
    a.doc_id() < b.doc_id()
}

impl<'a> UnionPostings<'a> {
    /// The constructor, with the coarse `docFreq` `MultiPhraseWeight`
    /// sums over the terms the leaf holds.
    fn new(leaf: &'a dyn LeafReaderView, terms: &[Term]) -> Result<(Self, i32), SearchError> {
        let mut enums = Vec::with_capacity(terms.len());
        let mut cost = 0_i64;
        let mut doc_freq = 0_i32;
        for term in terms {
            let Some(field) = term.field.as_str() else {
                continue;
            };
            let Some(found) = leaf.term_postings(field, &term.bytes, PostingsFlags::Positions)?
            else {
                continue;
            };
            cost = cost.wrapping_add(found.postings.cost());
            doc_freq = doc_freq.wrapping_add(found.doc_freq);
            enums.push(found.postings);
        }
        let mut queue = HeapQueue::new(enums.len());
        for mut postings in enums {
            if postings.next_doc()? != NO_MORE_DOCS {
                queue.add(postings, by_doc);
            }
        }
        let union = Self {
            doc: 0,
            freq: 0,
            queue,
            positions: Vec::new(),
            next_position: 0,
            cost,
        };
        Ok((union, doc_freq))
    }
}

impl DocIdSetIterator for UnionPostings<'_> {
    fn doc_id(&self) -> i32 {
        self.doc
    }

    fn next_doc(&mut self) -> Result<i32, SearchError> {
        if self.queue.size() == 0 {
            return Ok(NO_MORE_DOCS);
        }
        self.positions.clear();
        self.next_position = 0;
        self.doc = self.queue.top().map_or(NO_MORE_DOCS, |top| top.doc_id());
        while let Some(top) = self.queue.top_mut() {
            for _ in 0..top.freq() {
                self.positions.push(top.next_position()?);
            }
            if top.next_doc()? == NO_MORE_DOCS {
                self.queue.pop(by_doc);
            } else {
                self.queue.update_top(by_doc);
            }
            match self.queue.top() {
                Some(top) if top.doc_id() == self.doc => {}
                _ => break,
            }
        }
        self.positions.sort_unstable();
        self.freq = i32::try_from(self.positions.len()).unwrap_or(i32::MAX);
        Ok(self.doc)
    }

    fn advance(&mut self, target: i32) -> Result<i32, SearchError> {
        while let Some(top) = self.queue.top() {
            if target <= top.doc_id() {
                break;
            }
            if let Some(mut postings) = self.queue.pop(by_doc)
                && postings.advance(target)? != NO_MORE_DOCS
            {
                self.queue.add(postings, by_doc);
            }
        }
        self.next_doc()
    }

    fn cost(&self) -> i64 {
        self.cost
    }
}

impl Postings for UnionPostings<'_> {
    fn freq(&self) -> i32 {
        self.freq
    }

    fn next_position(&mut self) -> Result<i32, SearchError> {
        let position = *self
            .positions
            .get(self.next_position)
            .ok_or_else(|| misuse("more union positions asked than the document holds"))?;
        self.next_position += 1;
        Ok(position)
    }

    fn start_offset(&self) -> i32 {
        -1
    }

    fn end_offset(&self) -> i32 {
        -1
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    struct FixedPostings {
        doc: i32,
        positions: Vec<i32>,
        next_pos: usize,
    }

    impl FixedPostings {
        fn new(positions: Vec<i32>) -> Self {
            Self {
                doc: -1,
                positions,
                next_pos: 0,
            }
        }
    }

    impl DocIdSetIterator for FixedPostings {
        fn doc_id(&self) -> i32 {
            self.doc
        }

        fn next_doc(&mut self) -> Result<i32, SearchError> {
            if self.doc < 0 {
                self.doc = 0;
                self.next_pos = 0;
            } else {
                self.doc = NO_MORE_DOCS;
            }
            Ok(self.doc)
        }

        fn advance(&mut self, target: i32) -> Result<i32, SearchError> {
            if self.doc < 0 && target <= 0 {
                self.next_doc()
            } else {
                self.doc = NO_MORE_DOCS;
                Ok(NO_MORE_DOCS)
            }
        }

        fn cost(&self) -> i64 {
            1
        }
    }

    impl Postings for FixedPostings {
        fn freq(&self) -> i32 {
            i32::try_from(self.positions.len()).unwrap_or(i32::MAX)
        }

        fn next_position(&mut self) -> Result<i32, SearchError> {
            let pos = self.positions[self.next_pos];
            self.next_pos += 1;
            Ok(pos)
        }

        fn start_offset(&self) -> i32 {
            -1
        }

        fn end_offset(&self) -> i32 {
            -1
        }
    }

    #[test]
    fn exact_phrase_scorer_terminates_and_counts_near_i32_max() {
        let p1 = PostingsAndFreq::new(
            Box::new(FixedPostings::new(vec![2_147_480_000, 2_147_483_646])),
            1,
            0,
            &[],
        );
        let p2 = PostingsAndFreq::new(
            Box::new(FixedPostings::new(vec![2_147_480_001, 2_147_483_647])),
            1,
            1,
            &[],
        );
        let sim = SimScorer::new(&IdfStats::new(1.0, 1.0), None);
        let mut scorer = ExactPhraseScorer::new(vec![p1, p2], sim)
            .expect("constructs")
            .expect("has second term doc");

        let start = Instant::now();
        assert_eq!(scorer.next_doc().expect("scores"), 0);
        assert_eq!(scorer.freq, 2);
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "phrase_freq near i32::MAX took {:?}",
            start.elapsed()
        );
    }
}
