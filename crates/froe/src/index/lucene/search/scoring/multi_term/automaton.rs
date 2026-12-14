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

use std::collections::{BTreeMap, HashMap, HashSet};

/// `Character.MAX_CODE_POINT`: Lucene's automata range over every code
/// point, the surrogates included.
pub(crate) const MAX_CODE_POINT: u32 = 0x10_FFFF;

/// The most states any automaton froe builds for one query may have.
pub(crate) const MAX_STATES: usize = 100_000;

/// Why an automaton could not be built within [`MAX_STATES`].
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
    pub(crate) fn add_transition(&mut self, from: usize, min: u32, max: u32, to: usize) {
        self.states[from]
            .transitions
            .push(Transition { min, max, to });
    }

    /// An epsilon move `from --> to`.
    pub(crate) fn add_epsilon(&mut self, from: usize, to: usize) {
        self.states[from].epsilons.push(to);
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
    fn closure(&self, seeds: impl IntoIterator<Item = usize>) -> Vec<usize> {
        let mut seen: HashSet<usize> = HashSet::new();
        let mut stack: Vec<usize> = seeds
            .into_iter()
            .filter(|&seed| seen.insert(seed))
            .collect();
        let mut members = Vec::new();
        while let Some(state) = stack.pop() {
            members.push(state);
            for &next in &self.states[state].epsilons {
                if seen.insert(next) {
                    stack.push(next);
                }
            }
        }
        members.sort_unstable();
        members
    }

    /// The minimal deterministic automaton of the language from `initial`:
    /// subset construction, then minimization.
    pub(crate) fn determinize(&self, initial: usize) -> Result<Dfa, TooComplex> {
        let start = self.closure([initial]);
        let mut numbers: HashMap<Vec<usize>, usize> = HashMap::new();
        let mut sets = vec![start.clone()];
        numbers.insert(start, 0);
        let mut states = Vec::new();
        let mut next = 0;
        while next < sets.len() {
            let set = sets[next].clone();
            next += 1;
            let accept = set.iter().any(|&state| self.states[state].accept);
            let mut transitions = Vec::new();
            for (min, max, targets) in self.segments(&set) {
                let target = self.closure(targets);
                let to = if let Some(&number) = numbers.get(&target) {
                    number
                } else {
                    if sets.len() >= MAX_STATES {
                        return Err(TooComplex);
                    }
                    numbers.insert(target.clone(), sets.len());
                    sets.push(target);
                    sets.len() - 1
                };
                transitions.push(Transition { min, max, to });
            }
            states.push(DfaState {
                accept,
                transitions,
            });
        }
        Ok(Dfa { states, initial: 0 }.minimize())
    }

    /// The set's transitions split into disjoint ranges, each with the
    /// states it leads to, in code-point order.
    fn segments(&self, set: &[usize]) -> Vec<(u32, u32, Vec<usize>)> {
        // A sweep over the range boundaries: at each one the targets whose
        // range starts there join, and those whose range ended leave.
        let mut events: BTreeMap<u32, (Vec<usize>, Vec<usize>)> = BTreeMap::new();
        for &state in set {
            for transition in &self.states[state].transitions {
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
        let points: Vec<u32> = events.keys().copied().collect();
        let mut active: BTreeMap<usize, usize> = BTreeMap::new();
        let mut segments = Vec::new();
        for (index, point) in points.iter().enumerate() {
            let (joining, leaving) = &events[point];
            for to in leaving {
                if let Some(count) = active.get_mut(to) {
                    *count -= 1;
                    if *count == 0 {
                        active.remove(to);
                    }
                }
            }
            for &to in joining {
                *active.entry(to).or_default() += 1;
            }
            if !active.is_empty() {
                let end = points
                    .get(index + 1)
                    .map_or(MAX_CODE_POINT, |next| next - 1);
                segments.push((*point, end, active.keys().copied().collect()));
            }
        }
        segments
    }
}

/// A transition range `(min, max, class)` while minimizing.
type ClassRange = (u32, u32, usize);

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
            nfa.add_epsilon(initial, start);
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
                nfa.add_epsilon(end, start);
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
        nfa.add_epsilon(initial, start);
        for end in nfa.accepting_from(base) {
            nfa.add_epsilon(end, initial);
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
                nfa.add_epsilon(end, start);
            }
            ends = nfa.accepting_from(base);
        }
        nfa.determinize(initial)
    }

    /// Refuses `copies` repetitions of `part` that could not fit.
    fn check_copies(part: &Self, copies: usize) -> Result<(), TooComplex> {
        if copies.saturating_mul(part.states.len()) > MAX_STATES {
            return Err(TooComplex);
        }
        Ok(())
    }

    /// `BasicOperations.complement`: every string not in the language.
    pub(crate) fn complement(&self) -> Self {
        let mut total = self.totalized();
        for state in &mut total.states {
            state.accept = !state.accept;
        }
        total.minimize()
    }

    /// The automaton with a rejecting sink taking every missing range.
    fn totalized(&self) -> Self {
        let sink = self.states.len();
        let mut states = self.states.clone();
        for state in &mut states {
            let mut filled = Vec::new();
            let mut next = 0u32;
            for transition in &state.transitions {
                if transition.min > next {
                    filled.push(Transition {
                        min: next,
                        max: transition.min - 1,
                        to: sink,
                    });
                }
                filled.push(*transition);
                next = transition.max.saturating_add(1);
            }
            if next <= MAX_CODE_POINT {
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
        Self {
            states,
            initial: self.initial,
        }
    }

    /// `BasicOperations.intersection`: the strings in both languages.
    pub(crate) fn intersection(&self, other: &Self) -> Result<Self, TooComplex> {
        let mut numbers: HashMap<(usize, usize), usize> = HashMap::new();
        let mut pairs = vec![(self.initial, other.initial)];
        numbers.insert(pairs[0], 0);
        let mut states = Vec::new();
        let mut next = 0;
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
mod tests {
    use super::*;

    fn word(text: &str) -> Vec<u32> {
        text.chars().map(u32::from).collect()
    }

    fn string(text: &str) -> Dfa {
        Dfa::string(&word(text)).expect("small")
    }

    #[test]
    fn concatenation_union_and_repetition_accept_their_languages() {
        let ab = Dfa::concatenate(&[string("a"), Dfa::char_range(u32::from('b'), u32::from('c'))])
            .unwrap();
        assert!(ab.accepts(&word("ab")) && ab.accepts(&word("ac")) && !ab.accepts(&word("a")));
        let either = Dfa::union(&[string("x"), ab.clone()]).unwrap();
        assert!(
            either.accepts(&word("x"))
                && either.accepts(&word("ac"))
                && !either.accepts(&word("xa"))
        );
        let star = ab.repeat().unwrap();
        assert!(star.accepts(&[]) && star.accepts(&word("abac")) && !star.accepts(&word("aba")));
        let between = string("a").repeat_between(1, 3).unwrap();
        assert!(
            !between.accepts(&[])
                && between.accepts(&word("aaa"))
                && !between.accepts(&word("aaaa"))
        );
        assert!(string("a").repeat_between(2, 1).unwrap().is_empty());
        let at_least = string("a").repeat_at_least(2).unwrap();
        assert!(!at_least.accepts(&word("a")) && at_least.accepts(&word("aaaaa")));
    }

    #[test]
    fn complement_and_intersection_range_over_every_code_point() {
        let not_a = string("a").complement();
        assert!(not_a.accepts(&[]) && not_a.accepts(&[0xD800]) && !not_a.accepts(&word("a")));
        assert!(not_a.accepts(&[MAX_CODE_POINT, 0]));
        let both = Dfa::any_string().intersection(&not_a).unwrap();
        assert_eq!(both, not_a);
        assert!(Dfa::any_string().complement().is_empty());
    }

    #[test]
    fn minimal_automata_reveal_a_prefix_followed_by_anything() {
        let prefixed = Dfa::concatenate(&[string("ab"), Dfa::any_string()]).unwrap();
        assert_eq!(
            prefixed.common_prefix(),
            (word("ab"), PrefixForm::PrefixThenAnything)
        );
        assert_eq!(
            Dfa::any_string().common_prefix(),
            (Vec::new(), PrefixForm::PrefixThenAnything)
        );
        let longer = Dfa::concatenate(&[
            string("ab"),
            Dfa::char_range(0, MAX_CODE_POINT),
            Dfa::any_string(),
        ])
        .unwrap();
        assert_eq!(longer.common_prefix(), (word("ab"), PrefixForm::Other));
        assert_eq!(
            string("abc").common_prefix(),
            (word("abc"), PrefixForm::Other)
        );
    }

    #[test]
    fn term_bytes_decode_as_lucene_encodes_code_points() {
        assert_eq!(
            decode_code_points(b"a\xed\xa0\x80"),
            Some(vec![0x61, 0xD800])
        );
        assert_eq!(
            decode_code_points("\u{1d538}".as_bytes()),
            Some(vec![0x1_D538])
        );
        assert_eq!(decode_code_points(b"\xc0\x80"), None);
        assert_eq!(decode_code_points(b"\xf4\x90\x80\x80"), None);
        assert_eq!(decode_code_points(b"ab\xc3"), None);
        assert_eq!(decode_code_points(b"\xff"), None);
        assert_eq!(java_utf8(&[0x61, 0xDFFF]), b"a\xef\xbf\xbd");
    }

    #[test]
    fn surrogates_encode_in_three_bytes() {
        assert_eq!(
            encode_code_points(&[0x61, 0xD800, 0x1_D538]),
            b"a\xed\xa0\x80\xf0\x9d\x94\xb8"
        );
        assert_eq!(
            encode_code_points(&[0xE9, 0x800]),
            "\u{e9}\u{800}".as_bytes()
        );
    }

    #[test]
    fn construction_past_the_state_budget_is_refused() {
        let long = vec![u32::from('a'); MAX_STATES];
        assert_eq!(Dfa::string(&long), Err(TooComplex));
        assert_eq!(string("ab").repeat_between(0, MAX_STATES), Err(TooComplex));
    }

    #[test]
    fn intersection_with_many_disjoint_transitions_runs_in_linear_time() {
        let count = 32_000u32;
        let left_transitions: Vec<Transition> = (0..count)
            .map(|k| Transition {
                min: 3 * k,
                max: 3 * k + 1,
                to: if k % 2 == 0 { 1 } else { 2 },
            })
            .collect();
        let right_transitions: Vec<Transition> = (0..count)
            .map(|m| Transition {
                min: 4 * m + 1,
                max: 4 * m + 2,
                to: 1,
            })
            .collect();

        let left = Dfa {
            states: vec![
                DfaState {
                    accept: false,
                    transitions: left_transitions,
                },
                DfaState {
                    accept: true,
                    transitions: vec![Transition {
                        min: u32::from('a'),
                        max: u32::from('a'),
                        to: 3,
                    }],
                },
                DfaState {
                    accept: true,
                    transitions: vec![Transition {
                        min: u32::from('b'),
                        max: u32::from('b'),
                        to: 3,
                    }],
                },
                DfaState {
                    accept: true,
                    transitions: Vec::new(),
                },
            ],
            initial: 0,
        };
        let right = Dfa {
            states: vec![
                DfaState {
                    accept: false,
                    transitions: right_transitions,
                },
                DfaState {
                    accept: true,
                    transitions: vec![Transition {
                        min: u32::from('a'),
                        max: u32::from('b'),
                        to: 2,
                    }],
                },
                DfaState {
                    accept: true,
                    transitions: Vec::new(),
                },
            ],
            initial: 0,
        };

        let both = left.intersection(&right).expect("intersects cleanly");
        assert!(!both.accepts(&[]));
        let suffix_a = u32::from('a');
        let suffix_b = u32::from('b');
        let suffix_c = u32::from('c');
        for cp in 0..=(4 * count + 4) {
            assert_eq!(
                both.accepts(&[cp]),
                left.accepts(&[cp]) && right.accepts(&[cp]),
                "mismatch at single code point {cp}"
            );
            assert_eq!(
                both.accepts(&[cp, suffix_a]),
                left.accepts(&[cp, suffix_a]) && right.accepts(&[cp, suffix_a]),
                "mismatch at [{cp}, 'a']"
            );
            assert_eq!(
                both.accepts(&[cp, suffix_b]),
                left.accepts(&[cp, suffix_b]) && right.accepts(&[cp, suffix_b]),
                "mismatch at [{cp}, 'b']"
            );
            assert_eq!(
                both.accepts(&[cp, suffix_c]),
                left.accepts(&[cp, suffix_c]) && right.accepts(&[cp, suffix_c]),
                "mismatch at [{cp}, 'c']"
            );
        }
    }
}
