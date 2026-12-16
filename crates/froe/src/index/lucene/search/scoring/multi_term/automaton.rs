//! Automata over Unicode code points: the languages Lucene 4.7.2's
//! `util/automaton` package builds for `WildcardQuery` and `RegexpQuery`,
//! and the bytes a compiled automaton accepts as terms.
//!
//! Ported in meaning, not in structure, from the Apache-licensed
//! `util/automaton/{Automaton,BasicAutomata,BasicOperations,
//! MinimizationOperations,CompiledAutomaton,UTF32ToUTF8}.java` and
//! `search/WildcardQuery.java` that `oak-lucene` 1.90.0 vendors (the
//! wildcard pattern itself is matched in the parent module). Which
//! terms a query accepts depends only on the language, with one exception
//! `CompiledAutomaton` makes: a language of the form `p·Σ*` (Σ every code
//! point `0..=0x10FFFF`) is enumerated as a byte prefix (`PREFIX`, or `ALL`
//! for `p` empty), which also accepts terms whose bytes are not UTF-8,
//! while every other language runs over the UTF-8 the automaton's code
//! points encode to (`NORMAL`). `RegExp` minimizes every composite
//! automaton it builds, and on a minimal automaton `CompiledAutomaton`'s
//! structural tests (`isTotal`, `getCommonPrefix` then `sameLanguage`)
//! answer exactly "is the language `p·Σ*`"; a `WildcardQuery` automaton is
//! not minimized, but its common prefix is its leading literals, which is
//! also the language's (QI §5.6.2).
//!
//! [`Dfa`] is a deterministic automaton over code-point ranges. Every
//! operation answers the minimal deterministic automaton of its result,
//! as `RegExp.toAutomaton` minimizes after every composite step, and every
//! construction is bounded by [`MAX_STATES`]: Lucene 4.7.2 has no such
//! bound and runs out of memory or time where froe refuses.

#[path = "minimize.rs"]
mod minimize;

use std::collections::{BTreeMap, HashMap};

/// `Character.MAX_CODE_POINT`: Lucene's automata range over every code
/// point, the surrogates included.
pub(crate) const MAX_CODE_POINT: u32 = 0x10_FFFF;

/// The most states any automaton froe builds for one query may have.
pub(crate) const MAX_STATES: usize = 100_000;

/// The most transitions any automaton froe builds for one query may have.
pub(crate) const MAX_TRANSITIONS: usize = 1_000_000;

/// The most epsilon moves any NFA froe builds for one query may have.
pub(crate) const MAX_EPSILONS: usize = 1_000_000;

/// The most cumulative subset elements [`Nfa::determinize`] may retain
/// across discovered DFA states.
pub(crate) const MAX_DETERMINIZE_SUBSET_STATES: usize = 2_000_000;

/// The most closure and segment visits [`Nfa::determinize`] may perform.
pub(crate) const MAX_DETERMINIZE_VISITS: usize = 10_000_000;

/// Why an automaton could not be built within froe's complexity budgets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TooComplex;

/// One transition: the code points `min..=max` lead to state `to`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Transition {
    min: u32,
    max: u32,
    to: usize,
}

/// A nondeterministic automaton with epsilon moves, the form union,
/// concatenation and repetition are assembled in before determinizing.
#[derive(Clone, Debug, Default)]
pub(crate) struct Nfa {
    states: Vec<NfaState>,
    transitions: usize,
    epsilons: usize,
}

#[derive(Clone, Debug, Default)]
struct NfaState {
    accept: bool,
    transitions: Vec<Transition>,
    epsilons: Vec<usize>,
}

impl Nfa {
    /// A new state, returned by number.
    pub(crate) fn add_state(&mut self, accept: bool) -> Result<usize, TooComplex> {
        if self.states.len() >= MAX_STATES {
            return Err(TooComplex);
        }
        self.states.push(NfaState {
            accept,
            ..NfaState::default()
        });
        Ok(self.states.len() - 1)
    }

    /// A transition `from --[min, max]--> to`.
    pub(crate) fn add_transition(
        &mut self,
        from: usize,
        min: u32,
        max: u32,
        to: usize,
    ) -> Result<(), TooComplex> {
        if self.transitions >= MAX_TRANSITIONS {
            return Err(TooComplex);
        }
        self.transitions += 1;
        self.states[from]
            .transitions
            .push(Transition { min, max, to });
        Ok(())
    }

    /// An epsilon move `from --> to`.
    pub(crate) fn add_epsilon(&mut self, from: usize, to: usize) -> Result<(), TooComplex> {
        if self.epsilons >= MAX_EPSILONS {
            return Err(TooComplex);
        }
        self.epsilons += 1;
        self.states[from].epsilons.push(to);
        Ok(())
    }

    /// Sets whether `state` accepts.
    pub(crate) fn set_accept(&mut self, state: usize, accept: bool) {
        self.states[state].accept = accept;
    }

    /// Copies `dfa` in, answering the number its initial state got.
    fn embed(&mut self, dfa: &Dfa) -> Result<usize, TooComplex> {
        let base = self.states.len();
        if base + dfa.states.len() > MAX_STATES {
            return Err(TooComplex);
        }
        let added_transitions = dfa.transition_count();
        if self.transitions.saturating_add(added_transitions) > MAX_TRANSITIONS {
            return Err(TooComplex);
        }
        self.transitions += added_transitions;
        for state in &dfa.states {
            self.states.push(NfaState {
                accept: state.accept,
                transitions: state
                    .transitions
                    .iter()
                    .map(|transition| Transition {
                        to: transition.to + base,
                        ..*transition
                    })
                    .collect(),
                epsilons: Vec::new(),
            });
        }
        Ok(base + dfa.initial)
    }

    /// The accepting states numbered `from..`, in order.
    fn accepting_from(&self, from: usize) -> Vec<usize> {
        (from..self.states.len())
            .filter(|&state| self.states[state].accept)
            .collect()
    }

    /// The states reachable from `seeds` by epsilon moves, sorted.
    fn closure(
        &self,
        seeds: impl IntoIterator<Item = usize>,
        scratch: &mut DeterminizeScratch,
        visits: &mut usize,
    ) -> Result<Vec<usize>, TooComplex> {
        scratch.stamp += 1;
        let stamp = scratch.stamp;
        let mut stack: Vec<usize> = Vec::new();
        for seed in seeds {
            count_visit(visits, 1)?;
            if scratch.seen[seed] != stamp {
                scratch.seen[seed] = stamp;
                stack.push(seed);
            }
        }
        let mut members = Vec::new();
        while let Some(state) = stack.pop() {
            members.push(state);
            for &next in &self.states[state].epsilons {
                count_visit(visits, 1)?;
                if scratch.seen[next] != stamp {
                    scratch.seen[next] = stamp;
                    stack.push(next);
                }
            }
        }
        members.sort_unstable();
        Ok(members)
    }

    /// The minimal deterministic automaton of the language from `initial`:
    /// subset construction, then minimization.
    pub(crate) fn determinize(&self, initial: usize) -> Result<Dfa, TooComplex> {
        let mut work = DeterminizeWork::default();
        let result = self.determinize_with_work(initial, &mut work);
        #[cfg(test)]
        LAST_DETERMINIZE_WORK.set(work);
        result
    }

    fn determinize_with_work(
        &self,
        initial: usize,
        work: &mut DeterminizeWork,
    ) -> Result<Dfa, TooComplex> {
        let mut scratch = DeterminizeScratch::new(self.states.len());
        let start = self.closure([initial], &mut scratch, &mut work.visits)?;
        work.subset_states = start.len();
        if work.subset_states > MAX_DETERMINIZE_SUBSET_STATES {
            return Err(TooComplex);
        }
        let mut numbers: HashMap<Vec<usize>, usize> = HashMap::new();
        let mut sets = vec![start.clone()];
        numbers.insert(start, 0);
        let mut states = Vec::new();
        let mut next = 0;
        let mut total_transitions = 0usize;
        while next < sets.len() {
            let set = sets[next].clone();
            next += 1;
            let accept = set.iter().any(|&state| self.states[state].accept);
            let mut transitions = Vec::new();
            for (min, max, targets) in self.segments(&set, &mut scratch, &mut work.visits)? {
                if total_transitions >= MAX_TRANSITIONS {
                    return Err(TooComplex);
                }
                let target = self.closure(targets, &mut scratch, &mut work.visits)?;
                let to = if let Some(&number) = numbers.get(&target) {
                    number
                } else {
                    if sets.len() >= MAX_STATES {
                        return Err(TooComplex);
                    }
                    work.subset_states = work.subset_states.saturating_add(target.len());
                    if work.subset_states > MAX_DETERMINIZE_SUBSET_STATES {
                        return Err(TooComplex);
                    }
                    numbers.insert(target.clone(), sets.len());
                    sets.push(target);
                    sets.len() - 1
                };
                total_transitions += 1;
                transitions.push(Transition { min, max, to });
            }
            states.push(DfaState {
                accept,
                transitions,
            });
        }
        Ok(Dfa { states, initial: 0 }.minimize())
    }

    /// Collects transition start/end events for `set`, counting visits.
    fn segment_events(
        &self,
        set: &[usize],
        visits: &mut usize,
    ) -> Result<SegmentEvents, TooComplex> {
        let mut events: SegmentEvents = BTreeMap::new();
        for &state in set {
            count_visit(visits, 1)?;
            for transition in &self.states[state].transitions {
                count_visit(visits, 1)?;
                events
                    .entry(transition.min)
                    .or_default()
                    .0
                    .push(transition.to);
                if transition.max < MAX_CODE_POINT {
                    events
                        .entry(transition.max + 1)
                        .or_default()
                        .1
                        .push(transition.to);
                }
            }
        }
        Ok(events)
    }

    /// The set's transitions split into disjoint ranges, each with the
    /// states it leads to, in code-point order.
    fn segments(
        &self,
        set: &[usize],
        scratch: &mut DeterminizeScratch,
        visits: &mut usize,
    ) -> Result<Vec<(u32, u32, Vec<usize>)>, TooComplex> {
        // A sweep over the range boundaries: at each one the targets whose
        // range starts there join, and those whose range ended leave.
        let events = self.segment_events(set, visits)?;
        let points: Vec<u32> = events.keys().copied().collect();
        let mut segments = Vec::new();
        for (index, point) in points.iter().enumerate() {
            let (joining, leaving) = &events[point];
            for &to in leaving {
                scratch.counts[to] -= 1;
            }
            for &to in joining {
                if scratch.counts[to] == 0 {
                    scratch.active.push(to);
                }
                scratch.counts[to] += 1;
            }
            if !leaving.is_empty() {
                scratch.active.retain(|&to| scratch.counts[to] > 0);
            }
            if !scratch.active.is_empty() {
                let end = points
                    .get(index + 1)
                    .map_or(MAX_CODE_POINT, |next| next - 1);
                count_visit(visits, scratch.active.len())?;
                let mut targets = scratch.active.clone();
                targets.sort_unstable();
                segments.push((*point, end, targets));
            }
        }
        for to in scratch.active.drain(..) {
            scratch.counts[to] = 0;
        }
        Ok(segments)
    }
}

#[derive(Default)]
#[cfg_attr(test, derive(Clone, Copy, Debug, PartialEq, Eq))]
struct DeterminizeWork {
    visits: usize,
    subset_states: usize,
}

#[cfg(test)]
std::thread_local! {
    // The attempted charges from the last construction, including the
    // charge that exhausted a budget. Keeping this per thread lets tests
    // observe the normal repeat and regexp entry points independently.
    static LAST_DETERMINIZE_WORK: std::cell::Cell<DeterminizeWork> = const {
        std::cell::Cell::new(DeterminizeWork { visits: 0, subset_states: 0 })
    };
}

struct DeterminizeScratch {
    seen: Vec<usize>,
    stamp: usize,
    counts: Vec<usize>,
    active: Vec<usize>,
}

impl DeterminizeScratch {
    fn new(state_count: usize) -> Self {
        Self {
            seen: vec![0; state_count],
            stamp: 0,
            counts: vec![0; state_count],
            active: Vec::new(),
        }
    }
}

fn count_visit(visits: &mut usize, delta: usize) -> Result<(), TooComplex> {
    *visits = visits.saturating_add(delta);
    if *visits > MAX_DETERMINIZE_VISITS {
        return Err(TooComplex);
    }
    Ok(())
}

/// A transition range `(min, max, class)` while minimizing.
type ClassRange = (u32, u32, usize);

/// Joining and leaving target states keyed by transition boundary code point.
type SegmentEvents = BTreeMap<u32, (Vec<usize>, Vec<usize>)>;

/// A deterministic automaton over code-point ranges, partial (a missing
/// transition rejects), with each state's transitions sorted and
/// disjoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Dfa {
    states: Vec<DfaState>,
    initial: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct DfaState {
    accept: bool,
    transitions: Vec<Transition>,
}

impl Dfa {
    /// `BasicAutomata.makeEmpty`: no string.
    pub(crate) fn empty() -> Self {
        Self::single_state(false, false)
    }

    /// `BasicAutomata.makeEmptyString`: the empty string only.
    pub(crate) fn empty_string() -> Self {
        Self::single_state(true, false)
    }

    /// `BasicAutomata.makeAnyString`: every string.
    pub(crate) fn any_string() -> Self {
        Self::single_state(true, true)
    }

    fn single_state(accept: bool, looping: bool) -> Self {
        let transitions = if looping {
            vec![Transition {
                min: 0,
                max: MAX_CODE_POINT,
                to: 0,
            }]
        } else {
            Vec::new()
        };
        Self {
            states: vec![DfaState {
                accept,
                transitions,
            }],
            initial: 0,
        }
    }

    /// `BasicAutomata.makeCharRange`: one code point in `min..=max`.
    pub(crate) fn char_range(min: u32, max: u32) -> Self {
        let transitions = if min <= max {
            vec![Transition { min, max, to: 1 }]
        } else {
            Vec::new()
        };
        Self {
            states: vec![
                DfaState {
                    accept: false,
                    transitions,
                },
                DfaState {
                    accept: true,
                    transitions: Vec::new(),
                },
            ],
            initial: 0,
        }
        .minimize()
    }

    /// `BasicAutomata.makeString`: exactly `code_points`.
    pub(crate) fn string(code_points: &[u32]) -> Result<Self, TooComplex> {
        if code_points.len() >= MAX_STATES {
            return Err(TooComplex);
        }
        let mut states: Vec<DfaState> = code_points
            .iter()
            .enumerate()
            .map(|(index, &code_point)| DfaState {
                accept: false,
                transitions: vec![Transition {
                    min: code_point,
                    max: code_point,
                    to: index + 1,
                }],
            })
            .collect();
        states.push(DfaState {
            accept: true,
            transitions: Vec::new(),
        });
        Ok(Self { states, initial: 0 })
    }

    /// Whether the automaton accepts `code_points`.
    pub(crate) fn accepts(&self, code_points: &[u32]) -> bool {
        let mut state = self.initial;
        for &code_point in code_points {
            let transitions = &self.states[state].transitions;
            let index = transitions.partition_point(|transition| transition.max < code_point);
            match transitions.get(index) {
                Some(transition) if transition.min <= code_point => state = transition.to,
                _ => return false,
            }
        }
        self.states[state].accept
    }

    /// Whether the language is empty.
    pub(crate) fn is_empty(&self) -> bool {
        // A minimal automaton keeps no dead state: only the empty language
        // has a non-accepting initial state without transitions.
        !self.states[self.initial].accept && self.states[self.initial].transitions.is_empty()
    }

    /// The language's longest common prefix as `getCommonPrefix` walks it
    /// on a minimal automaton, and whether the language is exactly that
    /// prefix followed by every string (`CompiledAutomaton`'s `ALL` and
    /// `PREFIX`).
    pub(crate) fn common_prefix(&self) -> (Vec<u32>, PrefixForm) {
        let mut prefix = Vec::new();
        let mut visited = vec![false; self.states.len()];
        let mut state = self.initial;
        loop {
            visited[state] = true;
            let current = &self.states[state];
            match current.transitions.as_slice() {
                [only] if !current.accept && only.min == only.max && !visited[only.to] => {
                    prefix.push(only.min);
                    state = only.to;
                }
                _ => break,
            }
        }
        let tail = &self.states[state];
        let universal = tail.accept
            && tail.transitions
                == [Transition {
                    min: 0,
                    max: MAX_CODE_POINT,
                    to: state,
                }];
        let form = if universal {
            PrefixForm::PrefixThenAnything
        } else {
            PrefixForm::Other
        };
        (prefix, form)
    }

    /// `BasicOperations.union`, minimized.
    pub(crate) fn union(parts: &[Self]) -> Result<Self, TooComplex> {
        let mut nfa = Nfa::default();
        let initial = nfa.add_state(false)?;
        for part in parts {
            let start = nfa.embed(part)?;
            nfa.add_epsilon(initial, start)?;
        }
        nfa.determinize(initial)
    }

    /// `BasicOperations.concatenate`, minimized.
    pub(crate) fn concatenate(parts: &[Self]) -> Result<Self, TooComplex> {
        let mut nfa = Nfa::default();
        let initial = nfa.add_state(true)?;
        let mut ends = vec![initial];
        for part in parts {
            let base = nfa.states.len();
            let start = nfa.embed(part)?;
            for &end in &ends {
                nfa.set_accept(end, false);
                nfa.add_epsilon(end, start)?;
            }
            ends = nfa.accepting_from(base);
        }
        nfa.determinize(initial)
    }

    /// `BasicOperations.optional`: the language or the empty string.
    pub(crate) fn optional(&self) -> Result<Self, TooComplex> {
        Self::union(&[Self::empty_string(), self.clone()])
    }

    /// `BasicOperations.repeat(a)`: zero or more repetitions.
    pub(crate) fn repeat(&self) -> Result<Self, TooComplex> {
        let mut nfa = Nfa::default();
        let initial = nfa.add_state(true)?;
        let base = nfa.states.len();
        let start = nfa.embed(self)?;
        nfa.add_epsilon(initial, start)?;
        for end in nfa.accepting_from(base) {
            nfa.add_epsilon(end, initial)?;
        }
        nfa.determinize(initial)
    }

    /// `BasicOperations.repeat(a, min)`: `min` or more repetitions.
    pub(crate) fn repeat_at_least(&self, min: usize) -> Result<Self, TooComplex> {
        Self::check_copies(self, min)?;
        let mut parts = vec![self.clone(); min];
        parts.push(self.repeat()?);
        Self::concatenate(&parts)
    }

    /// `BasicOperations.repeat(a, min, max)`: between `min` and `max`
    /// repetitions, the empty language when `min > max`.
    pub(crate) fn repeat_between(&self, min: usize, max: usize) -> Result<Self, TooComplex> {
        if min > max {
            return Ok(Self::empty());
        }
        Self::check_copies(self, max)?;
        // `L^min`, then `max - min` copies each optional and nested in the
        // one before: `L^min (ε | L (ε | L …))`.
        let mut nfa = Nfa::default();
        let initial = nfa.add_state(true)?;
        let mut ends = vec![initial];
        for copy in 0..max {
            let base = nfa.states.len();
            let start = nfa.embed(self)?;
            for &end in &ends {
                if copy < min {
                    nfa.set_accept(end, false);
                }
                nfa.add_epsilon(end, start)?;
            }
            ends = nfa.accepting_from(base);
        }
        nfa.determinize(initial)
    }

    /// Total number of transitions across all states.
    fn transition_count(&self) -> usize {
        self.states
            .iter()
            .map(|state| state.transitions.len())
            .sum()
    }

    /// Refuses `copies` repetitions of `part` that could not fit.
    fn check_copies(part: &Self, copies: usize) -> Result<(), TooComplex> {
        if copies.saturating_mul(part.states.len()) > MAX_STATES
            || copies.saturating_mul(part.transition_count()) > MAX_TRANSITIONS
        {
            return Err(TooComplex);
        }
        Ok(())
    }

    /// `BasicOperations.complement`: every string not in the language.
    pub(crate) fn complement(&self) -> Result<Self, TooComplex> {
        let mut total = self.totalized()?;
        for state in &mut total.states {
            state.accept = !state.accept;
        }
        Ok(total.minimize())
    }

    /// The automaton with a rejecting sink taking every missing range.
    fn totalized(&self) -> Result<Self, TooComplex> {
        let sink = self.states.len();
        if sink >= MAX_STATES {
            return Err(TooComplex);
        }
        let mut states = self.states.clone();
        let mut total_transitions = 1usize; // sink's self-loop
        for state in &mut states {
            let mut filled = Vec::new();
            let mut next = 0u32;
            for transition in &state.transitions {
                if transition.min > next {
                    total_transitions += 1;
                    if total_transitions > MAX_TRANSITIONS {
                        return Err(TooComplex);
                    }
                    filled.push(Transition {
                        min: next,
                        max: transition.min - 1,
                        to: sink,
                    });
                }
                total_transitions += 1;
                if total_transitions > MAX_TRANSITIONS {
                    return Err(TooComplex);
                }
                filled.push(*transition);
                next = transition.max.saturating_add(1);
            }
            if next <= MAX_CODE_POINT {
                total_transitions += 1;
                if total_transitions > MAX_TRANSITIONS {
                    return Err(TooComplex);
                }
                filled.push(Transition {
                    min: next,
                    max: MAX_CODE_POINT,
                    to: sink,
                });
            }
            state.transitions = filled;
        }
        states.push(DfaState {
            accept: false,
            transitions: vec![Transition {
                min: 0,
                max: MAX_CODE_POINT,
                to: sink,
            }],
        });
        Ok(Self {
            states,
            initial: self.initial,
        })
    }

    /// `BasicOperations.intersection`: the strings in both languages.
    pub(crate) fn intersection(&self, other: &Self) -> Result<Self, TooComplex> {
        let mut numbers: HashMap<(usize, usize), usize> = HashMap::new();
        let mut pairs = vec![(self.initial, other.initial)];
        numbers.insert(pairs[0], 0);
        let mut states = Vec::new();
        let mut next = 0;
        let mut total_transitions = 0usize;
        while next < pairs.len() {
            let (left, right) = pairs[next];
            next += 1;
            let left_transitions = &self.states[left].transitions;
            let right_transitions = &other.states[right].transitions;
            let mut transitions = Vec::new();
            let (mut i, mut j) = (0usize, 0usize);
            while i < left_transitions.len() && j < right_transitions.len() {
                let first = left_transitions[i];
                let second = right_transitions[j];
                let min = first.min.max(second.min);
                let max = first.max.min(second.max);
                if min <= max {
                    if total_transitions >= MAX_TRANSITIONS {
                        return Err(TooComplex);
                    }
                    let pair = (first.to, second.to);
                    let to = if let Some(&number) = numbers.get(&pair) {
                        number
                    } else {
                        if pairs.len() >= MAX_STATES {
                            return Err(TooComplex);
                        }
                        numbers.insert(pair, pairs.len());
                        pairs.push(pair);
                        pairs.len() - 1
                    };
                    total_transitions += 1;
                    transitions.push(Transition { min, max, to });
                }
                if first.max <= second.max {
                    i += 1;
                }
                if second.max <= first.max {
                    j += 1;
                }
            }
            if !transitions.is_sorted() {
                transitions.sort_unstable();
            }
            debug_assert!(transitions.windows(2).all(|w| w[0].max < w[1].min));
            states.push(DfaState {
                accept: self.states[left].accept && other.states[right].accept,
                transitions,
            });
        }
        Ok(Self { states, initial: 0 }.minimize())
    }

    /// A state's transitions to live states, by class, adjacent ranges to
    /// one class joined.
    fn reduced(state: &DfaState, class: &[usize], live: &[bool]) -> Vec<ClassRange> {
        let mut out: Vec<ClassRange> = Vec::new();
        for transition in state
            .transitions
            .iter()
            .filter(|transition| live[transition.to])
        {
            let target = class[transition.to];
            match out.last_mut() {
                Some(last) if last.2 == target && last.1 + 1 == transition.min => {
                    last.1 = transition.max;
                }
                _ => out.push((transition.min, transition.max, target)),
            }
        }
        out
    }

    /// The automaton whose states are the classes.
    fn quotient(&self, class: &[usize], live: &[bool], count: usize) -> Self {
        let mut states: Vec<Option<DfaState>> = vec![None; count];
        for (number, state) in self.states.iter().enumerate() {
            if !live[number] || states[class[number]].is_some() {
                continue;
            }
            let transitions = Self::reduced(state, class, live)
                .into_iter()
                .map(|(min, max, to)| Transition { min, max, to })
                .collect();
            states[class[number]] = Some(DfaState {
                accept: state.accept,
                transitions,
            });
        }
        Self {
            states: states.into_iter().map(Option::unwrap_or_default).collect(),
            initial: class[self.initial],
        }
        .renumbered()
    }

    /// The same automaton with its states numbered in breadth-first order
    /// from the initial state, so that two minimal automata of one
    /// language are equal.
    fn renumbered(&self) -> Self {
        let mut numbers: Vec<Option<usize>> = vec![None; self.states.len()];
        let mut order = vec![self.initial];
        numbers[self.initial] = Some(0);
        let mut next = 0;
        while next < order.len() {
            for transition in &self.states[order[next]].transitions {
                if numbers[transition.to].is_none() {
                    numbers[transition.to] = Some(order.len());
                    order.push(transition.to);
                }
            }
            next += 1;
        }
        let states = order
            .iter()
            .map(|&old| DfaState {
                accept: self.states[old].accept,
                transitions: self.states[old]
                    .transitions
                    .iter()
                    .map(|transition| Transition {
                        to: numbers[transition.to].unwrap_or(0),
                        ..*transition
                    })
                    .collect(),
            })
            .collect();
        Self { states, initial: 0 }
    }
}

/// Whether a language is its common prefix followed by every string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PrefixForm {
    /// `p·Σ*`: `CompiledAutomaton` enumerates it as `PREFIX` (or `ALL`).
    PrefixThenAnything,
    /// Anything else: `NORMAL` (or `NONE` and `SINGLE`, which accept the
    /// same terms).
    Other,
}

/// The code points of a term's bytes as `UTF32ToUTF8` encodes them: the
/// shortest form of every code point up to U+10FFFF, the surrogates
/// included (Lucene's conversion does not exclude them). `None` for bytes
/// no compiled automaton can accept.
pub(crate) fn decode_code_points(bytes: &[u8]) -> Option<Vec<u32>> {
    let mut code_points = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let lead = u32::from(bytes[at]);
        let (length, initial, minimum) = match lead {
            0x00..=0x7F => (1, lead, 0),
            0xC0..=0xDF => (2, lead & 0x1F, 0x80),
            0xE0..=0xEF => (3, lead & 0x0F, 0x800),
            0xF0..=0xF7 => (4, lead & 0x07, 0x1_0000),
            _ => return None,
        };
        let continuation = bytes.get(at + 1..at + length)?;
        let mut code_point = initial;
        for &byte in continuation {
            if byte & 0xC0 != 0x80 {
                return None;
            }
            code_point = (code_point << 6) | u32::from(byte & 0x3F);
        }
        if code_point < minimum || code_point > MAX_CODE_POINT {
            return None;
        }
        code_points.push(code_point);
        at += length;
    }
    Some(code_points)
}

/// `new BytesRef(CharSequence)` of a string given by its code points:
/// `UnicodeUtil.UTF16toUTF8`, which writes U+FFFD for a surrogate.
pub(crate) fn java_utf8(code_points: &[u32]) -> Vec<u8> {
    code_points
        .iter()
        .map(|&code_point| char::from_u32(code_point).unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect::<String>()
        .into_bytes()
}

/// The bytes `UTF32ToUTF8` reads `code_points` as: their shortest UTF-8
/// forms, a surrogate as its three-byte form. Every term a `NORMAL`
/// automaton accepts starts with this encoding of its common prefix.
pub(crate) fn encode_code_points(code_points: &[u32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(code_points.len());
    for &code_point in code_points {
        // Each continuation byte holds six bits; the casts keep the low
        // eight of a value already masked or shifted below 0x100.
        let continuation = |shift: u32| 0x80 | ((code_point >> shift) & 0x3F) as u8;
        match code_point {
            0..=0x7F => bytes.push(code_point as u8),
            0x80..=0x7FF => bytes.extend([0xC0 | (code_point >> 6) as u8, continuation(0)]),
            0x800..=0xFFFF => bytes.extend([
                0xE0 | (code_point >> 12) as u8,
                continuation(6),
                continuation(0),
            ]),
            _ => bytes.extend([
                0xF0 | (code_point >> 18) as u8,
                continuation(12),
                continuation(6),
                continuation(0),
            ]),
        }
    }
    bytes
}

/// The code points of a Java string's UTF-16 units, as
/// `String.codePointAt` steps through them: an unpaired surrogate is its
/// own code point.
pub(crate) fn code_points_of_units(units: &[u16]) -> Vec<u32> {
    char::decode_utf16(units.iter().copied())
        .map(|decoded| {
            decoded.map_or_else(
                |unpaired| u32::from(unpaired.unpaired_surrogate()),
                u32::from,
            )
        })
        .collect()
}

#[cfg(test)]
#[path = "automaton_tests.rs"]
mod tests;
