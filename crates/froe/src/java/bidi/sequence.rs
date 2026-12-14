//! The implicit rules on one isolating run sequence: W1–W7, N0 (paired
//! brackets, BD14–BD16), N1–N2 and I1–I2 (UAX #9 revision 46).
//!
//! Spec: `docs/clean-room/spec-java-bidi.md` §2.1. Public reference:
//! UAX #9. Written clean-room; no JDK or prior-port source consulted.

use std::collections::HashMap;

use super::data::{Class, closing_key, opening_key};

/// One isolating run sequence (BD13) of a paragraph.
pub(super) struct Sequence<'a> {
    /// Indices into the paragraph, in order.
    pub(super) members: &'a [usize],
    /// The embedding level all its characters share.
    pub(super) level: u8,
    pub(super) sos: Class,
    /// The sos W2 and W7 start from (see [`super::line`]).
    pub(super) number_sos: Class,
    /// What the nonspacing marks opening the sequence become (after W7).
    pub(super) mark_sos: Class,
    /// The embedding direction N0 uses, when not the sequence's own.
    pub(super) bracket_embedding: Option<Class>,
    pub(super) eos: Class,
    /// The paragraph's original classes.
    pub(super) original: &'a [Class],
    /// The paragraph's code points.
    pub(super) points: &'a [u32],
}

/// L, or R for R, EN and AN (the strong direction N0 and N1 see); `None`
/// for anything else.
fn strong_direction(class: Class) -> Option<Class> {
    match class {
        Class::L => Some(Class::L),
        Class::R | Class::AL | Class::EN | Class::AN => Some(Class::R),
        _ => None,
    }
}

fn is_neutral(class: Class) -> bool {
    matches!(
        class,
        Class::B
            | Class::S
            | Class::WS
            | Class::ON
            | Class::LRI
            | Class::RLI
            | Class::FSI
            | Class::PDI
    )
}

/// Applies the implicit rules to `sequence`, rewriting `types` and
/// `levels` of its members.
pub(super) fn resolve_sequence(sequence: &Sequence<'_>, types: &mut [Class], levels: &mut [u8]) {
    let members = sequence.members;
    let mut t: Vec<Class> = members.iter().map(|&at| types[at]).collect();

    // The nonspacing marks opening the sequence take `mark_sos` only after
    // W7: W2 to W7 see them as marks.
    let leading = t.iter().take_while(|&&class| class == Class::NSM).count();
    resolve_marks(&mut t[leading..]);
    resolve_numbers(sequence, &mut t);
    resolve_separators(&mut t);
    // W7.
    let mut last_strong = sequence.number_sos;
    for class in &mut t {
        match *class {
            Class::L | Class::R => last_strong = *class,
            Class::EN if last_strong == Class::L => *class = Class::L,
            _ => {}
        }
    }
    t[..leading].fill(sequence.mark_sos);

    let embedding = if sequence.level % 2 == 1 {
        Class::R
    } else {
        Class::L
    };
    resolve_brackets(
        sequence,
        &mut t,
        sequence.bracket_embedding.unwrap_or(embedding),
    );
    resolve_neutrals(sequence, &mut t, embedding);

    // I1 and I2.
    for (index, &at) in members.iter().enumerate() {
        let level = sequence.level;
        levels[at] = match (level % 2 == 1, t[index]) {
            (false, Class::R) | (true, Class::L | Class::EN | Class::AN) => level + 1,
            (false, Class::AN | Class::EN) => level + 2,
            _ => level,
        };
        types[at] = t[index];
    }
}

/// W1 after the leading marks: `t` starts with something else.
fn resolve_marks(t: &mut [Class]) {
    for at in 1..t.len() {
        if t[at] == Class::NSM {
            let before = t[at - 1];
            t[at] = if matches!(before, Class::LRI | Class::RLI | Class::FSI | Class::PDI) {
                Class::ON
            } else {
                before
            };
        }
    }
}

/// W2 and W3.
fn resolve_numbers(sequence: &Sequence<'_>, t: &mut [Class]) {
    let mut last_strong = sequence.number_sos;
    for class in t.iter_mut() {
        match *class {
            Class::L | Class::R | Class::AL => last_strong = *class,
            Class::EN if last_strong == Class::AL => *class = Class::AN,
            _ => {}
        }
    }
    for class in t.iter_mut() {
        if *class == Class::AL {
            *class = Class::R;
        }
    }
}

/// W4, W5 and W6.
fn resolve_separators(t: &mut [Class]) {
    let count = t.len();
    for at in 1..count.saturating_sub(1) {
        let (before, after) = (t[at - 1], t[at + 1]);
        match t[at] {
            Class::ES | Class::CS if before == Class::EN && after == Class::EN => t[at] = Class::EN,
            Class::CS if before == Class::AN && after == Class::AN => t[at] = Class::AN,
            _ => {}
        }
    }
    let mut at = 0;
    while at < count {
        if t[at] != Class::ET {
            at += 1;
            continue;
        }
        let start = at;
        while at < count && t[at] == Class::ET {
            at += 1;
        }
        let touches_number =
            (start > 0 && t[start - 1] == Class::EN) || (at < count && t[at] == Class::EN);
        if touches_number {
            t[start..at].fill(Class::EN);
        }
    }
    for class in t.iter_mut() {
        if matches!(*class, Class::ES | Class::ET | Class::CS) {
            *class = Class::ON;
        }
    }
}

/// N1 and N2.
fn resolve_neutrals(sequence: &Sequence<'_>, t: &mut [Class], embedding: Class) {
    let count = t.len();
    let mut at = 0;
    while at < count {
        if !is_neutral(t[at]) {
            at += 1;
            continue;
        }
        let start = at;
        while at < count && is_neutral(t[at]) {
            at += 1;
        }
        let before = match start.checked_sub(1) {
            None => sequence.sos,
            Some(before) => strong_direction(t[before]).unwrap_or(embedding),
        };
        let after = if at < count {
            strong_direction(t[at]).unwrap_or(embedding)
        } else {
            sequence.eos
        };
        let resolved = if before == after { before } else { embedding };
        t[start..at].fill(resolved);
    }
}

/// Canonical closing key shared by the twin angle brackets U+232A and U+3009.
const TWIN_KEY: u32 = 0x3009;
const TWIN_CLOSE_A: u32 = 0x232A;
const TWIN_CLOSE_B: u32 = 0x3009;

struct StackEntry {
    key: u32,
    open: usize,
    closed_by: Option<u32>,
    prev_for_key: Option<usize>,
    prev_twin_a: Option<usize>,
    prev_twin_b: Option<usize>,
}

#[derive(Default)]
struct BracketStack {
    entries: Vec<StackEntry>,
    last_by_key: HashMap<u32, usize>,
    last_twin_a: Option<usize>,
    last_twin_b: Option<usize>,
}

impl BracketStack {
    fn push(&mut self, key: u32, open: usize) {
        let idx = self.entries.len();
        let (prev_for_key, prev_twin_a, prev_twin_b) = if key == TWIN_KEY {
            let pa = self.last_twin_a.replace(idx);
            let pb = self.last_twin_b.replace(idx);
            (None, pa, pb)
        } else {
            (self.last_by_key.insert(key, idx), None, None)
        };
        self.entries.push(StackEntry {
            key,
            open,
            closed_by: None,
            prev_for_key,
            prev_twin_a,
            prev_twin_b,
        });
    }

    fn find(&self, key: u32, point: u32) -> Option<usize> {
        if key == TWIN_KEY {
            if point == TWIN_CLOSE_A {
                self.last_twin_a
            } else {
                self.last_twin_b
            }
        } else {
            self.last_by_key.get(&key).copied()
        }
    }

    fn truncate(&mut self, len: usize) {
        while self.entries.len() > len {
            let popped = self.entries.pop().expect("len < entries.len()");
            if popped.key == TWIN_KEY {
                if popped.closed_by != Some(TWIN_CLOSE_A) {
                    self.last_twin_a = popped.prev_twin_a;
                }
                if popped.closed_by != Some(TWIN_CLOSE_B) {
                    self.last_twin_b = popped.prev_twin_b;
                }
            } else if let Some(prev) = popped.prev_for_key {
                self.last_by_key.insert(popped.key, prev);
            } else {
                self.last_by_key.remove(&popped.key);
            }
        }
    }

    fn mark_twin_closed(&mut self, depth: usize, point: u32) {
        let entry = &mut self.entries[depth];
        entry.closed_by = Some(point);
        if point == TWIN_CLOSE_A {
            self.last_twin_a = entry.prev_twin_a;
        } else if point == TWIN_CLOSE_B {
            self.last_twin_b = entry.prev_twin_b;
        }
    }
}

/// N0 over the sequence's current types `t`.
fn resolve_brackets(sequence: &Sequence<'_>, t: &mut [Class], embedding: Class) {
    let members = sequence.members;
    // Prefix counts of embedding and opposite strong directions in `t` so each
    // pair's interior check is O(1).
    let mut pref_emb = Vec::with_capacity(t.len() + 1);
    let mut pref_opp = Vec::with_capacity(t.len() + 1);
    pref_emb.push(0_usize);
    pref_opp.push(0_usize);
    for &class in t.iter() {
        let (mut e, mut o) = (*pref_emb.last().unwrap(), *pref_opp.last().unwrap());
        match strong_direction(class) {
            Some(dir) if dir == embedding => e += 1,
            Some(_) => o += 1,
            None => {}
        }
        pref_emb.push(e);
        pref_opp.push(o);
    }

    // BD16, with no depth limit and O(1) per-key lookup. One image quirk: an
    // opening bracket with a canonically equivalent twin (U+2329, U+3008) that
    // its very own closing bracket (U+232A, U+3009) pairs around no strong type
    // stays on the stack, open to the twin's closing bracket only (`Some(closer)`
    // records which closed it). And a bracket is one by its original class
    // (ON), even where an override has made it L or R.
    let mut stack = BracketStack::default();
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    for (index, &at) in members.iter().enumerate() {
        if sequence.original[at] != Class::ON {
            continue;
        }
        let point = sequence.points[at];
        if let Some(key) = opening_key(point) {
            stack.push(key, index);
        } else if let Some(key) = closing_key(point)
            && let Some(depth) = stack.find(key, point)
        {
            let entry = &stack.entries[depth];
            let open = entry.open;
            let closed_by = entry.closed_by;
            pairs.push((open, index));
            let neutral =
                pref_emb[index] == pref_emb[open + 1] && pref_opp[index] == pref_opp[open + 1];
            let twinned = matches!(
                (sequence.points[members[open]], point),
                (0x2329, 0x232A) | (0x3008, 0x3009)
            );
            if closed_by.is_none() && neutral && twinned {
                stack.truncate(depth + 1);
                stack.mark_twin_closed(depth, point);
            } else {
                stack.truncate(depth);
            }
        }
    }
    pairs.sort_unstable();

    let opposite = if embedding == Class::L {
        Class::R
    } else {
        Class::L
    };
    let mut scan = 0_usize;
    let mut context = sequence.number_sos;
    for (open, close) in pairs {
        while scan < open {
            if let Some(direction) = strong_direction(t[scan]) {
                context = direction;
            }
            scan += 1;
        }
        let found_embedding = pref_emb[close] > pref_emb[open + 1];
        let found_opposite = pref_opp[close] > pref_opp[open + 1];
        let resolved = if found_embedding {
            embedding
        } else if found_opposite {
            if context == opposite {
                opposite
            } else {
                embedding
            }
        } else {
            continue;
        };
        // Unlike UAX #9 N0, the image leaves a nonspacing mark after a
        // bracket as W1 made it (ON), for N1 and N2.
        t[open] = resolved;
        t[close] = resolved;
    }
}
