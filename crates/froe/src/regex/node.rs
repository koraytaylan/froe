//! The compiled node graph — `docs/analysis/java-regex.md` §4 and §5.
//!
//! The engine keeps the JDK matcher's node kinds and their links, because
//! the attempt order they encode is observable (§10): every node has a
//! `next` continuation, and composite nodes point at sub-graphs (an atom,
//! a body, a condition) that end in a terminal of their own. Nodes live in
//! one arena and refer to each other by index.

use super::predicate::Predicate;

/// The index of a node in [`Program::nodes`].
pub(super) type NodeId = usize;

/// The plain accept terminal: the default continuation of every node built
/// standalone (an atom, a lookahead body, …). It records `last`.
pub(super) const ACCEPT: NodeId = 0;
/// `LastNode`, the end of the whole expression: under `matches()` it
/// accepts only at the end of the input.
pub(super) const LAST: NodeId = 1;
/// The terminal of a lookbehind body: accepts only at the lookbehind's own
/// position.
pub(super) const LOOKBEHIND_END: NodeId = 2;

/// How a quantifier backtracks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Greedy,
    Lazy,
    Possessive,
    /// `(?>X)`: matched once, never re-entered.
    Independent,
}

/// Whether a node reads one UTF-16 unit or one code point at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reading {
    Unit,
    CodePoint,
}

/// How a slice compares (§6.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SliceCase {
    Exact,
    /// The buffer is ASCII-lower-cased; input is compared as is and lowered.
    Ascii,
    /// The buffer holds `toLowerCase(toUpperCase(c))`; so is the input.
    Unicode,
}

/// How a back-reference compares (§5.7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReferenceCase {
    Exact,
    Ascii,
    Unicode,
}

/// Which line terminators `^` and `$` recognise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Lines {
    /// `\n`, `\r`, U+0085, U+2028, U+2029, and `\r\n` as one.
    Any,
    /// `\n` only (`UNIX_LINES`).
    Unix,
}

/// Whether an assertion holds where its condition does, or where it does
/// not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Polarity {
    Positive,
    Negative,
}

/// A node's behaviour; its continuation is [`Node::next`].
#[derive(Clone, Debug)]
pub(super) enum Kind {
    Accept,
    Last,
    LookbehindEnd,
    /// `find()`'s scan (§5.1), stepping by unit or by code point.
    Start {
        minimum_length: i32,
        reading: Reading,
    },
    Begin,
    End,
    Caret {
        lines: Lines,
    },
    Dollar {
        lines: Lines,
        multiline: bool,
    },
    LastMatch,
    LineEnding,
    /// `\b` (`Positive`) or `\B` (`Negative`).
    Bound {
        polarity: Polarity,
        unicode_word: bool,
    },
    GraphemeBound,
    Grapheme,
    Property {
        predicate: Predicate,
        reading: Reading,
    },
    /// A class or property under `CANON_EQ` (§5.8).
    CanonicalProperty {
        predicate: Predicate,
    },
    /// `CharPropertyGreedy`: `*`, `+`, `{n,}` on one character.
    GreedyProperty {
        predicate: Predicate,
        minimum: i32,
        reading: Reading,
    },
    Slice {
        text: Vec<u32>,
        case: SliceCase,
        reading: Reading,
    },
    BackReference {
        group: usize,
        case: ReferenceCase,
    },
    GroupHead {
        local: usize,
    },
    /// The end of a group; `slot` is twice the group number (0 for a
    /// non-capturing group, which harmlessly records group 0).
    GroupTail {
        local: usize,
        slot: usize,
    },
    /// Alternatives in order; `None` continues with what follows directly.
    Branch {
        alternatives: Vec<Option<NodeId>>,
        join: NodeId,
    },
    BranchJoin,
    /// `Ques`.
    Optional {
        atom: NodeId,
        mode: Mode,
    },
    /// `Curly`.
    Repeat {
        atom: NodeId,
        minimum: i32,
        maximum: i32,
        mode: Mode,
    },
    /// `GroupCurly`: a quantified deterministic group.
    GroupRepeat {
        atom: NodeId,
        minimum: i32,
        maximum: i32,
        mode: Mode,
        local: usize,
        slot: usize,
        capture: bool,
    },
    /// `Prolog`: the entry of a [`Kind::Loop`].
    LoopEntry {
        loop_node: NodeId,
    },
    /// `Loop` (greedy) or `LazyLoop`: a quantified non-deterministic group.
    Loop {
        body: NodeId,
        count_local: usize,
        begin_local: usize,
        minimum: i32,
        maximum: i32,
        memo: Option<usize>,
        mode: Mode,
    },
    Lookahead {
        condition: NodeId,
        polarity: Polarity,
    },
    Lookbehind {
        condition: NodeId,
        minimum: i32,
        maximum: i32,
        polarity: Polarity,
        reading: Reading,
    },
}

/// A node: its behaviour and its continuation.
#[derive(Clone, Debug)]
pub(super) struct Node {
    pub(super) kind: Kind,
    pub(super) next: NodeId,
}

/// A compiled pattern's graph and the sizes of the matcher state it needs.
#[derive(Clone, Debug)]
pub(super) struct Program {
    pub(super) nodes: Vec<Node>,
    /// `matchRoot`: the expression, ending in [`LAST`].
    pub(super) match_root: NodeId,
    /// `root`: what `find()` runs.
    pub(super) find_root: NodeId,
    /// `capturingGroupCount`: groups plus one.
    pub(super) group_count: usize,
    /// `localCount`.
    pub(super) local_count: usize,
    /// The loops given a memo slot (§5.4).
    pub(super) memo_count: usize,
    /// The named groups, in order of definition, with their numbers.
    pub(super) named_groups: Vec<(String, usize)>,
}

impl Program {
    /// The arena with its three shared terminals in place.
    pub(super) fn terminals() -> Vec<Node> {
        [Kind::Accept, Kind::Last, Kind::LookbehindEnd]
            .into_iter()
            .map(|kind| Node { kind, next: ACCEPT })
            .collect()
    }
}
