//! `study`: minimum length, maximum length and determinism of a node chain
//! — `docs/analysis/java-regex.md` §4.3.
//!
//! The arithmetic is signed 32-bit with wrap-around, as Java's is, because
//! the wrapped maxima decide which lookbehinds compile and which ever match
//! (`(?<=ab+)c` works, `(?<=a+b+)c` never matches). The JDK recurses once
//! per node along the chain, so the walk is bounded like matching is (§9).

use super::node::{Kind, Mode, NodeId};
use super::parser::MAX_REPETITIONS;
use super::{Limit, Limits, RegexError};

/// The JDK's `TreeInfo`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TreeInfo {
    pub(super) minimum: i32,
    pub(super) maximum: i32,
    pub(super) maximum_valid: bool,
    pub(super) deterministic: bool,
}

impl TreeInfo {
    const FRESH: TreeInfo = TreeInfo {
        minimum: 0,
        maximum: 0,
        maximum_valid: true,
        deterministic: true,
    };
}

/// Studies the chain from `node` from a fresh state.
pub(super) fn study(
    nodes: &[super::node::Node],
    node: NodeId,
    limits: Limits,
) -> Result<TreeInfo, RegexError> {
    let mut info = TreeInfo::FRESH;
    Walk {
        nodes,
        depth: 0,
        limits,
    }
    .study(node, &mut info)?;
    Ok(info)
}

/// The minimum length `Start` scans with.
pub(super) fn minimum_length(
    nodes: &[super::node::Node],
    node: NodeId,
    limits: Limits,
) -> Result<i32, RegexError> {
    study(nodes, node, limits).map(|info| info.minimum)
}

/// Whether a group (from its head) is deterministic: what `study` returns.
pub(super) fn is_deterministic(
    nodes: &[super::node::Node],
    head: NodeId,
    limits: Limits,
) -> Result<bool, RegexError> {
    let mut info = TreeInfo::FRESH;
    Walk {
        nodes,
        depth: 0,
        limits,
    }
    .study(head, &mut info)
}

/// A walk over the graph, counting its recursion as the JDK's stack.
struct Walk<'a> {
    nodes: &'a [super::node::Node],
    depth: usize,
    limits: Limits,
}

impl Walk<'_> {
    fn study(&mut self, node: NodeId, info: &mut TreeInfo) -> Result<bool, RegexError> {
        self.depth += 1;
        if self.depth > self.limits.depth {
            return Err(RegexError::TooComplex(Limit::Depth));
        }
        let result = self.study_node(node, info);
        self.depth -= 1;
        result
    }

    fn study_node(&mut self, node: NodeId, info: &mut TreeInfo) -> Result<bool, RegexError> {
        let next = self.nodes[node].next;
        match &self.nodes[node].kind {
            Kind::Accept | Kind::Last | Kind::LookbehindEnd | Kind::BranchJoin => {
                Ok(info.deterministic)
            }
            Kind::Start { .. } => {
                self.study(next, info)?;
                info.maximum_valid = false;
                info.deterministic = false;
                Ok(false)
            }
            Kind::Property { .. } => {
                info.minimum = info.minimum.wrapping_add(1);
                info.maximum = info.maximum.wrapping_add(1);
                self.study(next, info)
            }
            Kind::Slice { text, .. } => {
                let length = text.len() as i32;
                info.minimum = info.minimum.wrapping_add(length);
                info.maximum = info.maximum.wrapping_add(length);
                self.study(next, info)
            }
            Kind::LineEnding => {
                info.minimum = info.minimum.wrapping_add(1);
                info.maximum = info.maximum.wrapping_add(2);
                self.study(next, info)
            }
            Kind::Grapheme | Kind::CanonicalProperty { .. } => {
                info.minimum = info.minimum.wrapping_add(1);
                info.deterministic = false;
                self.study(next, info)
            }
            Kind::GreedyProperty { minimum, .. } => {
                info.minimum = info.minimum.wrapping_add(*minimum);
                if info.maximum_valid {
                    info.maximum = info.maximum.wrapping_add(MAX_REPETITIONS);
                }
                info.deterministic = false;
                self.study(next, info)
            }
            Kind::BackReference { .. } => {
                info.maximum_valid = false;
                self.study(next, info)
            }
            Kind::Optional { atom, mode } => {
                let minimum = info.minimum;
                self.study(*atom, info)?;
                if *mode != Mode::Independent {
                    info.minimum = minimum;
                    info.deterministic = false;
                }
                self.study(next, info)
            }
            Kind::Repeat {
                atom,
                minimum,
                maximum,
                ..
            }
            | Kind::GroupRepeat {
                atom,
                minimum,
                maximum,
                ..
            } => {
                self.study_repetition(*atom, (*minimum, *maximum), info)?;
                self.study(next, info)
            }
            Kind::Branch { alternatives, join } => self.study_branch(alternatives, *join, info),
            Kind::LoopEntry { loop_node } => self.study(*loop_node, info),
            Kind::Loop { .. } => {
                info.maximum_valid = false;
                info.deterministic = false;
                Ok(false)
            }
            Kind::Begin
            | Kind::End
            | Kind::Caret { .. }
            | Kind::Dollar { .. }
            | Kind::LastMatch
            | Kind::Bound { .. }
            | Kind::GraphemeBound
            | Kind::GroupHead { .. }
            | Kind::GroupTail { .. }
            | Kind::Lookahead { .. }
            | Kind::Lookbehind { .. } => self.study(next, info),
        }
    }

    /// `Curly` and `GroupCurly`: the atom from a fresh state, scaled.
    fn study_repetition(
        &mut self,
        atom: NodeId,
        (minimum, maximum): (i32, i32),
        info: &mut TreeInfo,
    ) -> Result<(), RegexError> {
        let saved = *info;
        *info = TreeInfo::FRESH;
        self.study(atom, info)?;
        let scaled_minimum = info
            .minimum
            .wrapping_mul(minimum)
            .wrapping_add(saved.minimum);
        // Java's "arbitrary large number" for an overflowing minimum.
        info.minimum = if scaled_minimum < saved.minimum {
            0x0FFF_FFFF
        } else {
            scaled_minimum
        };
        if saved.maximum_valid && info.maximum_valid {
            info.maximum = info
                .maximum
                .wrapping_mul(maximum)
                .wrapping_add(saved.maximum);
            if info.maximum < saved.maximum {
                info.maximum_valid = false;
            }
        } else {
            info.maximum_valid = false;
        }
        info.deterministic = info.deterministic && minimum == maximum && saved.deterministic;
        Ok(())
    }

    /// `Branch`: each alternative fresh, then what follows the join.
    fn study_branch(
        &mut self,
        alternatives: &[Option<NodeId>],
        join: NodeId,
        info: &mut TreeInfo,
    ) -> Result<bool, RegexError> {
        let mut minimum = info.minimum;
        let mut maximum = info.maximum;
        let mut maximum_valid = info.maximum_valid;
        let mut shortest = i32::MAX;
        let mut longest = -1;
        for alternative in alternatives {
            *info = TreeInfo::FRESH;
            if let Some(alternative) = alternative {
                self.study(*alternative, info)?;
            }
            shortest = shortest.min(info.minimum);
            longest = longest.max(info.maximum);
            maximum_valid &= info.maximum_valid;
        }
        minimum = minimum.wrapping_add(shortest);
        maximum = maximum.wrapping_add(longest);
        *info = TreeInfo::FRESH;
        self.study(self.nodes[join].next, info)?;
        info.minimum = info.minimum.wrapping_add(minimum);
        info.maximum = info.maximum.wrapping_add(maximum);
        info.maximum_valid &= maximum_valid;
        info.deterministic = false;
        Ok(false)
    }
}
