//! `Pattern.compile`: from pattern text to the node graph —
//! `docs/analysis/java-regex.md` §2 and §3.
//!
//! The parser is a recursive descent over the pattern's code points that
//! keeps the JDK's cursor discipline, because which primitive reads a code
//! point decides what `COMMENTS` mode skips (§2.1), and where a construct
//! gives code points back decides what a quantifier applies to (§3.3).
//! Flags are parse state: every node captures the flags in force when it
//! was built.

mod class;
mod escape;
mod group;
mod property;

pub(super) use group::MAX_REPETITIONS;

use super::node::{ACCEPT, Kind, LAST, Lines, NodeId, Program, Reading, SliceCase};
use super::predicate::{Named, Predicate, ascii_lower, ascii_upper};
use super::source::remove_quoting;
use super::study;
use super::unicode::{to_lower_case, to_upper_case};
use super::{Limit, Limits, OutOfBounds, PatternSyntaxError, RegexError};

/// The inline flags of §3.7, with Java's bit values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Flags(u32);

impl Flags {
    pub(super) const UNIX_LINES: Flags = Flags(0x01);
    pub(super) const CASE_INSENSITIVE: Flags = Flags(0x02);
    pub(super) const COMMENTS: Flags = Flags(0x04);
    pub(super) const MULTILINE: Flags = Flags(0x08);
    pub(super) const DOTALL: Flags = Flags(0x20);
    pub(super) const UNICODE_CASE: Flags = Flags(0x40);
    pub(super) const CANON_EQ: Flags = Flags(0x80);
    pub(super) const UNICODE_CHARACTER_CLASS: Flags = Flags(0x100);

    /// Whether every flag of `flag` is set.
    pub(super) fn has(self, flag: Flags) -> bool {
        self.0 & flag.0 == flag.0
    }

    fn insert(&mut self, flag: Flags) {
        self.0 |= flag.0;
    }

    fn remove(&mut self, flag: Flags) {
        self.0 &= !flag.0;
    }
}

/// Whether a code point is "supplementary" in Java's parser sense: above
/// the BMP, or a surrogate value.
pub(super) fn is_supplementary(point: u32) -> bool {
    point >= 0x1_0000 || (0xD800..=0xDFFF).contains(&point)
}

/// The code point of an ASCII character, for comparisons with the cursor.
const fn ascii(character: char) -> u32 {
    character as u32
}

/// Compiles `pattern` with flags `0`, as every Oak call site does (§1).
pub(super) fn compile(pattern: &str, limits: Limits) -> Result<Program, RegexError> {
    if pattern.is_empty() {
        // No parsing at all: `matches()` accepts only the empty input and
        // `find()` succeeds at position 0 (§2, step 1).
        let mut nodes = Program::terminals();
        nodes.push(super::node::Node {
            kind: Kind::Start {
                minimum_length: 0,
                reading: Reading::Unit,
            },
            next: LAST,
        });
        let find_root = nodes.len() - 1;
        return Ok(Program {
            nodes,
            match_root: LAST,
            find_root,
            group_count: 1,
            local_count: 0,
            memo_count: 0,
            named_groups: Vec::new(),
        });
    }
    let points: Vec<u32> = pattern.chars().map(u32::from).collect();
    let has_supplementary = points.iter().any(|&point| is_supplementary(point));
    let mut text = remove_quoting(points);
    let length = text.len();
    text.extend([0, 0]);
    let parser = Parser {
        pattern,
        text,
        length,
        cursor: 0,
        flags: Flags::default(),
        nodes: Program::terminals(),
        capturing_groups: 1,
        local_count: 0,
        named_groups: Vec::new(),
        top_closures: Vec::new(),
        has_back_reference: false,
        has_supplementary,
        nesting: 0,
        limits,
    };
    parser.parse()
}

/// The parser's state: the JDK's `temp`, `cursor`, `flags0` and the
/// bookkeeping `Pattern` keeps while compiling.
struct Parser<'a> {
    pattern: &'a str,
    /// The code points, followed by two zero sentinels.
    text: Vec<u32>,
    /// The number of code points before the sentinels.
    length: usize,
    cursor: usize,
    flags: Flags,
    nodes: Vec<super::node::Node>,
    /// `capturingGroupCount`: the groups opened so far, plus one.
    capturing_groups: usize,
    local_count: usize,
    named_groups: Vec<(String, usize)>,
    /// Greedy unbounded loops not inside a quantified group or lookbehind.
    top_closures: Vec<NodeId>,
    has_back_reference: bool,
    has_supplementary: bool,
    /// Nested groups and classes being parsed.
    nesting: usize,
    limits: Limits,
}

/// What an escape sequence produced (the JDK returns a code point, or −1
/// with the node or predicate left in a field).
enum Escaped {
    /// A literal code point.
    Point(u32),
    /// A node (outside a class, when asked to create one).
    Node(NodeId),
    /// A predicate (inside a class, when asked to create one).
    Predicate(Predicate),
    /// A non-literal escape seen without creating anything.
    Meta,
}

impl Parser<'_> {
    /// Parses the whole pattern and fixes the roots (§3.10).
    fn parse(mut self) -> Result<Program, RegexError> {
        let match_root = self.expression(LAST)?;
        if self.cursor != self.length {
            if self.peek()? == ascii(')') {
                return Err(self.error("Unmatched closing ')'"));
            }
            if self.cursor == self.length + 1 && self.text[self.length - 1] == ascii('\\') {
                return Err(self.error("Unescaped trailing backslash"));
            }
            return Err(self.error("Unexpected internal error"));
        }
        let find_root = if matches!(self.nodes[match_root].kind, Kind::Begin) {
            match_root
        } else {
            let minimum_length = study::minimum_length(&self.nodes, match_root, self.limits)?;
            let reading = if self.has_supplementary {
                Reading::CodePoint
            } else {
                Reading::Unit
            };
            self.add_linked(
                Kind::Start {
                    minimum_length,
                    reading,
                },
                match_root,
            )
        };
        let mut memo_count = 0;
        if !self.has_back_reference {
            for &loop_node in &self.top_closures {
                if let Kind::Loop { memo, .. } = &mut self.nodes[loop_node].kind {
                    *memo = Some(memo_count);
                    memo_count += 1;
                }
            }
        }
        Ok(Program {
            nodes: self.nodes,
            match_root,
            find_root,
            group_count: self.capturing_groups,
            local_count: self.local_count,
            memo_count,
            named_groups: self.named_groups,
        })
    }

    // ------------------------------------------------------------------
    // Errors and nodes

    /// A `PatternSyntaxException` at Java's index, `cursor - 1`.
    fn error(&self, description: impl Into<String>) -> RegexError {
        RegexError::Syntax(Box::new(PatternSyntaxError {
            description: description.into(),
            pattern: self.pattern.to_owned(),
            index: self.cursor as i64 - 1,
        }))
    }

    /// Enters a nested group or class, refusing beyond the bound (§9).
    fn enter(&mut self) -> Result<(), RegexError> {
        self.nesting += 1;
        if self.nesting > self.limits.nesting {
            return Err(RegexError::TooComplex(Limit::Nesting));
        }
        Ok(())
    }

    fn leave(&mut self) {
        self.nesting -= 1;
    }

    /// Adds a node continuing with the plain accept terminal.
    fn add(&mut self, kind: Kind) -> NodeId {
        self.add_linked(kind, ACCEPT)
    }

    fn add_linked(&mut self, kind: Kind, next: NodeId) -> NodeId {
        self.nodes.push(super::node::Node { kind, next });
        self.nodes.len() - 1
    }

    fn link(&mut self, from: NodeId, to: NodeId) {
        self.nodes[from].next = to;
    }

    /// `newCharProperty`: a node reading a unit for a BMP-only predicate,
    /// else a code point — which marks the pattern as supplementary (§4.4).
    fn property_node(&mut self, predicate: Predicate) -> NodeId {
        let reading = if predicate.is_bmp_only() {
            Reading::Unit
        } else {
            self.has_supplementary = true;
            Reading::CodePoint
        };
        self.add(Kind::Property { predicate, reading })
    }

    /// `single(c)`: the predicate of one literal code point (§6.1).
    fn single(&self, point: u32) -> Predicate {
        if self.flags.has(Flags::CASE_INSENSITIVE) {
            if self.flags.has(Flags::UNICODE_CASE) {
                let upper = to_upper_case(point);
                let lower = to_lower_case(upper);
                if upper != lower {
                    return Predicate::UnicodeCaseless { lower };
                }
            } else if u8::try_from(point).is_ok_and(|byte| byte.is_ascii_alphabetic()) {
                return Predicate::AsciiCaseless {
                    lower: ascii_lower(point),
                    upper: ascii_upper(point),
                };
            }
        }
        Predicate::Exact(point)
    }

    /// `newSlice`: a literal run, case-mapped per the flags (§6.4).
    fn slice(&mut self, mut text: Vec<u32>, has_supplementary: bool) -> NodeId {
        let case = if !self.flags.has(Flags::CASE_INSENSITIVE) {
            SliceCase::Exact
        } else if self.flags.has(Flags::UNICODE_CASE) {
            for point in &mut text {
                *point = to_lower_case(to_upper_case(*point));
            }
            SliceCase::Unicode
        } else {
            for point in &mut text {
                *point = ascii_lower(*point);
            }
            SliceCase::Ascii
        };
        let reading = if has_supplementary {
            Reading::CodePoint
        } else {
            Reading::Unit
        };
        self.add(Kind::Slice {
            text,
            case,
            reading,
        })
    }

    // ------------------------------------------------------------------
    // The lexer (§2.1)

    /// `temp[index]`; Java throws `ArrayIndexOutOfBoundsException` past the
    /// sentinels.
    fn at(&self, index: usize) -> Result<u32, RegexError> {
        self.text.get(index).copied().ok_or_else(|| {
            RegexError::IndexOutOfBounds(array_read(
                i64::try_from(index).unwrap_or(i64::MAX),
                self.text.len(),
            ))
        })
    }

    fn is_commenting(&self) -> bool {
        self.flags.has(Flags::COMMENTS)
    }

    fn peek(&mut self) -> Result<u32, RegexError> {
        let point = self.at(self.cursor)?;
        if self.is_commenting() {
            self.peek_past_whitespace(point)
        } else {
            Ok(point)
        }
    }

    fn read(&mut self) -> Result<u32, RegexError> {
        let point = self.at(self.cursor)?;
        self.cursor += 1;
        if self.is_commenting() {
            self.parse_past_whitespace(point)
        } else {
            Ok(point)
        }
    }

    fn next(&mut self) -> Result<u32, RegexError> {
        self.cursor += 1;
        let point = self.at(self.cursor)?;
        if self.is_commenting() {
            self.peek_past_whitespace(point)
        } else {
            Ok(point)
        }
    }

    fn next_escaped(&mut self) -> Result<u32, RegexError> {
        self.cursor += 1;
        self.at(self.cursor)
    }

    /// Returns the code point after the cursor and moves past both.
    fn skip(&mut self) -> Result<u32, RegexError> {
        let point = self.at(self.cursor + 1)?;
        self.cursor += 2;
        Ok(point)
    }

    fn unread(&mut self) -> Result<(), RegexError> {
        self.cursor = self
            .cursor
            .checked_sub(1)
            .ok_or_else(|| RegexError::IndexOutOfBounds(array_read(-1, self.text.len())))?;
        Ok(())
    }

    fn is_line_separator(&self, point: u32) -> bool {
        if self.flags.has(Flags::UNIX_LINES) {
            point == ascii('\n')
        } else {
            matches!(point, 0x0A | 0x0D | 0x85 | 0x2028 | 0x2029)
        }
    }

    /// Skips whitespace and `#` comments, leaving the cursor on the result.
    fn peek_past_whitespace(&mut self, mut point: u32) -> Result<u32, RegexError> {
        while super::predicate::is_ascii_space(point) || point == ascii('#') {
            while super::predicate::is_ascii_space(point) {
                self.cursor += 1;
                point = self.at(self.cursor)?;
            }
            if point == ascii('#') {
                point = self.peek_past_line()?;
            }
        }
        Ok(point)
    }

    /// Skips whitespace and `#` comments, leaving the cursor past the result.
    fn parse_past_whitespace(&mut self, mut point: u32) -> Result<u32, RegexError> {
        while super::predicate::is_ascii_space(point) || point == ascii('#') {
            while super::predicate::is_ascii_space(point) {
                point = self.at(self.cursor)?;
                self.cursor += 1;
            }
            if point == ascii('#') {
                point = self.parse_past_line()?;
            }
        }
        Ok(point)
    }

    fn peek_past_line(&mut self) -> Result<u32, RegexError> {
        self.cursor += 1;
        let mut point = self.at(self.cursor)?;
        while point != 0 && !self.is_line_separator(point) {
            self.cursor += 1;
            point = self.at(self.cursor)?;
        }
        if point == 0 && self.cursor > self.length {
            self.cursor = self.length;
            point = self.at(self.cursor)?;
        }
        Ok(point)
    }

    fn parse_past_line(&mut self) -> Result<u32, RegexError> {
        let mut point = self.at(self.cursor)?;
        self.cursor += 1;
        while point != 0 && !self.is_line_separator(point) {
            point = self.at(self.cursor)?;
            self.cursor += 1;
        }
        if point == 0 && self.cursor > self.length {
            self.cursor = self.length;
            point = self.at(self.cursor)?;
            self.cursor += 1;
        }
        Ok(point)
    }

    // ------------------------------------------------------------------
    // The grammar (§3.1–§3.3)

    /// `expr`: sequences separated by `|`, each continuing into `end`.
    fn expression(&mut self, end: NodeId) -> Result<NodeId, RegexError> {
        let mut previous: Option<NodeId> = None;
        let mut first_tail = end;
        let mut branch: Option<NodeId> = None;
        let mut join: Option<NodeId> = None;
        loop {
            let (node, node_tail) = self.sequence(end)?;
            match previous {
                None => {
                    previous = Some(node);
                    first_tail = node_tail;
                }
                Some(earlier) => {
                    let join = *join.get_or_insert_with(|| {
                        self.nodes.push(super::node::Node {
                            kind: Kind::BranchJoin,
                            next: end,
                        });
                        self.nodes.len() - 1
                    });
                    let alternative = (node != end).then(|| {
                        self.link(node_tail, join);
                        node
                    });
                    if Some(earlier) == branch {
                        if let Kind::Branch { alternatives, .. } = &mut self.nodes[earlier].kind {
                            alternatives.push(alternative);
                        }
                    } else {
                        let first = (earlier != end).then(|| {
                            self.link(first_tail, join);
                            earlier
                        });
                        let created = self.add(Kind::Branch {
                            alternatives: vec![first, alternative],
                            join,
                        });
                        branch = Some(created);
                        previous = Some(created);
                    }
                }
            }
            if self.peek()? != ascii('|') {
                return Ok(previous.unwrap_or(end));
            }
            self.next()?;
        }
    }

    /// `sequence`: atoms, each with its closure; returns its head and tail,
    /// or `end` twice when empty.
    fn sequence(&mut self, end: NodeId) -> Result<(NodeId, NodeId), RegexError> {
        let mut head: Option<NodeId> = None;
        let mut tail = end;
        loop {
            let point = self.peek()?;
            let node = match char::from_u32(point).unwrap_or('\0') {
                '(' => {
                    if let Some((group_head, group_tail)) = self.group()? {
                        match head {
                            None => head = Some(group_head),
                            Some(_) => self.link(tail, group_head),
                        }
                        tail = group_tail;
                    }
                    continue;
                }
                '|' | ')' => break,
                '?' | '*' | '+' => {
                    self.next()?;
                    let meta = char::from_u32(point).unwrap_or('?');
                    return Err(self.error(format!("Dangling meta character '{meta}'")));
                }
                '\0' if self.cursor >= self.length => break,
                _ => self.sequence_element(point)?,
            };
            let node = self.closure(node)?;
            match head {
                None => head = Some(node),
                Some(_) => self.link(tail, node),
            }
            tail = node;
        }
        let Some(head) = head else {
            return Ok((end, end));
        };
        self.link(tail, end);
        Ok((head, tail))
    }

    /// One non-group element of a sequence, before its closure.
    fn sequence_element(&mut self, point: u32) -> Result<NodeId, RegexError> {
        match char::from_u32(point).unwrap_or('\0') {
            '[' => {
                let predicate = self.class(class::Close::Consume)?;
                Ok(self.canonical_or_property_node(predicate))
            }
            '\\' => {
                let escaped = self.next_escaped()?;
                if escaped == ascii('p') || escaped == ascii('P') {
                    let predicate = self.property_escape(escaped)?;
                    Ok(self.canonical_or_property_node(predicate))
                } else {
                    self.unread()?;
                    self.atom()
                }
            }
            '^' => {
                self.next()?;
                let kind = match (
                    self.flags.has(Flags::MULTILINE),
                    self.flags.has(Flags::UNIX_LINES),
                ) {
                    (false, _) => Kind::Begin,
                    (true, false) => Kind::Caret { lines: Lines::Any },
                    (true, true) => Kind::Caret { lines: Lines::Unix },
                };
                Ok(self.add(kind))
            }
            '$' => {
                self.next()?;
                let lines = if self.flags.has(Flags::UNIX_LINES) {
                    Lines::Unix
                } else {
                    Lines::Any
                };
                Ok(self.add(Kind::Dollar {
                    lines,
                    multiline: self.flags.has(Flags::MULTILINE),
                }))
            }
            '.' => {
                self.next()?;
                // Built directly, not through `newCharProperty`: `.` never
                // marks the pattern as supplementary (§3.2).
                let named = if self.flags.has(Flags::DOTALL) {
                    Named::All
                } else if self.flags.has(Flags::UNIX_LINES) {
                    Named::UnixDot
                } else {
                    Named::Dot
                };
                Ok(self.add(Kind::Property {
                    predicate: Predicate::Named(named),
                    reading: Reading::CodePoint,
                }))
            }
            _ => self.atom(),
        }
    }

    /// A class or property node in `sequence`: `NFCCharProperty` under
    /// `CANON_EQ`, else `newCharProperty`.
    fn canonical_or_property_node(&mut self, predicate: Predicate) -> NodeId {
        if self.flags.has(Flags::CANON_EQ) {
            self.add(Kind::CanonicalProperty { predicate })
        } else {
            self.property_node(predicate)
        }
    }

    /// `\p…` / `\P…` with the cursor on the `p`: reads the optional `{`
    /// and the family.
    fn property_escape(&mut self, letter: u32) -> Result<Predicate, RegexError> {
        let complement = letter == ascii('P');
        let single_letter = if self.next()? == ascii('{') {
            false
        } else {
            self.unread()?;
            true
        };
        self.family(single_letter, complement)
    }

    /// `atom`: a run of literal code points, or one escape node (§3.3).
    fn atom(&mut self) -> Result<NodeId, RegexError> {
        let mut buffer: Vec<u32> = Vec::new();
        let mut previous = self.cursor;
        let mut has_supplementary = false;
        let mut point = self.peek()?;
        loop {
            match char::from_u32(point).unwrap_or('\u{FFFF}') {
                '*' | '+' | '?' | '{' => {
                    if buffer.len() > 1 {
                        // The quantifier applies to the last code point only.
                        self.cursor = previous;
                        buffer.pop();
                    }
                    break;
                }
                '$' | '.' | '^' | '(' | '[' | '|' | ')' => break,
                '\\' => {
                    let escaped = self.next_escaped()?;
                    if escaped == ascii('p') || escaped == ascii('P') {
                        if !buffer.is_empty() {
                            self.unread()?;
                            break;
                        }
                        let predicate = self.property_escape(escaped)?;
                        return Ok(self.property_node(predicate));
                    }
                    self.unread()?;
                    previous = self.cursor;
                    let create = if buffer.is_empty() {
                        escape::Create::Yes
                    } else {
                        escape::Create::No
                    };
                    match self.escape(escape::Context::Outside, create, escape::RangeEnd::No)? {
                        Escaped::Point(literal) => {
                            buffer.push(literal);
                            has_supplementary |= is_supplementary(literal);
                            point = self.peek()?;
                        }
                        Escaped::Node(node) => return Ok(node),
                        Escaped::Predicate(_) | Escaped::Meta => {
                            self.cursor = previous;
                            break;
                        }
                    }
                }
                '\0' if self.cursor >= self.length => break,
                _ => {
                    previous = self.cursor;
                    buffer.push(point);
                    has_supplementary |= is_supplementary(point);
                    point = self.next()?;
                }
            }
        }
        if let [only] = buffer[..] {
            let predicate = self.single(only);
            Ok(self.property_node(predicate))
        } else {
            Ok(self.slice(buffer, has_supplementary))
        }
    }
}

/// A read of `temp[index]` past the array, as Java's
/// `ArrayIndexOutOfBoundsException` reports it.
fn array_read(index: i64, length: usize) -> OutOfBounds {
    let clamp = |value: i64| i32::try_from(value).unwrap_or(i32::MAX);
    OutOfBounds::new(
        clamp(index),
        clamp(i64::try_from(length).unwrap_or(i64::MAX)),
    )
}
