//! The parsed pattern the engine interprets.
//!
//! Every construct carries what the flags in force where it was written
//! made of it (case folding, `.`'s set, `^`/`$` modes, Unicode word
//! characters), so the engine never consults flags.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use super::super::charset::{CharSet, Fold};

/// A zero-width test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::regex) enum Anchor {
    /// `^` without `m`, and `\A`.
    TextStart,
    /// `^` under `m` (`unix_lines`: only `\n` ends a line).
    LineStart { unix_lines: bool },
    /// `$` without `m`, and `\Z`.
    TextEndBeforeTerminator { unix_lines: bool },
    /// `$` under `m`.
    LineEnd { unix_lines: bool },
    /// `\z`.
    TextEnd,
    /// `\G`.
    PreviousMatchEnd,
    /// `\b` (`negated`: `\B`); `unicode`: written under `U`.
    WordBoundary { negated: bool, unicode: bool },
    /// `\b{g}`.
    GraphemeBoundary,
}

/// How a repetition chooses its count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::regex) enum Greed {
    Greedy,
    Lazy,
    Possessive,
}

/// How a repetition iterates (spec §6.3, §6.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::regex) enum Iteration {
    /// The body has one way to match from a position: each iteration
    /// takes its first way, and backtracking only changes the count.
    FirstWay,
    /// The body has choices: earlier iterations are re-entered.
    Backtracking,
}

/// A quantified construct.
#[derive(Clone, Debug)]
pub(in crate::regex) struct Repeat {
    pub(in crate::regex) body: Node,
    pub(in crate::regex) minimum: u32,
    /// `u32::MAX` stands for unbounded (Java's 2³¹−1).
    pub(in crate::regex) maximum: u32,
    pub(in crate::regex) greed: Greed,
    /// Written as `{n}`, `{n,}` or `{n,m}` rather than `?`, `*` or `+`;
    /// a lookbehind measures the two differently (spec §6.6).
    pub(in crate::regex) counted: bool,
    /// The repeated construct is a parenthesised group (of any kind)
    /// rather than a single atom.
    pub(in crate::regex) group: bool,
    pub(in crate::regex) iteration: Iteration,
    /// The slot of the positions this loop has failed from, when Java
    /// remembers them (spec §6.4).
    pub(in crate::regex) memo: Option<usize>,
}

/// A lookbehind's compiled window (spec §6.6).
#[derive(Clone, Debug)]
pub(in crate::regex) struct Behind {
    pub(in crate::regex) body: Node,
    pub(in crate::regex) negated: bool,
    /// The body's minimum and maximum length, wrapped as Java's `int`s.
    pub(in crate::regex) minimum: i32,
    pub(in crate::regex) maximum: i32,
    /// Lengths count code points rather than units.
    pub(in crate::regex) by_code_point: bool,
}

/// One construct of the pattern.
#[derive(Clone, Debug)]
pub(in crate::regex) enum Node {
    /// Matches the empty string.
    Empty,
    /// A run of literal code points.
    Text {
        points: Vec<u32>,
        fold: Fold,
        /// Compared code point by code point (the run holds a
        /// supplementary or surrogate literal), else unit by unit.
        by_code_point: bool,
    },
    /// One character from a set.
    Char {
        set: CharSet,
        /// Reads a whole code point (else one unit).
        wide: bool,
        /// Written under `(?c)` (spec §6.8).
        canonical: bool,
    },
    /// `\R`.
    LineBreak,
    /// `\X`.
    Cluster,
    Anchor(Anchor),
    /// `\n` or `\k<name>`: the group number and how it compares.
    BackReference {
        group: usize,
        fold: Fold,
    },
    /// A capturing group.
    Capture {
        group: usize,
        body: Box<Node>,
    },
    Sequence(Vec<Node>),
    Alternation(Vec<Node>),
    Repeat(Box<Repeat>),
    LookAhead {
        body: Box<Node>,
        negated: bool,
    },
    LookBehind(Box<Behind>),
    Atomic(Box<Node>),
}
