//! The pattern grammar (spec §3): alternations, sequences, atoms, groups
//! and quantifiers. Escapes and classes are in their own modules.
//!
//! Flags are lexically scoped parse state: a change applies from where it
//! is written to the `)` of the enclosing group, across `|` (spec §3.5).
//!
//! Written clean-room; no JDK or prior-port source consulted.

use super::super::charset::{CharSet, Test};
use super::super::{Limit, RegexError, SyntaxError};
use super::Flags;
use super::analysis;
use super::source::{self, Element};
use super::tree::{Anchor, Behind, Greed, Iteration, Node, Repeat};

/// What the parser hands the analysis.
pub(super) struct Parsed {
    pub(super) root: Node,
    pub(super) group_count: usize,
    pub(super) names: Vec<(String, usize)>,
    pub(super) has_backreference: bool,
    pub(super) steps_by_code_point: bool,
}

pub(super) struct Parser<'s> {
    pub(super) source: &'s str,
    pub(super) text: Vec<Element>,
    pub(super) at: usize,
    pub(super) flags: Flags,
    pub(super) group_count: usize,
    pub(super) names: Vec<(String, usize)>,
    pub(super) nesting: usize,
    pub(super) has_backreference: bool,
    pub(super) steps_by_code_point: bool,
    /// A lookbehind's "no obvious maximum" error, reported once the
    /// quantifier after the lookbehind has been read: an error in that
    /// quantifier comes first (full fuzz: `(?<!a*?a*?){1,?`).
    deferred: Option<RegexError>,
}

/// One parsed atom, before a quantifier is applied.
pub(super) enum Atom {
    /// A single literal code point (merged into runs later).
    Literal(u32),
    Node(Node),
    /// A flag-only group `(?i)`: nothing to match, nothing to repeat.
    Nothing,
}

impl<'s> Parser<'s> {
    /// A parser over `points`, the code points of `source` (lone
    /// surrogates kept as themselves).
    pub(super) fn new(source: &'s str, points: &[u32]) -> Self {
        Self {
            source,
            text: source::prepare(points),
            at: 0,
            flags: Flags::default(),
            group_count: 0,
            names: Vec::new(),
            nesting: 0,
            has_backreference: false,
            steps_by_code_point: false,
            deferred: None,
        }
    }

    pub(super) fn parse(mut self) -> Result<Parsed, RegexError> {
        let root = self.expression()?;
        if self.at > self.text.len() {
            // A `\` at the very end escaped the padding past it.
            return Err(self.error_at("Unescaped trailing backslash", self.text.len() as i64));
        }
        if self.peek().is_some() {
            // Only an unmatched `)` stops the top-level expression early.
            return Err(self.error("Unmatched closing ')'"));
        }
        Ok(Parsed {
            root,
            group_count: self.group_count,
            names: self.names,
            has_backreference: self.has_backreference,
            steps_by_code_point: self.steps_by_code_point,
        })
    }

    // ---- reading ----

    /// A `PatternSyntaxException` at `index`.
    pub(super) fn error_at(&self, description: impl Into<String>, index: i64) -> RegexError {
        RegexError::Syntax(SyntaxError::new(description, index, self.source))
    }

    /// A `PatternSyntaxException` one before the cursor.
    pub(super) fn error(&self, description: impl Into<String>) -> RegexError {
        self.error_at(description, self.at as i64 - 1)
    }

    /// The code point at `index`; past the end the parser sees U+0000
    /// (the probes found no read that fails).
    pub(super) fn point_at(&self, index: usize) -> u32 {
        self.text.get(index).map_or(0, |element| element.point)
    }

    pub(super) fn is_quoted(&self, index: usize) -> bool {
        self.text.get(index).is_some_and(|element| element.quoted)
    }

    /// Skips `(?x)` whitespace and comments at the cursor.
    pub(super) fn skip_ignorable(&mut self) {
        if !self.flags.has(Flags::COMMENTS) {
            return;
        }
        while let Some(element) = self.text.get(self.at) {
            if element.quoted {
                return;
            }
            match element.point {
                0x09..=0x0D | 0x20 => self.at += 1,
                0x23 => self.skip_comment(),
                _ => return,
            }
        }
    }

    fn skip_comment(&mut self) {
        let unix_lines = self.flags.has(Flags::UNIX_LINES);
        self.at += 1;
        // The comment stops before a line terminator; only ASCII
        // whitespace is then skipped, so U+0085, U+2028 and U+2029 end a
        // comment yet stay literals (probe families `err-x`, `flags`).
        while let Some(element) = self.text.get(self.at) {
            let ends = if unix_lines {
                element.point == 0x0A
            } else {
                matches!(element.point, 0x0A | 0x0D | 0x85 | 0x2028 | 0x2029)
            };
            if ends {
                return;
            }
            self.at += 1;
        }
    }

    /// The next element after ignorable text, not consumed.
    pub(super) fn peek(&mut self) -> Option<Element> {
        self.skip_ignorable();
        self.text.get(self.at).copied()
    }

    /// Whether the next element is the unquoted syntax character `wanted`.
    pub(super) fn peek_is(&mut self, wanted: char) -> bool {
        self.peek()
            .is_some_and(|element| !element.quoted && element.point == u32::from(wanted))
    }

    /// Consumes the next element after ignorable text: its code point, or
    /// the padding zero past the end.
    pub(super) fn next_point(&mut self) -> u32 {
        self.skip_ignorable();
        let point = self.point_at(self.at);
        self.at += 1;
        point
    }

    /// Consumes the next element as written, even under `(?x)`.
    pub(super) fn raw_point(&mut self) -> u32 {
        let point = self.point_at(self.at);
        self.at += 1;
        point
    }

    pub(super) fn enter(&mut self) -> Result<(), RegexError> {
        self.nesting += 1;
        if self.nesting > super::NESTING_LIMIT {
            return Err(RegexError::TooComplex(Limit::Nesting));
        }
        Ok(())
    }

    // ---- grammar ----

    /// Alternatives up to an unmatched `)` or the end.
    pub(super) fn expression(&mut self) -> Result<Node, RegexError> {
        let mut branches = vec![self.sequence()?];
        while self.peek_is('|') {
            self.at += 1;
            branches.push(self.sequence()?);
        }
        Ok(if branches.len() == 1 {
            branches.pop().unwrap_or(Node::Empty)
        } else {
            Node::Alternation(branches)
        })
    }

    fn sequence(&mut self) -> Result<Node, RegexError> {
        let mut items = Vec::new();
        let mut run = LiteralRun::default();
        while let Some(element) = self.peek() {
            if !element.quoted
                && (element.point == u32::from('|') || element.point == u32::from(')'))
            {
                break;
            }
            let group = !element.quoted && element.point == u32::from('(');
            let atom = self.atom()?;
            let quantified = self.peek_quantifier();
            match atom {
                Atom::Literal(point) if !quantified => {
                    run.push(point, self.flags, &mut items);
                }
                Atom::Literal(point) => {
                    run.flush(&mut items);
                    let node = self.literal_node(point);
                    items.push(self.quantifier(node)?);
                }
                Atom::Node(node) => {
                    run.flush(&mut items);
                    items.push(self.quantifier_of(node, group)?);
                    if let Some(error) = self.deferred.take() {
                        return Err(error);
                    }
                }
                Atom::Nothing => {
                    run.flush(&mut items);
                    if quantified {
                        items.push(self.quantifier_after_nothing()?);
                    }
                }
            }
        }
        run.flush(&mut items);
        Ok(match items.len() {
            0 => Node::Empty,
            1 => items.pop().unwrap_or(Node::Empty),
            _ => Node::Sequence(items),
        })
    }

    pub(super) fn literal_node(&mut self, point: u32) -> Node {
        let mut run = LiteralRun::default();
        let mut items = Vec::new();
        run.push(point, self.flags, &mut items);
        run.flush(&mut items);
        items.pop().unwrap_or(Node::Empty)
    }

    fn atom(&mut self) -> Result<Atom, RegexError> {
        let Some(element) = self.peek() else {
            return Ok(Atom::Nothing);
        };
        if element.quoted {
            self.at += 1;
            return Ok(Atom::Literal(element.point));
        }
        let point = element.point;
        match char::from_u32(point).unwrap_or('\0') {
            '(' => {
                self.at += 1;
                self.group()
            }
            '[' => {
                self.at += 1;
                let canonical = self.flags.has(Flags::CANON_EQ);
                let start = self.at;
                let (set, wide) = self.class()?;
                // Under `(?c)` only a supplementary character written as
                // itself, or a `\P` escape, makes `find` step by code point
                // (probe families `cn1` and `stp`: `(?c)[^\x{1F600}]` and
                // `(?c)[^\p{L}]` match a lone low surrogate, `(?c)[^😀]`
                // and `(?c)[\P{L}]` do not).
                if canonical {
                    let end = self.at.min(self.text.len());
                    if self.text[start.min(end)..end]
                        .iter()
                        .any(|element| element.raw_supplementary)
                    {
                        self.steps_by_code_point = true;
                    }
                } else {
                    self.note_set(wide);
                }
                Ok(Atom::Node(Node::Char {
                    set,
                    wide,
                    canonical,
                }))
            }
            '\\' => {
                self.at += 1;
                self.escape_atom()
            }
            '.' => {
                self.at += 1;
                Ok(Atom::Node(self.dot()))
            }
            '^' => {
                self.at += 1;
                Ok(Atom::Node(Node::Anchor(
                    if self.flags.has(Flags::MULTILINE) {
                        Anchor::LineStart {
                            unix_lines: self.flags.has(Flags::UNIX_LINES),
                        }
                    } else {
                        Anchor::TextStart
                    },
                )))
            }
            '$' => {
                self.at += 1;
                let unix_lines = self.flags.has(Flags::UNIX_LINES);
                Ok(Atom::Node(Node::Anchor(
                    if self.flags.has(Flags::MULTILINE) {
                        Anchor::LineEnd { unix_lines }
                    } else {
                        Anchor::TextEndBeforeTerminator { unix_lines }
                    },
                )))
            }
            '?' | '*' | '+' => {
                self.at += 1;
                // As after nothing: the index lands after `(?x)` whitespace.
                self.skip_ignorable();
                Err(self.error(format!(
                    "Dangling meta character '{}'",
                    char::from_u32(point).unwrap_or('?')
                )))
            }
            '{' => Ok(Atom::Nothing),
            _ => {
                self.at += 1;
                Ok(Atom::Literal(point))
            }
        }
    }

    fn dot(&mut self) -> Node {
        let test = if self.flags.has(Flags::DOTALL) {
            Test::All
        } else if self.flags.has(Flags::UNIX_LINES) {
            Test::NotNewline
        } else {
            Test::NotLineTerminator
        };
        Node::Char {
            set: CharSet::Is(test),
            wide: true,
            canonical: false,
        }
    }

    /// Records a one-character construct whose set reaches past the BMP:
    /// `find()` then steps by code point (spec §5.3).
    pub(super) fn note_set(&mut self, wide: bool) {
        // Under `(?c)` only `\P` steps (see `property`).
        if wide && !self.flags.has(Flags::CANON_EQ) {
            self.steps_by_code_point = true;
        }
    }

    // ---- groups ----

    fn group(&mut self) -> Result<Atom, RegexError> {
        self.enter()?;
        let saved_flags = self.flags;
        let atom = self.group_body()?;
        // A flag-only group changes the flags of what follows it.
        if !matches!(atom, Atom::Nothing) {
            self.flags = saved_flags;
        }
        self.nesting -= 1;
        Ok(atom)
    }

    fn group_body(&mut self) -> Result<Atom, RegexError> {
        if !self.peek_is('?') {
            self.group_count += 1;
            let group = self.group_count;
            let body = self.closed_expression()?;
            return Ok(Atom::Node(Node::Capture {
                group,
                body: Box::new(body),
            }));
        }
        self.at += 1;
        let kind = self.next_point();
        match char::from_u32(kind).unwrap_or('\0') {
            ':' => {
                let body = self.closed_expression()?;
                Ok(Atom::Node(wrapped(body)))
            }
            '=' | '!' => {
                let body = self.closed_expression()?;
                Ok(Atom::Node(Node::LookAhead {
                    body: Box::new(body),
                    negated: kind == u32::from('!'),
                }))
            }
            '>' => Ok(Atom::Node(Node::Atomic(Box::new(
                self.closed_expression()?,
            )))),
            '<' => self.angle_group(),
            '$' | '@' => Err(self.error("Unknown group type")),
            _ => {
                self.at -= 1;
                self.inline_flags()
            }
        }
    }

    /// An expression and its closing `)`.
    pub(super) fn closed_expression(&mut self) -> Result<Node, RegexError> {
        let body = self.expression()?;
        if !self.peek_is(')') {
            self.at += 1;
            return Err(self.error("Unclosed group"));
        }
        self.at += 1;
        Ok(body)
    }

    /// After `(?<`: a lookbehind or a named group.
    fn angle_group(&mut self) -> Result<Atom, RegexError> {
        let kind = self.next_point();
        if kind == u32::from('=') || kind == u32::from('!') {
            let start = self.at;
            let body = self.expression()?;
            let window = analysis::lookbehind_window(&body);
            // Without its `)` the lookbehind is measured first (full fuzz:
            // `(?<=a*?a*?` has no obvious maximum, at the last index).
            let message = "Look-behind group does not have an obvious maximum length";
            if !self.peek_is(')') {
                if window.is_none() {
                    return Err(self.error_at(message, self.at as i64 - 1));
                }
                self.at += 1;
                return Err(self.error("Unclosed group"));
            }
            self.at += 1;
            let window = window.unwrap_or_else(|| {
                self.deferred = Some(self.error_at(message, self.at as i64 - 2));
                (0, 0)
            });
            let by_code_point = self.text[start.min(self.text.len())..]
                .iter()
                .any(|element| element.raw_supplementary);
            return Ok(Atom::Node(Node::LookBehind(Box::new(Behind {
                body,
                negated: kind == u32::from('!'),
                minimum: window.0,
                maximum: window.1,
                by_code_point,
            }))));
        }
        self.at -= 1;
        let name = self.group_name()?;
        if self.names.iter().any(|(defined, _)| *defined == name) {
            return Err(self.error(format!("Named capturing group <{name}> is already defined")));
        }
        self.group_count += 1;
        let group = self.group_count;
        self.names.push((name, group));
        let body = self.closed_expression()?;
        Ok(Atom::Node(Node::Capture {
            group,
            body: Box::new(body),
        }))
    }

    /// A group name and its closing `>`.
    pub(super) fn group_name(&mut self) -> Result<String, RegexError> {
        let first = self.next_point();
        if !char::from_u32(first).is_some_and(|letter| letter.is_ascii_alphabetic()) {
            return Err(self.error("capturing group name does not start with a Latin letter"));
        }
        let mut name = String::from(char::from_u32(first).unwrap_or('a'));
        loop {
            let point = self.next_point();
            match char::from_u32(point) {
                Some(letter) if letter.is_ascii_alphanumeric() => name.push(letter),
                Some('>') => return Ok(name),
                _ => return Err(self.error("named capturing group is missing trailing '>'")),
            }
        }
    }

    /// `(?flags)` or `(?flags:X)`.
    fn inline_flags(&mut self) -> Result<Atom, RegexError> {
        let mut clearing = false;
        loop {
            let point = self.next_point();
            if let Some(bits) = Flags::bits_of(point) {
                self.flags = if clearing {
                    self.flags.without(bits)
                } else {
                    self.flags.with(bits)
                };
                continue;
            }
            match char::from_u32(point).unwrap_or('\0') {
                '-' if !clearing => clearing = true,
                ')' => return Ok(Atom::Nothing),
                ':' => return Ok(Atom::Node(wrapped(self.closed_expression()?))),
                _ => return Err(self.error("Unknown inline modifier")),
            }
        }
    }

    // ---- quantifiers ----

    fn peek_quantifier(&mut self) -> bool {
        self.peek().is_some_and(|element| {
            !element.quoted && matches!(char::from_u32(element.point), Some('?' | '*' | '+' | '{'))
        })
    }

    /// A `{n,m}` with nothing before it repeats the empty string; `?`, `*`
    /// and `+` there are dangling.
    fn quantifier_after_nothing(&mut self) -> Result<Node, RegexError> {
        if self.peek_is('{') {
            // A flags-only group counts as an empty group: `(?ms){1,}`
            // repeats as `(?:){1,}` does (probe family `bge`).
            return self.quantifier_of(Node::Empty, true);
        }
        let point = self.next_point();
        // Under `(?x)` the index lands after the whitespace that follows
        // (full fuzz probe: `(?x)+ ` reports the `+` one further on).
        self.skip_ignorable();
        Err(self.error(format!(
            "Dangling meta character '{}'",
            char::from_u32(point).unwrap_or('?')
        )))
    }

    /// The quantifier after an atom, if any.
    fn quantifier(&mut self, node: Node) -> Result<Node, RegexError> {
        self.quantifier_of(node, false)
    }

    /// The quantifier after `node`, if any; `group` when `node` was written
    /// in parentheses.
    fn quantifier_of(&mut self, node: Node, group: bool) -> Result<Node, RegexError> {
        let Some(element) = self.peek() else {
            return Ok(node);
        };
        if element.quoted {
            return Ok(node);
        }
        let (minimum, maximum) = match char::from_u32(element.point).unwrap_or('\0') {
            '?' => (0, 1),
            '*' => (0, u32::MAX),
            '+' => (1, u32::MAX),
            '{' => {
                self.at += 1;
                self.counted()?
            }
            _ => return Ok(node),
        };
        if element.point != u32::from('{') {
            self.at += 1;
        }
        let greed = if self.peek_is('?') {
            self.at += 1;
            Greed::Lazy
        } else if self.peek_is('+') {
            self.at += 1;
            Greed::Possessive
        } else {
            Greed::Greedy
        };
        // `?` on a group is a full backtracking choice (spec §6.4); on a
        // lookaround it is the one-way `{0,1}` (probe family `bga`:
        // `(?!a)?\b{g}` fails inside the text), but a lazy `??` or
        // `{0,1}?` on one still comes back to try it (probe family `lzq`:
        // `(?=(a))??\1` matches `a`; `(?=(a))*?\1` does not).
        let look = matches!(node, Node::LookAhead { .. } | Node::LookBehind(_));
        let optional_group = element.point == u32::from('?') && group && !look;
        let lazy_look = look && greed == Greed::Lazy;
        let iteration = if maximum == 1 && (optional_group || lazy_look) {
            Iteration::Backtracking
        } else if !group
            && matches!(
                node,
                Node::Cluster
                    | Node::Char {
                        canonical: true,
                        ..
                    }
            )
        {
            // `\X` alone has one way to match, and each iteration is a
            // completed sub-match (probe family `bgy`: `\X{2}\b{g}` fails
            // before the end, `(?:\X){2}\b{g}` does not); so has a `(?c)`
            // class (probe family `cbg`: `(?c)[^\d]*\b{g}s` reads past the
            // end of `ss`).
            Iteration::FirstWay
        } else {
            analysis::iteration_of(&node)
        };
        Ok(Node::Repeat(Box::new(Repeat {
            body: node,
            minimum,
            maximum,
            greed,
            counted: element.point == u32::from('{'),
            group,
            iteration,
            memo: None,
        })))
    }

    /// `{n}`, `{n,}`, `{n,m}` after the `{`.
    fn counted(&mut self) -> Result<(u32, u32), RegexError> {
        // Under `(?x)` whitespace may follow the first number, not precede
        // it (`(?x)a{ 1}` is illegal, `(?x)a{1 }` is `a{1}`).
        let first = self.raw_point();
        if !is_ascii_digit(first) || self.is_quoted(self.at - 1) {
            return Err(self.error("Illegal repetition"));
        }
        let minimum = self.number(first)?;
        let mut maximum = minimum;
        let mut point = self.next_point();
        if point == u32::from(',') {
            point = self.next_point();
            maximum = if point == u32::from('}') {
                u32::MAX
            } else if is_ascii_digit(point) {
                let value = self.number(point)?;
                point = self.next_point();
                value
            } else {
                u32::MAX
            };
        }
        // An unclosed closure is reported before a reversed range (full
        // fuzz: `a{1,00*`).
        if point != u32::from('}') {
            return Err(self.error("Unclosed counted closure"));
        }
        if maximum != u32::MAX && maximum < minimum {
            return Err(self.error("Illegal repetition range"));
        }
        Ok((minimum, maximum))
    }

    /// Decimal digits starting with `first`, as a Java `int`.
    fn number(&mut self, first: u32) -> Result<u32, RegexError> {
        let mut value = i64::from(first - u32::from('0'));
        while self
            .text
            .get(self.at)
            .is_some_and(|element| !element.quoted && is_ascii_digit(element.point))
        {
            let digit = self.raw_point();
            value = value * 10 + i64::from(digit - u32::from('0'));
            if value > i64::from(i32::MAX) {
                return Err(self.error("Illegal repetition range"));
            }
        }
        Ok(value as u32)
    }
}

pub(super) fn is_ascii_digit(point: u32) -> bool {
    (u32::from('0')..=u32::from('9')).contains(&point)
}

/// Consecutive unquantified literals with the same fold, merged into one
/// [`Node::Text`].
#[derive(Default)]
struct LiteralRun {
    points: Vec<u32>,
    fold: Option<super::super::charset::Fold>,
}

impl LiteralRun {
    fn push(&mut self, point: u32, flags: Flags, items: &mut Vec<Node>) {
        let fold = flags.fold();
        if self.fold.is_some_and(|current| current != fold) {
            self.flush(items);
        }
        self.fold = Some(fold);
        self.points.push(point);
    }

    fn flush(&mut self, items: &mut Vec<Node>) {
        let Some(fold) = self.fold.take() else { return };
        let points = std::mem::take(&mut self.points);
        let by_code_point = points
            .iter()
            .any(|&point| point >= 0x1_0000 || (0xD800..0xE000).contains(&point));
        items.push(Node::Text {
            points,
            fold,
            by_code_point,
        });
    }
}

/// The body of `(?:…)` or `(?i:…)`. A group inside is no longer the
/// repeated construct itself: a repetition does not restore its captures
/// (probe families `capt` and `cge`), a lookbehind does not measure an
/// atomic group as one shape (probe family `lbn`) and `?` on a wrapped
/// lookaround is a group's backtracking choice (probe family `bga`).
fn wrapped(body: Node) -> Node {
    match body {
        Node::Capture { .. } | Node::Atomic(_) | Node::LookAhead { .. } | Node::LookBehind(_) => {
            Node::Sequence(vec![body])
        }
        body => body,
    }
}
