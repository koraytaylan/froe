//! What the engine needs to know about the parsed pattern beyond its
//! shape: which repetitions iterate by first ways (spec §6.3), a
//! lookbehind's window (spec §6.6), which repetitions remember failed
//! positions (spec §6.4), and how `find()` steps (spec §5.3).
//!
//! Written clean-room; no JDK or prior-port source consulted.

use super::super::charset::Fold;
use super::Program;
use super::parser::Parsed;
use super::tree::{Anchor, Greed, Iteration, Node, Repeat};

/// Whether `node` has a single way to match from any position: a
/// repetition of it then iterates by first ways (spec §6.3).
pub(super) fn has_single_path(node: &Node) -> bool {
    match node {
        Node::Empty
        | Node::Text { .. }
        | Node::LineBreak
        | Node::Anchor(_)
        | Node::BackReference { .. }
        | Node::LookAhead { .. }
        | Node::LookBehind(_) => true,
        Node::Char { canonical, .. } => !canonical,
        Node::Cluster | Node::Alternation(_) => false,
        Node::Capture { body, .. } | Node::Atomic(body) => has_single_path(body),
        Node::Sequence(items) => items.iter().all(has_single_path),
        Node::Repeat(repeat) => repeat.minimum == repeat.maximum && has_single_path(&repeat.body),
    }
}

/// How a repetition of `body` iterates.
pub(super) fn iteration_of(body: &Node) -> Iteration {
    if has_single_path(body) {
        Iteration::FirstWay
    } else {
        Iteration::Backtracking
    }
}

/// Java's `int` for an unbounded maximum.
const UNBOUNDED: i32 = i32::MAX;

/// A lookbehind body's length so far, as Java's `int`s.
#[derive(Clone, Copy, Default)]
struct Window {
    minimum: i32,
    maximum: i32,
    /// The maximum where the last alternation or optional group ended:
    /// what follows one is measured afresh and added on, so a counted
    /// repetition checks only its part since then.
    mark: i32,
}

impl Window {
    /// Adds a part's lengths the way plain constructs do: wrapping.
    fn wrapping_add(&mut self, minimum: i32, maximum: i32) {
        self.minimum = self.minimum.wrapping_add(minimum);
        self.maximum = self.maximum.wrapping_add(maximum);
    }
}

/// The minimum and maximum length of a lookbehind body, in Java's
/// wrapping `int` arithmetic, or `None` when it has no obvious maximum
/// (spec §6.6; probe family `look-c`). Plain constructs and `?`, `*`, `+`
/// on a single atom add with wrap-around; a counted repetition is measured
/// on its own and added with an overflow check; `*` and `+` on a group,
/// a counted repetition of a group with choices, and back-references have
/// no obvious maximum.
pub(super) fn lookbehind_window(node: &Node) -> Option<(i32, i32)> {
    let mut window = Window::default();
    add_window(&mut window, node)?;
    Some((window.minimum, window.maximum))
}

fn fresh_window(node: &Node) -> Option<Window> {
    let mut window = Window::default();
    add_window(&mut window, node)?;
    Some(window)
}

fn add_window(window: &mut Window, node: &Node) -> Option<()> {
    match node {
        Node::Empty | Node::Anchor(_) | Node::LookAhead { .. } | Node::LookBehind(_) => {}
        // Under `(?c)` a class or property measures as `\X` does: at least
        // one and at most none, so no start is tried (probe families
        // `fu-canon` and `lbg`: `(?<!a()*+\X)` never sets group 1).
        Node::Cluster
        | Node::Char {
            canonical: true, ..
        } => window.wrapping_add(1, 0),
        Node::Text { points, .. } => {
            let length = points.len() as i32;
            window.wrapping_add(length, length);
        }
        Node::Char { .. } => window.wrapping_add(1, 1),
        Node::LineBreak => window.wrapping_add(1, 2),
        Node::BackReference { .. } => return None,
        Node::Capture { body, .. } => add_window(window, body)?,
        Node::Atomic(body) => {
            // Measured in line, but a choice inside does not reach past it.
            let mark = window.mark;
            add_window(window, body)?;
            window.mark = mark;
        }
        Node::Sequence(items) => {
            for item in items {
                add_window(window, item)?;
            }
        }
        Node::Alternation(branches) => {
            let mut range: Option<Window> = None;
            for branch in branches {
                let part = fresh_window(branch)?;
                range = Some(match range {
                    None => part,
                    Some(range) => Window {
                        minimum: range.minimum.min(part.minimum),
                        maximum: range.maximum.max(part.maximum),
                        mark: 0,
                    },
                });
            }
            let mut range = range.unwrap_or_default();
            // The widest branch is found from -1 up: branches that all
            // wrapped below 0 leave a maximum of -1 (probe families `lbm`:
            // `(?<=a*?}|A*b)` never matches, `(?<=a*?})` matches after `}`;
            // `lbw3`: `(?<=(?>b+a|xy+){1}+)` has no obvious maximum, but
            // `(?<=(?:(?>b+a|xy+)B){1}+)` and `(?<=(?:AA)++)`, with `A`
            // that alternation, do).
            range.maximum = range.maximum.max(-1);
            window.wrapping_add(range.minimum, range.maximum);
            window.mark = window.maximum;
        }
        Node::Repeat(repeat) => add_repeat_window(window, repeat)?,
    }
    Some(())
}

fn count(bound: u32) -> i32 {
    if bound == u32::MAX {
        UNBOUNDED
    } else {
        bound as i32
    }
}

fn add_repeat_window(window: &mut Window, repeat: &Repeat) -> Option<()> {
    // `{0,1}` measures as `?` does (probe family `lbo`: `(?<=(?:c|d){0,1})`
    // compiles, `(?<=(?:c|d){0,2})` does not).
    let optional = !repeat.counted || repeat.minimum == 0;
    if repeat.maximum == 1 && optional {
        if repeat.greed == Greed::Possessive || matches!(repeat.body, Node::Atomic(_)) {
            // `?+`, and `?` on an atomic group, measure the body in line, as
            // a plain group would (probe family `lbo`: `(?<=a(?>c*?)?)` has
            // no obvious maximum, `(?<=a*(?>a)?)` and `(?<=a(?:c*?)?)` do).
            let (minimum, mark) = (window.minimum, window.mark);
            add_window(window, &repeat.body)?;
            window.minimum = minimum;
            window.mark = mark;
        } else {
            // `?` and `??` measure their body on its own.
            let body = fresh_window(&repeat.body)?;
            let plain_group = repeat.group
                && !matches!(
                    repeat.body,
                    Node::Atomic(_) | Node::LookAhead { .. } | Node::LookBehind(_)
                );
            if plain_group {
                // An optional plain group is a choice, like an alternation
                // with an empty branch: its widest branch is found from 0
                // up (probe family `lbw`: `(?<=(?:}0*)?a?+)` matches at 0).
                window.wrapping_add(0, body.maximum.max(0));
                window.mark = window.maximum;
            } else {
                window.wrapping_add(0, body.maximum);
            }
        }
        return Some(());
    }
    // Every other repetition measures its body on its own; the body is
    // measured even when repeated `{0}` times (a back-reference in it
    // still has no obvious maximum).
    let body = fresh_window(&repeat.body)?;
    let single_atom = !repeat.group && matches!(repeat.body, Node::Char { .. } | Node::Text { .. });
    if single_atom && repeat.greed == Greed::Greedy && repeat.maximum == u32::MAX {
        // `*`, `+` or `{n,}` on one character adds with wrap-around.
        window.wrapping_add(
            body.minimum.wrapping_mul(count(repeat.minimum)),
            body.maximum.wrapping_mul(count(repeat.maximum)),
        );
        return Some(());
    }
    let atomic = matches!(repeat.body, Node::Atomic(_));
    if repeat.group && repeat.greed != Greed::Possessive && !atomic && !is_fixed(&repeat.body) {
        // A group with choices repeated greedily or lazily; an atomic group
        // repeated itself has one shape, one nested deeper does not (probe
        // family `lbn`: `(?<=(?>a|bc){2})` compiles, `(?<=((?>a|bc)){2})`
        // does not).
        return None;
    }
    // The rest multiply and add in wrapping `int`s, and have no obvious
    // maximum when the sum comes out below what preceded them.
    let before = window.maximum.wrapping_sub(window.mark);
    window.wrapping_add(
        body.minimum.wrapping_mul(count(repeat.minimum)),
        body.maximum.wrapping_mul(count(repeat.maximum)),
    );
    (window.maximum.wrapping_sub(window.mark) >= before).then_some(())
}

/// Whether a lookbehind measures `node` as having one fixed shape: no
/// alternation and no repetition with a range, outside atomic groups.
fn is_fixed(node: &Node) -> bool {
    match node {
        Node::Empty
        | Node::Text { .. }
        | Node::Char {
            canonical: false, ..
        }
        | Node::LineBreak
        | Node::Anchor(_)
        | Node::BackReference { .. }
        | Node::LookAhead { .. }
        | Node::LookBehind(_) => true,
        // `\X` and `(?c)` classes match a varying number of code points.
        Node::Char {
            canonical: true, ..
        }
        | Node::Cluster
        | Node::Alternation(_) => false,
        Node::Capture { body, .. } | Node::Atomic(body) => is_fixed(body),
        Node::Sequence(items) => items.iter().all(is_fixed),
        Node::Repeat(repeat) => repeat.minimum == repeat.maximum && is_fixed(&repeat.body),
    }
}

/// The compiled program: memo slots assigned, stepping decided.
pub(super) fn finish(source: &str, parsed: Parsed) -> Program {
    let mut root = parsed.root;
    let mut memo_slots = 0;
    // Both backreferences and `\b{g}` depend on state carried across branches
    // (captures and `grapheme_anchor`), so failed-position memos are invalid.
    if !parsed.has_backreference && !has_grapheme_boundary(&root) {
        assign_memo(&mut root, false, &mut memo_slots);
    }
    let steps_by_code_point = parsed.steps_by_code_point || has_unicode_literal(&root);
    let anchored_at_start = starts_with_text_start(&root);
    let minimum_length = minimum_length(&root).0;
    Program {
        source: source.to_owned(),
        root,
        group_count: parsed.group_count,
        names: parsed.names,
        steps_by_code_point,
        anchored_at_start,
        memo_slots,
        minimum_length,
    }
}

/// The length `find` takes as the fewest units a match spans, which no
/// start closer to the end than that is tried, and whether the measure
/// stopped short (probe family `mlx`). Java counts code points, so a
/// supplementary character counts 1 (`\u{1F600}\u{1F600}` counts 2), and
/// stops at a group with choices repeated greedily or lazily: it counts 0
/// and nothing after it in the same branch counts either (`zz(?:x?y)+zz`
/// counts 2, `(?:q|(?:x?y)+)zz` counts 2).
fn minimum_length(node: &Node) -> (usize, bool) {
    match node {
        Node::Text { points, .. } => (points.len(), false),
        Node::Char { .. } | Node::LineBreak | Node::Cluster => (1, false),
        Node::Capture { body, .. } => minimum_length(body),
        Node::Atomic(body) => (minimum_length(body).0, false),
        Node::Sequence(items) => {
            let mut total = 0usize;
            for item in items {
                let (length, stopped) = minimum_length(item);
                total = total.saturating_add(length);
                if stopped {
                    return (total, true);
                }
            }
            (total, false)
        }
        Node::Alternation(branches) => (
            branches
                .iter()
                .map(|branch| minimum_length(branch).0)
                .min()
                .unwrap_or(0),
            false,
        ),
        Node::Repeat(repeat) if is_loop(repeat) => (0, true),
        Node::Repeat(repeat) => (
            minimum_length(&repeat.body)
                .0
                .saturating_mul(repeat.minimum as usize),
            false,
        ),
        Node::Empty
        | Node::Anchor(_)
        | Node::BackReference { .. }
        | Node::LookAhead { .. }
        | Node::LookBehind(_) => (0, false),
    }
}

/// A group with choices repeated greedily or lazily (not `?`): Java runs
/// it as a loop over the group rather than a repetition of one shape.
fn is_loop(repeat: &Repeat) -> bool {
    repeat.group
        && !(repeat.minimum == 0 && repeat.maximum == 1)
        && repeat.greed != Greed::Possessive
        && !matches!(repeat.body, Node::Atomic(_))
        && !is_fixed(&repeat.body)
}

/// Gives each unbounded greedy repetition with choices that is not inside
/// another repetition or a lookbehind a memo slot.
fn assign_memo(node: &mut Node, nested: bool, slots: &mut usize) {
    match node {
        Node::Repeat(repeat) => {
            if !nested
                && repeat.iteration == Iteration::Backtracking
                && repeat.greed == Greed::Greedy
                && repeat.maximum == u32::MAX
            {
                repeat.memo = Some(*slots);
                *slots += 1;
            }
            assign_memo(&mut repeat.body, true, slots);
        }
        Node::LookBehind(behind) => assign_memo(&mut behind.body, true, slots),
        Node::Capture { body, .. } | Node::Atomic(body) | Node::LookAhead { body, .. } => {
            assign_memo(body, nested, slots);
        }
        Node::Sequence(items) | Node::Alternation(items) => {
            for item in items {
                assign_memo(item, nested, slots);
            }
        }
        _ => {}
    }
}

/// Whether a literal compares by code point or under Unicode case folding,
/// either of which makes `find()` step by code point.
fn has_unicode_literal(node: &Node) -> bool {
    match node {
        Node::Text {
            fold,
            by_code_point,
            ..
        } => *by_code_point || *fold == Fold::Unicode,
        Node::Capture { body, .. } | Node::Atomic(body) | Node::LookAhead { body, .. } => {
            has_unicode_literal(body)
        }
        Node::LookBehind(behind) => has_unicode_literal(&behind.body),
        Node::Repeat(repeat) => has_unicode_literal(&repeat.body),
        Node::Sequence(items) | Node::Alternation(items) => items.iter().any(has_unicode_literal),
        _ => false,
    }
}

fn starts_with_text_start(node: &Node) -> bool {
    match node {
        Node::Anchor(Anchor::TextStart) => true,
        Node::Sequence(items) => items.first().is_some_and(starts_with_text_start),
        _ => false,
    }
}

/// Whether `node` contains `\b{g}` (`Anchor::GraphemeBoundary`), which reads
/// mutable `carried.grapheme_anchor`.
fn has_grapheme_boundary(node: &Node) -> bool {
    match node {
        Node::Anchor(Anchor::GraphemeBoundary) => true,
        Node::Capture { body, .. } | Node::Atomic(body) | Node::LookAhead { body, .. } => {
            has_grapheme_boundary(body)
        }
        Node::LookBehind(behind) => has_grapheme_boundary(&behind.body),
        Node::Repeat(repeat) => has_grapheme_boundary(&repeat.body),
        Node::Sequence(items) | Node::Alternation(items) => items.iter().any(has_grapheme_boundary),
        Node::Empty
        | Node::Text { .. }
        | Node::Char { .. }
        | Node::LineBreak
        | Node::Cluster
        | Node::Anchor(_)
        | Node::BackReference { .. } => false,
    }
}
