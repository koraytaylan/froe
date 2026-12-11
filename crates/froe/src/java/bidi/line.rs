//! The whole text as one line after the explicit rules: X9's removals,
//! X10's level runs and isolating run sequences, the implicit rules
//! ([`super::sequence`]), L1, and the levels of the removed characters.
//!
//! Level runs end with their paragraph, and sos and eos at a paragraph's
//! edge come from its level, as UAX #9 says. The image lets the previous
//! paragraph leak into a paragraph's first sequence, as probed (spec
//! §2.1 and the WP10 notes in `docs/clean-room/provenance.md`): its number
//! rules, its opening nonspacing mark, its sos after removed characters
//! and its bracket embedding direction; see [`resolve`].
//!
//! Spec: `docs/clean-room/spec-java-bidi.md` §2.1. Public reference:
//! UAX #9. Written clean-room; no JDK or prior-port source consulted.

use super::data::Class;
use super::sequence::{Sequence, resolve_sequence};

/// The text after X1–X8.
pub(super) struct Line<'a> {
    /// The original classes.
    pub(super) original: &'a [Class],
    pub(super) points: &'a [u32],
    /// The level of each code point's paragraph.
    pub(super) paragraph_levels: &'a [u8],
    /// The index of each code point's paragraph; level runs end with it.
    pub(super) paragraphs: &'a [usize],
    /// For each isolate initiator, its matching PDI.
    pub(super) matching_pdi: &'a [Option<usize>],
    /// Whether the text holds an explicit formatting character (and so
    /// went through X1–X8).
    pub(super) explicit: bool,
}

fn direction(level: u8) -> Class {
    if level % 2 == 1 { Class::R } else { Class::L }
}

/// X10: the isolating run sequences of the kept code points `kept`, from
/// level runs that end with their paragraph, chained through matching PDIs.
fn sequences(line: &Line<'_>, embedding: &[u8], kept: &[usize]) -> Vec<Vec<usize>> {
    let count = line.original.len();
    let mut runs: Vec<Vec<usize>> = Vec::new();
    for &at in kept {
        match runs.last_mut() {
            Some(run)
                if embedding[run[0]] == embedding[at]
                    && line.paragraphs[run[0]] == line.paragraphs[at] =>
            {
                run.push(at);
            }
            _ => runs.push(vec![at]),
        }
    }
    let mut run_starting_at = vec![None; count];
    for (index, run) in runs.iter().enumerate() {
        run_starting_at[run[0]] = Some(index);
    }
    let mut chained = vec![false; runs.len()];
    let mut sequences = Vec::new();
    for start in 0..runs.len() {
        if chained[start] {
            continue;
        }
        let mut members = runs[start].clone();
        let mut current = start;
        loop {
            let last = *runs[current].last().expect("runs are not empty");
            let next = if line.original[last].is_isolate_initiator() {
                line.matching_pdi[last].and_then(|pdi| run_starting_at[pdi])
            } else {
                None
            };
            let Some(next) = next else { break };
            chained[next] = true;
            members.extend_from_slice(&runs[next]);
            current = next;
        }
        sequences.push(members);
    }
    sequences
}

/// Resolves the implicit levels of `line` from the explicit `types` and
/// `levels`, returning every code point's final level.
pub(super) fn resolve(line: &Line<'_>, types: &mut [Class], levels: &mut [u8]) -> Vec<u8> {
    let original = line.original;
    let count = original.len();
    let embedding = levels.to_vec();
    let kept: Vec<usize> = (0..count)
        .filter(|&at| !original[at].is_removed_by_x9())
        .collect();
    let mut position_in_kept = vec![0usize; count];
    for (position, &at) in kept.iter().enumerate() {
        position_in_kept[at] = position;
    }

    for members in sequences(line, &embedding, &kept) {
        let first = members[0];
        let last = *members.last().expect("sequences are not empty");
        let level = embedding[first];
        // The neighbours' levels within the paragraph, else its level.
        let neighbour = |at: usize, of: usize| {
            (line.paragraphs[at] == line.paragraphs[of]).then_some(embedding[at])
        };
        let previous = position_in_kept[first]
            .checked_sub(1)
            .map(|position| kept[position]);
        let before = previous
            .and_then(|at| neighbour(at, first))
            .unwrap_or(line.paragraph_levels[first]);
        // Across a paragraph separator the image lets the previous kept
        // character leak in. In a text without explicit formatting
        // characters, its own level's direction starts the number rules
        // (W2, W7). `across`, the direction of the higher of its level and
        // the sequence's, is sos outright when characters X9 removes open
        // the paragraph or its first character is supplementary (its lead
        // surrogate counting as removed); and nonspacing marks opening the
        // sequence take `across` when it agrees with sos, else turn neutral.
        let local = direction(level.max(before));
        let across = direction(level.max(previous.map_or(before, |at| embedding[at])));
        let after_removed = (first > 0 && line.paragraphs[first - 1] == line.paragraphs[first])
            || line.points[first] >= 0x1_0000;
        let number_sos = match previous {
            Some(at) if !line.explicit && line.paragraphs[at] != line.paragraphs[first] => {
                direction(embedding[at])
            }
            _ => local,
        };
        let sos = if after_removed { across } else { local };
        let mark_sos = if across == sos { across } else { Class::ON };
        // And its paired brackets (N0) take the previous paragraph's
        // direction for the embedding direction.
        let bracket_embedding = previous
            .filter(|&at| !line.explicit && line.paragraphs[at] != line.paragraphs[first])
            .map(|at| direction(line.paragraph_levels[at]));
        let after = if original[last].is_isolate_initiator() {
            line.paragraph_levels[last]
        } else {
            kept.get(position_in_kept[last] + 1)
                .and_then(|&at| neighbour(at, last))
                .unwrap_or(line.paragraph_levels[last])
        };
        resolve_sequence(
            &Sequence {
                members: &members,
                level,
                sos,
                number_sos,
                mark_sos,
                bracket_embedding,
                eos: direction(level.max(after)),
                original,
                points: line.points,
            },
            types,
            levels,
        );
    }
    finish(line, levels)
}

/// L1, then the levels of what X9 removed: each takes the level of the
/// next code point kept, or its paragraph's at the end.
fn finish(line: &Line<'_>, levels: &mut [u8]) -> Vec<u8> {
    let original = line.original;
    let count = original.len();
    // Separators, and whitespace and isolate controls before them or at the
    // end, take their paragraph's level; X9's removals are transparent.
    let mut trailing = true;
    for at in (0..count).rev() {
        match original[at] {
            Class::B | Class::S => {
                levels[at] = line.paragraph_levels[at];
                trailing = true;
            }
            Class::WS | Class::LRI | Class::RLI | Class::FSI | Class::PDI => {
                if trailing {
                    levels[at] = line.paragraph_levels[at];
                }
            }
            class if class.is_removed_by_x9() => {}
            _ => trailing = false,
        }
    }

    let mut resolved = vec![0u8; count];
    let mut next: Option<u8> = None;
    for at in (0..count).rev() {
        if original[at].is_removed_by_x9() {
            resolved[at] = next.unwrap_or(line.paragraph_levels[at]);
        } else {
            resolved[at] = levels[at];
            next = Some(levels[at]);
        }
    }
    resolved
}
