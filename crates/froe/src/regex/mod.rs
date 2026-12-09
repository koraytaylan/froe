//! `java.util.regex` as Oak's consumers run it — the engine of
//! `docs/analysis/java-regex.md`.
//!
//! Oak evaluates JCR value constraints on `STRING` and `URI` properties and
//! the index patterns (`valuePattern`, `isRegexp` property names,
//! `valueRegex`) with `Pattern.compile(String)` and a fresh matcher's
//! `matches()` or `find()` (§1). A pattern evaluated differently from Java
//! is a commit Oak would refuse that froe writes, or a silently wrong
//! index, so this is not a regular-expression engine "with Java syntax":
//! it is a port of the JDK 21 matcher's node design, attempt order and
//! quirks, written from the specification (never from the JDK source),
//! over UTF-16 code units exactly as `java.lang.String` holds the input.
//!
//! Every outcome Java can produce is a distinct value here:
//!
//! * a verdict, `Ok(true)` or `Ok(false)`;
//! * [`RegexError::Syntax`], Java's `PatternSyntaxException`;
//! * [`RegexError::IndexOutOfBounds`], the unchecked exception Java throws
//!   from a few deterministic corners (`\b{g}` after a lookahead reached
//!   the end, §5.9);
//! * [`RegexError::TooComplex`], froe's refusal where Java's outcome
//!   depends on its thread's stack size (§9) or the work is unbounded in
//!   practice. Callers turn it into a refusal, never into a verdict.
//!
//! The Unicode data is Unicode 15.0 as JDK 21's `java.lang.Character`
//! answers it (§7), generated from the JVM by
//! `scripts/GenerateRegexTables.java`.

mod grapheme;
mod matcher;
mod node;
mod normalization;
mod parser;
mod predicate;
mod source;
mod study;
mod unicode;

#[cfg(test)]
mod tests;

use std::fmt;

/// A compiled pattern: `Pattern.compile(pattern)` with flags `0`.
#[derive(Clone, Debug)]
pub struct Pattern {
    source: String,
    program: node::Program,
}

impl Pattern {
    /// Compiles `pattern` as `Pattern.compile(String)` does.
    ///
    /// Inline flags (`(?idmsuxUc-idmsuxUc)`) are honoured; no others exist
    /// for Oak's call sites.
    pub fn compile(pattern: &str) -> Result<Self, RegexError> {
        Self::compile_within(pattern, Limits::DEFAULT)
    }

    fn compile_within(pattern: &str, limits: Limits) -> Result<Self, RegexError> {
        let program = parser::compile(pattern, limits)?;
        Ok(Self {
            source: pattern.to_owned(),
            program,
        })
    }

    /// The pattern text this was compiled from.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.source
    }

    /// `pattern.matcher(input).matches()`: whether the whole input matches.
    pub fn matches(&self, input: &str) -> Result<bool, RegexError> {
        self.run(input, matcher::Operation::Matches, Limits::DEFAULT)
    }

    /// `pattern.matcher(input).find()` on a fresh matcher: whether a match
    /// starts anywhere in the input.
    pub fn find(&self, input: &str) -> Result<bool, RegexError> {
        self.run(input, matcher::Operation::Find, Limits::DEFAULT)
    }

    fn run(
        &self,
        input: &str,
        operation: matcher::Operation,
        limits: Limits,
    ) -> Result<bool, RegexError> {
        let units: Vec<u16> = input.encode_utf16().collect();
        matcher::run(&self.program, &units, operation, limits)
    }
}

/// Why a pattern did not compile, or a match did not produce a verdict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegexError {
    /// Java's `PatternSyntaxException`: the pattern is invalid. Boxed so
    /// the matcher's results stay two words: they live in every frame of
    /// its recursion.
    Syntax(Box<PatternSyntaxError>),
    /// Java throws an unchecked `IndexOutOfBoundsException` (for example
    /// `a(?=b)\b{g}b` on `"ab"`, §5.9): in Oak the commit fails.
    IndexOutOfBounds,
    /// froe refuses: past this bound Java's outcome depends on its stack
    /// size, or the work is beyond what froe will spend (§9).
    TooComplex(Limit),
}

impl fmt::Display for RegexError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syntax(error) => error.fmt(formatter),
            Self::IndexOutOfBounds => formatter
                .write_str("Java throws IndexOutOfBoundsException for this pattern and input"),
            Self::TooComplex(limit) => write!(
                formatter,
                "the regular expression exceeds froe's {limit} bound, past which Java's outcome depends on its stack size or the work is unbounded"
            ),
        }
    }
}

impl std::error::Error for RegexError {}

/// Java's `PatternSyntaxException`: its description, the pattern, and the
/// approximate index of the error (in code points after `\Q…\E` removal,
/// `-1` when unknown). Oak reads neither the message nor the index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatternSyntaxError {
    description: String,
    pattern: String,
    index: i64,
}

impl PatternSyntaxError {
    /// Java's description of the error.
    #[must_use]
    pub fn description(&self) -> &str {
        &self.description
    }

    /// The pattern that failed to compile.
    #[must_use]
    pub fn pattern(&self) -> &str {
        &self.pattern
    }

    /// Java's index of the error.
    #[must_use]
    pub fn index(&self) -> i64 {
        self.index
    }
}

impl fmt::Display for PatternSyntaxError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} near index {}: {}",
            self.description, self.index, self.pattern
        )
    }
}

/// The bound a [`RegexError::TooComplex`] refusal hit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    /// More than [`Limit::MAX_NESTING`] groups or classes nested in the
    /// pattern.
    Nesting,
    /// More than [`Limit::MAX_DEPTH`] active node calls — the JDK's
    /// recursion, one stack frame per node on the current path (matching,
    /// or `study` at compile time).
    Depth,
    /// More than [`Limit::MAX_STEPS`] units of work in one call: a node
    /// call, or one input position a node examines without a call.
    Steps,
    /// An input longer than a Java `String` can be.
    Length,
}

impl Limit {
    /// The nesting bound. The JDK's compile-time recursion overflowed at
    /// about 1 871 nested groups on a local JVM (§9), and the pinned image's
    /// JVM overflows matching up to six times sooner than that JVM does.
    pub const MAX_NESTING: usize = 100;
    /// The depth bound, in node calls on the active path. The pinned
    /// image's JVM overflowed at about 7 000 such frames (`(?:a*b)*c?` on
    /// 2 810 characters, §9) from a shallow caller; Oak's commit stack sits
    /// beneath the matcher, so the bound keeps a wide margin.
    pub const MAX_DEPTH: usize = 1_000;
    /// The work bound per `matches()` or `find()` call: ten thousand
    /// million node calls or scanned positions. froe's release build runs
    /// about 190 million a second, a local JDK 21 the same work about 3.4
    /// times faster: `.*a.*a.*a.*b` against 500 `a`s took froe 28.6 s and
    /// that JVM 8.4 s, and against 600 `a`s froe refuses after 54 s where
    /// the JVM answers in 17 s. A pattern froe refuses keeps the JDK
    /// matching one value for some 15 s or more, past what an Oak save
    /// plausibly completes (`java-regex.md` §9).
    pub const MAX_STEPS: u64 = 10_000_000_000;
}

impl fmt::Display for Limit {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Nesting => "nesting",
            Self::Depth => "recursion-depth",
            Self::Steps => "work",
            Self::Length => "input-length",
        })
    }
}

/// The bounds one compilation or match runs under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Limits {
    nesting: usize,
    depth: usize,
    steps: u64,
}

impl Limits {
    const DEFAULT: Limits = Limits {
        nesting: Limit::MAX_NESTING,
        depth: Limit::MAX_DEPTH,
        steps: Limit::MAX_STEPS,
    };
}
