//! Compiling a pattern: the parse text ([`source`]), the parser
//! ([`parser`], [`escapes`], [`classes`]) and the analyses the engine
//! needs ([`analysis`]).
//!
//! Written clean-room; no JDK or prior-port source consulted.

pub(super) mod analysis;
mod classes;
mod escapes;
mod parser;
mod source;
pub(super) mod tree;

use super::RegexError;
use super::charset::Fold;
use tree::Node;

/// froe's bound on nested groups and classes (spec §9): Java's parser
/// recurses per level and overflowed at about 1 871 in the image.
pub(super) const NESTING_LIMIT: usize = 100;

/// The inline flags (spec §3.5), as parse state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Flags(u8);

impl Flags {
    pub(super) const CASE_INSENSITIVE: u8 = 1;
    pub(super) const UNIX_LINES: u8 = 1 << 1;
    pub(super) const MULTILINE: u8 = 1 << 2;
    pub(super) const DOTALL: u8 = 1 << 3;
    pub(super) const UNICODE_CASE: u8 = 1 << 4;
    pub(super) const COMMENTS: u8 = 1 << 5;
    pub(super) const CANON_EQ: u8 = 1 << 6;
    pub(super) const UNICODE_CHARACTER_CLASS: u8 = 1 << 7;

    /// The bits a flag letter stands for (`U` sets Unicode case too).
    pub(super) fn bits_of(letter: u32) -> Option<u8> {
        Some(match char::from_u32(letter)? {
            'i' => Self::CASE_INSENSITIVE,
            'd' => Self::UNIX_LINES,
            'm' => Self::MULTILINE,
            's' => Self::DOTALL,
            'u' => Self::UNICODE_CASE,
            'x' => Self::COMMENTS,
            'c' => Self::CANON_EQ,
            'U' => Self::UNICODE_CHARACTER_CLASS | Self::UNICODE_CASE,
            _ => return None,
        })
    }

    pub(super) const fn has(self, bits: u8) -> bool {
        self.0 & bits != 0
    }

    pub(super) const fn with(self, bits: u8) -> Self {
        Self(self.0 | bits)
    }

    pub(super) const fn without(self, bits: u8) -> Self {
        Self(self.0 & !bits)
    }

    /// How a literal written under these flags compares.
    pub(super) const fn fold(self) -> Fold {
        if !self.has(Self::CASE_INSENSITIVE) {
            Fold::None
        } else if self.has(Self::UNICODE_CASE) {
            Fold::Unicode
        } else {
            Fold::Ascii
        }
    }
}

/// A compiled pattern.
#[derive(Debug)]
pub(in crate::regex) struct Program {
    pub(in crate::regex) source: String,
    pub(in crate::regex) root: Node,
    pub(in crate::regex) group_count: usize,
    /// Named groups and their numbers, in definition order.
    pub(in crate::regex) names: Vec<(String, usize)>,
    /// `find()` advances its start by a code point rather than a unit
    /// (spec §5.3).
    pub(in crate::regex) steps_by_code_point: bool,
    /// The pattern can only match at the start of the input (`^` without
    /// `m`, or `\A`, first).
    pub(in crate::regex) anchored_at_start: bool,
    /// How many repetitions remember the positions they failed from.
    pub(in crate::regex) memo_slots: usize,
    /// The fewest units any match spans: `find()` tries no start closer
    /// than this to the end.
    pub(in crate::regex) minimum_length: usize,
}

impl Program {
    /// The number of the group named `name`.
    pub(in crate::regex) fn group_named(&self, name: &str) -> Option<usize> {
        self.names
            .iter()
            .find(|(defined, _)| defined == name)
            .map(|&(_, group)| group)
    }
}

/// `Pattern.compile(source)`.
pub(super) fn compile(source: &str) -> Result<Program, RegexError> {
    let points: Vec<u32> = source.chars().map(u32::from).collect();
    let parsed = parser::Parser::new(source, &points).parse()?;
    Ok(analysis::finish(source, parsed))
}

/// `Pattern.compile` of a Java string that may hold lone surrogates; the
/// stored source text replaces them with U+FFFD.
pub(super) fn compile_utf16(source: &[u16]) -> Result<Program, RegexError> {
    let points: Vec<u32> = char::decode_utf16(source.iter().copied())
        .map(|decoded| decoded.map_or_else(|lone| u32::from(lone.unpaired_surrogate()), u32::from))
        .collect();
    let text = String::from_utf16_lossy(source);
    let parsed = parser::Parser::new(&text, &points).parse()?;
    Ok(analysis::finish(&text, parsed))
}
