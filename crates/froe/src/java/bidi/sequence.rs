//! The implicit rules on one isolating run sequence: W1–W7, N0 (paired
//! brackets, BD14–BD16), N1–N2 and I1–I2 (UAX #9 revision 46).
//!
//! Spec: `docs/clean-room/spec-java-bidi.md` §2.1. Public reference:
//! UAX #9. Written clean-room; no JDK or prior-port source consulted.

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

/// N0 over the sequence's current types `t`.
fn resolve_brackets(sequence: &Sequence<'_>, t: &mut [Class], embedding: Class) {
    let members = sequence.members;
    // BD16, with no depth limit. One image quirk: an opening bracket with
    // a canonically equivalent twin (U+2329, U+3008) that its very own
    // closing bracket (U+232A, U+3009) pairs around no strong type stays on
    // the stack, open to the twin's closing bracket only (`Some(closer)`
    // records which closed it). And a bracket is one by its original class
    // (ON), even where an override has made it L or R.
    let mut stack: Vec<(u32, usize, Option<u32>)> = Vec::new();
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    for (index, &at) in members.iter().enumerate() {
        if sequence.original[at] != Class::ON {
            continue;
        }
        let point = sequence.points[at];
        if let Some(key) = opening_key(point) {
            stack.push((key, index, None));
        } else if let Some(key) = closing_key(point)
            && let Some(depth) = stack.iter().rposition(|&(open, _, closed_by)| {
                open == key && closed_by.is_none_or(|closer| closer != point)
            })
        {
            let (_, open, closed_by) = stack[depth];
            pairs.push((open, index));
            let neutral = t[open + 1..index]
                .iter()
                .all(|&class| strong_direction(class).is_none());
            let twinned = matches!(
                (sequence.points[members[open]], point),
                (0x2329, 0x232A) | (0x3008, 0x3009)
            );
            if closed_by.is_none() && neutral && twinned {
                stack.truncate(depth + 1);
                stack[depth].2 = Some(point);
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
    for (open, close) in pairs {
        let mut found_embedding = false;
        let mut found_opposite = false;
        for &class in &t[open + 1..close] {
            match strong_direction(class) {
                Some(direction) if direction == embedding => found_embedding = true,
                Some(_) => found_opposite = true,
                None => {}
            }
        }
        let resolved = if found_embedding {
            embedding
        } else if found_opposite {
            let context = t[..open]
                .iter()
                .rev()
                .find_map(|&class| strong_direction(class))
                .unwrap_or(sequence.number_sos);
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
