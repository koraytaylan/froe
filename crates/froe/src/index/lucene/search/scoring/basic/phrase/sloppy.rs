//! `SloppyPhraseScorer` with `PhrasePositions` and `PhraseQueue`
//! (QI §5.5.7), ported from `search/SloppyPhraseScorer.java`,
//! `search/PhrasePositions.java` and `search/PhraseQueue.java`.
//!
//! The phrase positions form Lucene's cyclic list (`min` … `max`, each
//! `next`), held here as indices into one vector; the queue is Lucene's
//! heap over those indices, because `advanceRpts` moves an entry that is
//! still queued and the heap's exact shape then decides what pops.
//!
//! # Identity-hashed groups
//!
//! With multi-term repeats Lucene gathers each repetition group in a
//! `HashSet<PhrasePositions>`, ordered by identity hash codes that vary
//! from run to run, and then sorts it stably by offset; only positions at
//! the same offset keep that order. Any of those orders is a real Oak
//! outcome (plan 0013's identity-hash decision); froe keeps the order the
//! positions were gathered in.

use super::{HeapQueue, PostingsAndFreq, misuse};
use crate::index::lucene::search::api::{NO_MORE_DOCS, Postings, SearchError, Term};
use crate::index::lucene::search::scoring::basic::SimScorer;
use crate::index::lucene::search::scoring::similarity::sloppy_freq;

/// `PhrasePositions`.
struct PhrasePositions<'a> {
    doc: i32,
    position: i32,
    count: i32,
    offset: i32,
    ord: usize,
    postings: Box<dyn Postings + 'a>,
    next: usize,
    rpt_group: i32,
    rpt_ind: usize,
    terms: Vec<Term>,
}

impl PhrasePositions<'_> {
    /// `next()`'s `skipTo` sibling: `advance(target)`, `false` at the end.
    fn skip_to(&mut self, target: i32) -> Result<bool, SearchError> {
        self.doc = self.postings.advance(target)?;
        Ok(self.doc != NO_MORE_DOCS)
    }

    /// `firstPosition()`.
    fn first_position(&mut self) -> Result<(), SearchError> {
        self.count = self.postings.freq();
        self.next_position()?;
        Ok(())
    }

    /// `nextPosition()`: `position = location - offset` while `count--`
    /// is positive.
    fn next_position(&mut self) -> Result<bool, SearchError> {
        let count = self.count;
        self.count = count.wrapping_sub(1);
        if count > 0 {
            self.position = self.postings.next_position()?.wrapping_sub(self.offset);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// `tpPos(pp)`: the position in the document.
    const fn tp_pos(&self) -> i32 {
        self.position.wrapping_add(self.offset)
    }
}

/// `PhraseQueue.lessThan`: document, then position, then offset, then
/// `ord`.
fn pp_less(a: &PhrasePositions<'_>, b: &PhrasePositions<'_>) -> bool {
    if a.doc != b.doc {
        return a.doc < b.doc;
    }
    if a.position != b.position {
        return a.position < b.position;
    }
    if a.offset != b.offset {
        return a.offset < b.offset;
    }
    a.ord < b.ord
}

/// `SloppyPhraseScorer`.
pub(super) struct SloppyPhraseScorer<'a> {
    pps: Vec<PhrasePositions<'a>>,
    min: usize,
    max: usize,
    sloppy_freq: f32,
    sim: SimScorer<'a>,
    slop: i32,
    pq: HeapQueue<usize>,
    end: i32,
    has_rpts: bool,
    checked_rpts: bool,
    has_multi_term_rpts: bool,
    rpt_groups: Vec<Vec<usize>>,
    num_matches: i32,
    cost: i64,
}

impl<'a> SloppyPhraseScorer<'a> {
    /// The constructor: the positions in the given (unsorted) order, made
    /// cyclic.
    pub(super) fn new(
        postings: Vec<PostingsAndFreq<'a>>,
        slop: i32,
        sim: SimScorer<'a>,
    ) -> Result<Self, SearchError> {
        let count = postings.len();
        let cost = postings
            .first()
            .ok_or_else(|| misuse("a SloppyPhraseScorer without postings"))?
            .postings
            .cost();
        let pps = postings
            .into_iter()
            .enumerate()
            .map(|(ord, entry)| PhrasePositions {
                doc: -1,
                position: 0,
                count: 0,
                offset: entry.position,
                ord,
                postings: entry.postings,
                next: (ord + 1) % count,
                rpt_group: -1,
                rpt_ind: 0,
                terms: entry.terms,
            })
            .collect();
        Ok(Self {
            pps,
            min: 0,
            max: count - 1,
            sloppy_freq: 0.0,
            sim,
            slop,
            pq: HeapQueue::new(count),
            end: 0,
            has_rpts: false,
            checked_rpts: false,
            has_multi_term_rpts: false,
            rpt_groups: Vec::new(),
            num_matches: 0,
            cost,
        })
    }

    pub(super) fn sim(&self) -> &SimScorer<'a> {
        &self.sim
    }

    pub(super) const fn sloppy_freq(&self) -> f32 {
        self.sloppy_freq
    }

    pub(super) const fn num_matches(&self) -> i32 {
        self.num_matches
    }

    pub(super) const fn cost(&self) -> i64 {
        self.cost
    }

    pub(super) fn doc_id(&self) -> i32 {
        self.pps[self.max].doc
    }

    pub(super) fn score(&self) -> Result<f32, SearchError> {
        self.sim.score(self.doc_id(), self.sloppy_freq)
    }

    pub(super) fn next_doc(&mut self) -> Result<i32, SearchError> {
        self.advance(self.doc_id().wrapping_add(1))
    }

    pub(super) fn advance(&mut self, mut target: i32) -> Result<i32, SearchError> {
        loop {
            if !self.advance_min(target)? {
                return Ok(NO_MORE_DOCS);
            }
            while self.pps[self.min].doc < self.pps[self.max].doc {
                if !self.advance_min(self.pps[self.max].doc)? {
                    return Ok(NO_MORE_DOCS);
                }
            }
            self.sloppy_freq = self.phrase_freq()?;
            target = self.pps[self.min].doc.wrapping_add(1);
            if self.sloppy_freq != 0.0 {
                return Ok(self.doc_id());
            }
        }
    }

    /// `advanceMin(target)`.
    fn advance_min(&mut self, target: i32) -> Result<bool, SearchError> {
        if !self.pps[self.min].skip_to(target)? {
            self.pps[self.max].doc = NO_MORE_DOCS;
            return Ok(false);
        }
        self.min = self.pps[self.min].next;
        self.max = self.pps[self.max].next;
        Ok(true)
    }

    /// The cyclic list from `min` through `max`.
    fn cycle(&self) -> Vec<usize> {
        let mut order = Vec::with_capacity(self.pps.len());
        let mut pp = self.min;
        loop {
            order.push(pp);
            if pp == self.max {
                return order;
            }
            pp = self.pps[pp].next;
        }
    }

    fn pq_add(&mut self, pp: usize) {
        let pps = &self.pps;
        self.pq.add(pp, |&a, &b| pp_less(&pps[a], &pps[b]));
    }

    fn pq_pop(&mut self) -> Result<usize, SearchError> {
        let pps = &self.pps;
        self.pq
            .pop(|&a, &b| pp_less(&pps[a], &pps[b]))
            .ok_or_else(|| misuse("a sloppy phrase queue popped empty"))
    }

    fn pq_top_position(&self) -> Result<i32, SearchError> {
        self.pq
            .top()
            .map(|&top| self.pps[top].position)
            .ok_or_else(|| misuse("a sloppy phrase over one position"))
    }

    /// `phraseFreq()`: the slop factors of every match within the slop,
    /// summed in float.
    fn phrase_freq(&mut self) -> Result<f32, SearchError> {
        if !self.init_phrase_positions()? {
            return Ok(0.0);
        }
        let mut freq = 0.0_f32;
        self.num_matches = 0;
        let mut pp = self.pq_pop()?;
        let mut match_length = self.end.wrapping_sub(self.pps[pp].position);
        let mut next = self.pq_top_position()?;
        while self.advance_pp(pp)? {
            if self.has_rpts && !self.advance_rpts(pp)? {
                break;
            }
            if self.pps[pp].position > next {
                if match_length <= self.slop {
                    freq += sloppy_freq(match_length);
                    self.num_matches += 1;
                }
                self.pq_add(pp);
                pp = self.pq_pop()?;
                next = self.pq_top_position()?;
                match_length = self.end.wrapping_sub(self.pps[pp].position);
            } else {
                let match_length_2 = self.end.wrapping_sub(self.pps[pp].position);
                if match_length_2 < match_length {
                    match_length = match_length_2;
                }
            }
        }
        if match_length <= self.slop {
            freq += sloppy_freq(match_length);
            self.num_matches += 1;
        }
        Ok(freq)
    }

    /// `advancePP(pp)`.
    fn advance_pp(&mut self, pp: usize) -> Result<bool, SearchError> {
        if !self.pps[pp].next_position()? {
            return Ok(false);
        }
        if self.pps[pp].position > self.end {
            self.end = self.pps[pp].position;
        }
        Ok(true)
    }

    /// `advanceRpts(pp)`: resolves a collision of repeating positions by
    /// advancing the lesser of the two, then re-queues the ones it moved.
    fn advance_rpts(&mut self, mut pp: usize) -> Result<bool, SearchError> {
        let Ok(group) = usize::try_from(self.pps[pp].rpt_group) else {
            return Ok(true);
        };
        let rg = self.rpt_groups[group].clone();
        let mut bits = vec![false; rg.len()];
        let k0 = self.pps[pp].rpt_ind;
        while let Some(k) = self.collide(pp) {
            pp = self.lesser(pp, rg[k]);
            if !self.advance_pp(pp)? {
                return Ok(false);
            }
            if k != k0 {
                bits[k] = true;
            }
        }
        let mut stack = Vec::new();
        while bits.iter().any(|&bit| bit) {
            let pp2 = self.pq_pop()?;
            stack.push(pp2);
            let entry = &self.pps[pp2];
            // Lucene checks only that `pp2` repeats, not that it is of
            // this group.
            if entry.rpt_group >= 0 && entry.rpt_ind < bits.len() {
                bits[entry.rpt_ind] = false;
            }
        }
        for &pp2 in stack.iter().rev() {
            self.pq_add(pp2);
        }
        Ok(true)
    }

    /// `lesser(pp, pp2)`: by position, then offset; `pp2` on a tie.
    fn lesser(&self, pp: usize, pp2: usize) -> usize {
        let (a, b) = (&self.pps[pp], &self.pps[pp2]);
        if a.position < b.position || (a.position == b.position && a.offset < b.offset) {
            pp
        } else {
            pp2
        }
    }

    /// `collide(pp)`: the group index of another position of `pp`'s group
    /// at the same document position.
    fn collide(&self, pp: usize) -> Option<usize> {
        let tp_pos = self.pps[pp].tp_pos();
        let group = usize::try_from(self.pps[pp].rpt_group).ok()?;
        self.rpt_groups[group]
            .iter()
            .find(|&&pp2| pp2 != pp && self.pps[pp2].tp_pos() == tp_pos)
            .map(|&pp2| self.pps[pp2].rpt_ind)
    }

    /// `initPhrasePositions()`.
    fn init_phrase_positions(&mut self) -> Result<bool, SearchError> {
        self.end = i32::MIN;
        if !self.checked_rpts {
            return self.init_first_time();
        }
        if !self.has_rpts {
            // initSimple
            self.pq.clear();
            for pp in self.cycle() {
                self.pps[pp].first_position()?;
                if self.pps[pp].position > self.end {
                    self.end = self.pps[pp].position;
                }
                self.pq_add(pp);
            }
            return Ok(true);
        }
        // initComplex
        self.place_first_positions()?;
        if !self.advance_repeat_groups()? {
            return Ok(false);
        }
        self.fill_queue();
        Ok(true)
    }

    fn place_first_positions(&mut self) -> Result<(), SearchError> {
        for pp in self.cycle() {
            self.pps[pp].first_position()?;
        }
        Ok(())
    }

    fn fill_queue(&mut self) {
        self.pq.clear();
        for pp in self.cycle() {
            if self.pps[pp].position > self.end {
                self.end = self.pps[pp].position;
            }
            self.pq_add(pp);
        }
    }

    /// `advanceRepeatGroups()`: moves each group's positions apart.
    fn advance_repeat_groups(&mut self) -> Result<bool, SearchError> {
        for group in 0..self.rpt_groups.len() {
            let rg = self.rpt_groups[group].clone();
            if self.has_multi_term_rpts {
                let mut i = 0;
                while i < rg.len() {
                    let mut increment = 1;
                    let pp = rg[i];
                    while let Some(k) = self.collide(pp) {
                        let pp2 = self.lesser(pp, rg[k]);
                        if !self.advance_pp(pp2)? {
                            return Ok(false);
                        }
                        if self.pps[pp2].rpt_ind < i {
                            increment = 0;
                            break;
                        }
                    }
                    i += increment;
                }
            } else {
                for (j, &pp) in rg.iter().enumerate().skip(1) {
                    for _ in 0..j {
                        if !self.pps[pp].next_position()? {
                            return Ok(false);
                        }
                    }
                }
            }
        }
        Ok(true)
    }

    /// `initFirstTime()`: finds the repetitions on the first candidate
    /// document.
    fn init_first_time(&mut self) -> Result<bool, SearchError> {
        self.checked_rpts = true;
        self.place_first_positions()?;
        let repeating = self.repeating_terms();
        self.has_rpts = !repeating.is_empty();
        if self.has_rpts {
            let groups = self.gather_rpt_groups(&repeating);
            self.sort_rpt_groups(groups);
            if !self.advance_repeat_groups()? {
                return Ok(false);
            }
        }
        self.fill_queue();
        Ok(true)
    }

    /// `repeatingTerms()`: each term seen a second time, in the order of
    /// that second sighting (a `LinkedHashMap` to its ordinal).
    fn repeating_terms(&self) -> Vec<Term> {
        let mut seen: Vec<(&Term, i32)> = Vec::new();
        let mut repeating = Vec::new();
        for pp in self.cycle() {
            for term in &self.pps[pp].terms {
                let count =
                    if let Some((_, count)) = seen.iter_mut().find(|(known, _)| *known == term) {
                        *count += 1;
                        *count
                    } else {
                        seen.push((term, 1));
                        1
                    };
                if count == 2 {
                    repeating.push(term.clone());
                }
            }
        }
        repeating
    }

    /// `repeatingPPs(rptTerms)`, setting `hasMultiTermRpts`.
    fn repeating_pps(&mut self, repeating: &[Term]) -> Vec<usize> {
        let mut found = Vec::new();
        for pp in self.cycle() {
            let entry = &self.pps[pp];
            if entry.terms.iter().any(|term| repeating.contains(term)) {
                found.push(pp);
                self.has_multi_term_rpts |= entry.terms.len() > 1;
            }
        }
        found
    }

    /// `gatherRptGroups(rptTerms)`.
    fn gather_rpt_groups(&mut self, repeating: &[Term]) -> Vec<Vec<usize>> {
        let rpp = self.repeating_pps(repeating);
        let mut groups: Vec<Vec<usize>> = Vec::new();
        if !self.has_multi_term_rpts {
            for (i, &pp) in rpp.iter().enumerate() {
                if self.pps[pp].rpt_group >= 0 {
                    continue;
                }
                let tp_pos = self.pps[pp].tp_pos();
                for &pp2 in &rpp[i + 1..] {
                    let other = &self.pps[pp2];
                    if other.rpt_group >= 0
                        || other.offset == self.pps[pp].offset
                        || other.tp_pos() != tp_pos
                    {
                        continue;
                    }
                    let mut group = self.pps[pp].rpt_group;
                    if group < 0 {
                        group = groups.len() as i32;
                        self.pps[pp].rpt_group = group;
                        groups.push(vec![pp]);
                    }
                    self.pps[pp2].rpt_group = group;
                    groups[group as usize].push(pp2);
                }
            }
            return groups;
        }
        // ppTermsBitSets, then unionTermGroups: merge intersecting sets.
        let ord = |term: &Term| repeating.iter().position(|known| known == term);
        let mut sets: Vec<Vec<bool>> = rpp
            .iter()
            .map(|&pp| {
                let mut bits = vec![false; repeating.len()];
                for term in &self.pps[pp].terms {
                    if let Some(at) = ord(term) {
                        bits[at] = true;
                    }
                }
                bits
            })
            .collect();
        let mut i = 0;
        while i + 1 < sets.len() {
            let mut increment = 1;
            let mut j = i + 1;
            while j < sets.len() {
                if sets[i].iter().zip(&sets[j]).any(|(&a, &b)| a && b) {
                    let merged = sets.remove(j);
                    for (bit, other) in sets[i].iter_mut().zip(merged) {
                        *bit |= other;
                    }
                    increment = 0;
                } else {
                    j += 1;
                }
            }
            i += increment;
        }
        // termGroups, then each position into its terms' group.
        let group_of = |at: usize| sets.iter().position(|bits| bits[at]);
        groups = vec![Vec::new(); sets.len()];
        for &pp in &rpp {
            for term in self.pps[pp].terms.clone() {
                if let Some(group) = ord(&term).and_then(group_of) {
                    if !groups[group].contains(&pp) {
                        groups[group].push(pp);
                    }
                    self.pps[pp].rpt_group = group as i32;
                }
            }
        }
        groups
    }

    /// `sortRptGroups`: each group stably by offset, `rptInd` its index.
    fn sort_rpt_groups(&mut self, mut groups: Vec<Vec<usize>>) {
        for group in &mut groups {
            group.sort_by_key(|&pp| self.pps[pp].offset);
            for (j, &pp) in group.iter().enumerate() {
                self.pps[pp].rpt_ind = j;
            }
        }
        self.rpt_groups = groups;
    }
}
