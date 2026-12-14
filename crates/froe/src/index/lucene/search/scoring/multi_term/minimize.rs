//! Linear live-state pruning and Hopcroft partition refinement for [`Dfa`].

use std::collections::HashMap;

use super::Dfa;

/// An incoming transition `from --[min, max]--> target` used by Hopcroft
/// refinement.
#[derive(Clone, Copy)]
struct RevEdge {
    from: usize,
    min: u32,
    max: u32,
}

/// Disjoint partition of live states into equivalence-class blocks with
/// O(1) state removal when splitting.
struct Partition {
    blocks: Vec<Vec<usize>>,
    block_of: Vec<usize>,
    pos_in_block: Vec<usize>,
}

impl Partition {
    fn new(dfa: &Dfa, live: &[bool]) -> (Self, usize) {
        let n = dfa.states.len();
        let mut non_accepting = Vec::new();
        let mut accepting = Vec::new();
        for (state, &is_live) in live.iter().enumerate() {
            if !is_live {
                continue;
            }
            if dfa.states[state].accept {
                accepting.push(state);
            } else {
                non_accepting.push(state);
            }
        }
        let live_count = non_accepting.len() + accepting.len();
        let mut blocks = Vec::with_capacity(2);
        if !non_accepting.is_empty() {
            blocks.push(non_accepting);
        }
        if !accepting.is_empty() {
            blocks.push(accepting);
        }
        let mut block_of = vec![usize::MAX; n];
        let mut pos_in_block = vec![0; n];
        for (block_id, members) in blocks.iter().enumerate() {
            for (pos, &state) in members.iter().enumerate() {
                block_of[state] = block_id;
                pos_in_block[state] = pos;
            }
        }
        (
            Self {
                blocks,
                block_of,
                pos_in_block,
            },
            live_count,
        )
    }

    fn move_state(&mut self, state: usize, to_block: usize) {
        let from_block = self.block_of[state];
        let pos = self.pos_in_block[state];
        let last = self.blocks[from_block].pop().expect("state in its block");
        if pos < self.blocks[from_block].len() {
            self.blocks[from_block][pos] = last;
            self.pos_in_block[last] = pos;
        }
        self.pos_in_block[state] = self.blocks[to_block].len();
        self.blocks[to_block].push(state);
        self.block_of[state] = to_block;
    }

    fn split_off(&mut self, states: &[usize]) -> usize {
        let new_block = self.blocks.len();
        self.blocks.push(Vec::with_capacity(states.len()));
        for &state in states {
            self.move_state(state, new_block);
        }
        new_block
    }
}

/// Scratch workspace for Hopcroft's partition-refinement loop over code-point
/// range transitions.
struct Refiner {
    partition: Partition,
    live_count: usize,
    rev_edges: Vec<Vec<RevEdge>>,
    worklist: Vec<usize>,
    touched_gen: Vec<u64>,
    block_gen: Vec<u64>,
    generation: u64,
    per_from: Vec<Vec<(u32, u32)>>,
    touched_states: Vec<usize>,
    block_touched: Vec<Vec<usize>>,
    touched_blocks: Vec<usize>,
}

impl Refiner {
    fn new(dfa: &Dfa, live: &[bool]) -> Self {
        let n = dfa.states.len();
        let (partition, live_count) = Partition::new(dfa, live);
        let mut rev_edges = vec![Vec::new(); n];
        for (from, state) in dfa.states.iter().enumerate() {
            if !live[from] {
                continue;
            }
            for transition in &state.transitions {
                if live[transition.to] {
                    rev_edges[transition.to].push(RevEdge {
                        from,
                        min: transition.min,
                        max: transition.max,
                    });
                }
            }
        }
        // Push both initial blocks onto the worklist because transitions to
        // the implicit dead state are omitted from partial DFAs; push the
        // smaller block last so the LIFO worklist processes it first.
        let worklist = match partition.blocks.as_slice() {
            [first, second] if first.len() < second.len() => vec![1, 0],
            [_, _] => vec![0, 1],
            [_] => vec![0],
            _ => Vec::new(),
        };
        Self {
            partition,
            live_count,
            rev_edges,
            worklist,
            touched_gen: vec![0; n],
            block_gen: vec![0; n],
            generation: 0,
            per_from: vec![Vec::new(); n],
            touched_states: Vec::new(),
            block_touched: vec![Vec::new(); n],
            touched_blocks: Vec::new(),
        }
    }

    fn refine(&mut self) {
        while let Some(splitter) = self.worklist.pop() {
            self.collect_incoming(splitter);
            self.group_touched_by_block();
            for idx in 0..self.touched_blocks.len() {
                let block = self.touched_blocks[idx];
                self.split_block(block);
            }
            if self.partition.blocks.len() == self.live_count {
                break;
            }
        }
    }

    fn collect_incoming(&mut self, splitter: usize) {
        self.generation += 1;
        let generation = self.generation;
        self.touched_states.clear();
        for &target in &self.partition.blocks[splitter] {
            for &edge in &self.rev_edges[target] {
                if self.touched_gen[edge.from] != generation {
                    self.touched_gen[edge.from] = generation;
                    self.per_from[edge.from].clear();
                    self.touched_states.push(edge.from);
                }
                self.per_from[edge.from].push((edge.min, edge.max));
            }
        }
    }

    fn group_touched_by_block(&mut self) {
        let generation = self.generation;
        self.touched_blocks.clear();
        for &from in &self.touched_states {
            normalize_ranges(&mut self.per_from[from]);
            let block = self.partition.block_of[from];
            if self.block_gen[block] != generation {
                self.block_gen[block] = generation;
                self.block_touched[block].clear();
                self.touched_blocks.push(block);
            }
            self.block_touched[block].push(from);
        }
    }

    fn split_block(&mut self, block: usize) {
        let block_len = self.partition.blocks[block].len();
        if block_len <= 1 {
            return;
        }
        let touched = std::mem::take(&mut self.block_touched[block]);
        let untouched_len = block_len - touched.len();
        let first_ranges = &self.per_from[touched[0]];
        let all_equal = touched[1..]
            .iter()
            .all(|&state| self.per_from[state] == *first_ranges);

        if all_equal {
            if untouched_len > 0 {
                if untouched_len >= touched.len() {
                    self.push_split(&touched);
                } else {
                    let untouched = self.collect_untouched(block);
                    self.push_split(&untouched);
                }
            }
        } else {
            self.split_multi_block(block, &touched, untouched_len);
        }
        self.block_touched[block] = touched;
    }

    fn split_multi_block(&mut self, block: usize, touched: &[usize], untouched_len: usize) {
        let mut groups: Vec<Vec<usize>> = Vec::new();
        let mut group_map: HashMap<&[(u32, u32)], usize> = HashMap::new();
        for &state in touched {
            let key = self.per_from[state].as_slice();
            if let Some(&idx) = group_map.get(key) {
                groups[idx].push(state);
            } else {
                let idx = groups.len();
                group_map.insert(key, idx);
                groups.push(vec![state]);
            }
        }
        let best_idx = groups
            .iter()
            .enumerate()
            .max_by_key(|(_, group)| group.len())
            .map(|(idx, _)| idx)
            .expect("non-empty groups");

        if untouched_len >= groups[best_idx].len() {
            for group in &groups {
                self.push_split(group);
            }
        } else {
            for (idx, group) in groups.iter().enumerate() {
                if idx != best_idx {
                    self.push_split(group);
                }
            }
            if untouched_len > 0 {
                let untouched = self.collect_untouched(block);
                self.push_split(&untouched);
            }
        }
    }

    fn push_split(&mut self, states: &[usize]) {
        let new_block = self.partition.split_off(states);
        self.worklist.push(new_block);
    }

    fn collect_untouched(&self, block: usize) -> Vec<usize> {
        let generation = self.generation;
        self.partition.blocks[block]
            .iter()
            .copied()
            .filter(|&state| self.touched_gen[state] != generation)
            .collect()
    }
}

fn normalize_ranges(ranges: &mut Vec<(u32, u32)>) {
    if ranges.len() <= 1 {
        return;
    }
    ranges.sort_unstable();
    let mut write = 0;
    for read in 1..ranges.len() {
        let (min, max) = ranges[read];
        if ranges[write].1.checked_add(1) == Some(min) {
            ranges[write].1 = max;
        } else {
            write += 1;
            ranges[write] = (min, max);
        }
    }
    ranges.truncate(write + 1);
}

impl Dfa {
    /// The minimal automaton of the same language: unreachable and dead
    /// states removed (`removeDeadTransitions`), equivalent states merged
    /// (Hopcroft's partition refinement), and adjacent ranges to one state
    /// joined (`State.reduce`).
    pub(super) fn minimize(&self) -> Self {
        let live = self.live_states();
        if !live[self.initial] {
            return Self::empty();
        }
        let mut refiner = Refiner::new(self, &live);
        refiner.refine();
        let count = refiner.partition.blocks.len();
        self.quotient(&refiner.partition.block_of, &live, count)
    }

    /// The states from which an accepting state is reachable and which
    /// the initial state reaches.
    fn live_states(&self) -> Vec<bool> {
        let n = self.states.len();
        let mut reachable = vec![false; n];
        let mut stack = vec![self.initial];
        reachable[self.initial] = true;
        while let Some(state) = stack.pop() {
            for transition in &self.states[state].transitions {
                if !reachable[transition.to] {
                    reachable[transition.to] = true;
                    stack.push(transition.to);
                }
            }
        }
        let mut rev_adj = vec![Vec::new(); n];
        let mut productive = vec![false; n];
        for (from, state) in self.states.iter().enumerate() {
            if !reachable[from] {
                continue;
            }
            if state.accept {
                productive[from] = true;
                stack.push(from);
            }
            for transition in &state.transitions {
                rev_adj[transition.to].push(from);
            }
        }
        while let Some(state) = stack.pop() {
            for &prev in &rev_adj[state] {
                if !productive[prev] {
                    productive[prev] = true;
                    stack.push(prev);
                }
            }
        }
        productive
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::regexp;
    use super::super::{Dfa, DfaState, Transition};

    /// Reference Moore partition refinement to verify Hopcroft equivalence on
    /// tricky partial DFAs.
    fn moore_minimize(dfa: &Dfa) -> Dfa {
        type Signature = (usize, Vec<super::super::ClassRange>);

        let live = dfa.live_states();
        if !live[dfa.initial] {
            return Dfa::empty();
        }
        let mut class: Vec<usize> = dfa
            .states
            .iter()
            .map(|state| usize::from(state.accept))
            .collect();
        let mut count = 0;
        loop {
            let mut signatures: std::collections::HashMap<Signature, usize> =
                std::collections::HashMap::new();
            let mut refined = vec![0; dfa.states.len()];
            for (number, state) in dfa.states.iter().enumerate() {
                if !live[number] {
                    continue;
                }
                let signature = (class[number], Dfa::reduced(state, &class, &live));
                let next = signatures.len();
                refined[number] = *signatures.entry(signature).or_insert(next);
            }
            let refined_count = signatures.len();
            class = refined;
            if refined_count == count {
                break;
            }
            count = refined_count;
        }
        dfa.quotient(&class, &live, count)
    }

    #[test]
    fn large_exact_repetition_minimizes_quickly_and_accurately() {
        let pattern: Vec<u16> = "a{49999}".encode_utf16().collect();
        let dfa = regexp::parse(&pattern)
            .expect("parses")
            .to_automaton()
            .expect("within MAX_STATES");
        assert_eq!(dfa.states.len(), 50_000);
        let exact = vec![u32::from('a'); 49_999];
        let shorter = vec![u32::from('a'); 49_998];
        let longer = vec![u32::from('a'); 50_000];
        assert!(dfa.accepts(&exact));
        assert!(!dfa.accepts(&shorter));
        assert!(!dfa.accepts(&longer));
    }

    fn state(accept: bool, transitions: &[(char, char, usize)]) -> DfaState {
        DfaState {
            accept,
            transitions: transitions
                .iter()
                .map(|&(min, max, to)| Transition {
                    min: u32::from(min),
                    max: u32::from(max),
                    to,
                })
                .collect(),
        }
    }

    #[test]
    fn partial_dfa_with_all_accepting_or_adjacent_ranges_matches_moore() {
        // Case 1: all live states accepting (0 --'a'--> 1, 1 has no transitions).
        let all_accept = Dfa {
            states: vec![state(true, &[('a', 'a', 1)]), state(true, &[])],
            initial: 0,
        };
        assert_eq!(all_accept.minimize(), moore_minimize(&all_accept));

        // Case 2: non-accepting block smaller than accepting block, where
        // accepting states differ only in partial transitions.
        let partial_accept = Dfa {
            states: vec![
                state(false, &[('b', 'b', 1)]),
                state(true, &[('a', 'a', 2)]),
                state(true, &[]),
            ],
            initial: 0,
        };
        assert_eq!(partial_accept.minimize(), moore_minimize(&partial_accept));

        // Case 3: split ranges to equivalent targets merge into one range.
        let split_ranges = Dfa {
            states: vec![
                state(false, &[('a', 'c', 1), ('d', 'f', 2)]),
                state(true, &[]),
                state(true, &[]),
                // Equivalent to state 0 via a single merged range 'a'..='f'.
                state(false, &[('a', 'f', 1)]),
            ],
            initial: 0,
        };
        assert_eq!(split_ranges.minimize(), moore_minimize(&split_ranges));

        // Case 4: dead and unreachable states are pruned.
        let with_dead = Dfa {
            states: vec![
                state(false, &[('a', 'a', 1), ('b', 'b', 2)]),
                state(true, &[]),
                state(false, &[('c', 'c', 2)]),
                state(true, &[]),
            ],
            initial: 0,
        };
        assert_eq!(with_dead.minimize(), moore_minimize(&with_dead));
    }
}
