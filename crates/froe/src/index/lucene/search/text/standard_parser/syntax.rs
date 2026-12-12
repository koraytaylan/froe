//! `StandardSyntaxParser`: the `JavaCC` token manager and grammar of
//! `standard/parser/StandardSyntaxParser.jj` (QI §4.5.5).
//!
//! The token manager is longest match, a tie going to the kind declared
//! first, over three lexical states: `DEFAULT`, `Boost` after `^` and
//! `Range` after `[` or `{`. Tokens are made when the grammar asks for them
//! — by `jj_ntk`, a consume or the two syntactic lookaheads of `Clause` —
//! so a lexical error after a grammar error is never reached, as in Java.
//! Every `ParseException` and every `TokenMgrError` ends in
//! `StandardSyntaxParser.parse`, which replaces the message (QI §4.5.2).

use super::{Kind, NodeId, StandardParseError, Text, Tree};
use crate::index::lucene::analysis::custom::JavaException;
use crate::java_number::parse_float;

/// The token kinds the grammar sees, as `StandardSyntaxParserConstants`
/// numbers them; the order is the tie-break.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum TokenKind {
    Eof,
    /// `SKIP`, kind 7.
    Skip,
    And,
    Or,
    Not,
    Plus,
    Minus,
    LParen,
    RParen,
    Colon,
    Equal,
    LessThan,
    LessThanEq,
    MoreThan,
    MoreThanEq,
    Carat,
    Quoted,
    Term,
    FuzzySlop,
    RegexpTerm,
    RangeInStart,
    RangeExStart,
    Number,
    RangeTo,
    RangeInEnd,
    RangeExEnd,
    RangeQuoted,
    RangeGoop,
}

/// `curLexState`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LexState {
    Default,
    Boost,
    Range,
}

/// A token: its kind and where its image lies in the text.
#[derive(Clone, Copy, Debug)]
struct Token {
    kind: TokenKind,
    start: usize,
    end: usize,
}

/// What one token pattern does from a token's start.
#[derive(Clone, Copy, Default)]
struct Scan {
    /// The longest match's length.
    matched: Option<usize>,
    /// How many characters it took while it was still alive.
    alive: usize,
    /// Whether it was still alive when the text ended.
    at_eof: bool,
}

/// Characters that cannot start a term (`_TERM_START_CHAR`'s exclusions).
const TERM_EXCLUDED: &[u8] = b" \t\n\r+-!():^<>=[]\"{}~\\/";

/// Whether a unit is one of [`TERM_EXCLUDED`] or U+3000.
fn excluded_from_term(unit: u16) -> bool {
    unit == 0x3000 || u8::try_from(unit).is_ok_and(|byte| TERM_EXCLUDED.contains(&byte))
}

/// `_WHITESPACE`.
fn is_whitespace(unit: u16) -> bool {
    matches!(unit, 0x20 | 0x09 | 0x0a | 0x0d | 0x3000)
}

const BACKSLASH: u16 = 0x5c;
const QUOTE: u16 = 0x22;
const SLASH: u16 = 0x2f;

/// A fixed string, one of a literal's alternatives.
fn scan_literal(text: &[u16], start: usize, literal: &[u8]) -> Scan {
    let mut scan = Scan::default();
    for (offset, &byte) in literal.iter().enumerate() {
        match text.get(start + offset) {
            None => {
                scan.at_eof = true;
                return scan;
            }
            Some(&unit) if unit == u16::from(byte) => scan.alive = offset + 1,
            Some(_) => return scan,
        }
    }
    scan.matched = Some(literal.len());
    scan
}

/// The longer of two scans of alternatives of one kind.
fn either(one: Scan, two: Scan) -> Scan {
    Scan {
        matched: one.matched.max(two.matched),
        alive: one.alive.max(two.alive),
        at_eof: one.at_eof || two.at_eof,
    }
}

/// `TERM: <_TERM_START_CHAR> (<_TERM_CHAR>)*`.
fn scan_term(text: &[u16], start: usize) -> Scan {
    let mut scan = Scan::default();
    let mut position = start;
    loop {
        let Some(&unit) = text.get(position) else {
            scan.at_eof = true;
            return scan;
        };
        let first = position == start;
        if unit == BACKSLASH {
            if position + 1 >= text.len() {
                scan.alive = position + 1 - start;
                scan.at_eof = true;
                return scan;
            }
            position += 2;
        } else if !excluded_from_term(unit) || (!first && (unit == 0x2b || unit == 0x2d)) {
            position += 1;
        } else {
            return scan;
        }
        scan.alive = position - start;
        scan.matched = Some(position - start);
    }
}

/// `QUOTED: "\"" (<_QUOTED_CHAR>)* "\""`.
fn scan_quoted(text: &[u16], start: usize) -> Scan {
    let mut scan = Scan::default();
    if text.get(start) != Some(&QUOTE) {
        return scan;
    }
    let mut position = start + 1;
    loop {
        scan.alive = position - start;
        let Some(&unit) = text.get(position) else {
            scan.at_eof = true;
            return scan;
        };
        match unit {
            QUOTE => {
                scan.matched = Some(position + 1 - start);
                scan.alive = position + 1 - start;
                return scan;
            }
            BACKSLASH if position + 1 >= text.len() => {
                scan.alive = position + 1 - start;
                scan.at_eof = true;
                return scan;
            }
            BACKSLASH => position += 2,
            _ => position += 1,
        }
    }
}

/// A body between two `delimiter`s whose only other `delimiter`s follow a
/// backslash: `REGEXPTERM`, and `RANGE_QUOTED` with `non_empty`.
fn scan_delimited(text: &[u16], start: usize, delimiter: u16, non_empty: bool) -> Scan {
    let mut scan = Scan::default();
    if text.get(start) != Some(&delimiter) {
        return scan;
    }
    let mut position = start + 1;
    loop {
        scan.alive = position - start;
        let Some(&unit) = text.get(position) else {
            scan.at_eof = true;
            return scan;
        };
        if unit == delimiter {
            if !non_empty || position > start + 1 {
                scan.matched = Some(position + 1 - start);
            }
            // The body goes on past this delimiter only as `\` + delimiter.
            if !(position > start + 1 && text[position - 1] == BACKSLASH) {
                scan.alive = position + 1 - start;
                return scan;
            }
        }
        position += 1;
    }
}

/// `FUZZY_SLOP` and `NUMBER`: a run of digits with an optional fraction,
/// after `prefix` characters of `~` (one or none).
fn scan_number(text: &[u16], start: usize, tilde: bool) -> Scan {
    let mut scan = Scan::default();
    let mut position = start;
    if tilde {
        if text.get(start) != Some(&u16::from(b'~')) {
            return scan;
        }
        position += 1;
        scan.matched = Some(1);
        scan.alive = 1;
    }
    let digits = |from: usize| {
        text[from.min(text.len())..]
            .iter()
            .take_while(|unit| (0x30..=0x39).contains(*unit))
            .count()
    };
    let whole = digits(position);
    if whole == 0 {
        scan.at_eof = position >= text.len();
        return scan;
    }
    position += whole;
    scan.matched = Some(position - start);
    scan.alive = position - start;
    if text.get(position) != Some(&u16::from(b'.')) {
        scan.at_eof = position >= text.len();
        return scan;
    }
    scan.alive += 1;
    let fraction = digits(position + 1);
    if fraction == 0 {
        scan.at_eof = position + 1 >= text.len();
        return scan;
    }
    position += 1 + fraction;
    scan.matched = Some(position - start);
    scan.alive = position - start;
    scan.at_eof = position >= text.len();
    scan
}

/// One character matching `accept`, for the whitespace `SKIP`.
fn scan_one(text: &[u16], start: usize, accept: fn(u16) -> bool) -> Scan {
    match text.get(start) {
        Some(&unit) if accept(unit) => Scan {
            matched: Some(1),
            alive: 1,
            at_eof: false,
        },
        _ => Scan::default(),
    }
}

/// `RANGE_GOOP: (~[" ", "]", "}"])+`.
fn scan_goop(text: &[u16], start: usize) -> Scan {
    let length = text[start..]
        .iter()
        .take_while(|&&unit| !matches!(unit, 0x20 | 0x5d | 0x7d))
        .count();
    Scan {
        matched: (length > 0).then_some(length),
        alive: length,
        at_eof: start + length >= text.len(),
    }
}

/// `StandardSyntaxParserTokenManager`.
struct Lexer<'a> {
    text: &'a [u16],
    position: usize,
    state: LexState,
}

impl Lexer<'_> {
    /// `getNextToken()`.
    fn next_token(&mut self) -> Result<Token, Failure> {
        loop {
            let start = self.position;
            if start >= self.text.len() {
                return Ok(Token {
                    kind: TokenKind::Eof,
                    start,
                    end: start,
                });
            }
            let (kind, length) = self.longest(start)?;
            self.position = start + length;
            match kind {
                TokenKind::Skip => continue,
                TokenKind::Carat => self.state = LexState::Boost,
                TokenKind::RangeInStart | TokenKind::RangeExStart => self.state = LexState::Range,
                TokenKind::Number | TokenKind::RangeInEnd | TokenKind::RangeExEnd => {
                    self.state = LexState::Default;
                }
                _ => {}
            }
            return Ok(Token {
                kind,
                start,
                end: start + length,
            });
        }
    }

    /// The token at `start`: the string literals of `DEFAULT`, which no
    /// other pattern can start, then the longest of the state's patterns.
    fn longest(&self, start: usize) -> Result<(TokenKind, usize), Failure> {
        let text = self.text;
        let unit = text[start];
        if self.state == LexState::Default {
            let next_is_equal = text.get(start + 1) == Some(&u16::from(b'='));
            let literal = match u8::try_from(unit).unwrap_or(0) {
                b'(' => Some((TokenKind::LParen, 1)),
                b')' => Some((TokenKind::RParen, 1)),
                b'+' => Some((TokenKind::Plus, 1)),
                b'-' => Some((TokenKind::Minus, 1)),
                b':' => Some((TokenKind::Colon, 1)),
                b'=' => Some((TokenKind::Equal, 1)),
                b'[' => Some((TokenKind::RangeInStart, 1)),
                b'^' => Some((TokenKind::Carat, 1)),
                b'{' => Some((TokenKind::RangeExStart, 1)),
                b'<' if next_is_equal => Some((TokenKind::LessThanEq, 2)),
                b'<' => Some((TokenKind::LessThan, 1)),
                b'>' if next_is_equal => Some((TokenKind::MoreThanEq, 2)),
                b'>' => Some((TokenKind::MoreThan, 1)),
                _ => None,
            };
            if let Some(found) = literal {
                return Ok(found);
            }
        }
        let scans: Vec<(TokenKind, Scan)> = match self.state {
            LexState::Default => vec![
                (TokenKind::Skip, scan_one(text, start, is_whitespace)),
                (
                    TokenKind::And,
                    either(
                        scan_literal(text, start, b"AND"),
                        scan_literal(text, start, b"&&"),
                    ),
                ),
                (
                    TokenKind::Or,
                    either(
                        scan_literal(text, start, b"OR"),
                        scan_literal(text, start, b"||"),
                    ),
                ),
                (
                    TokenKind::Not,
                    either(
                        scan_literal(text, start, b"NOT"),
                        scan_literal(text, start, b"!"),
                    ),
                ),
                (TokenKind::Quoted, scan_quoted(text, start)),
                (TokenKind::Term, scan_term(text, start)),
                (TokenKind::FuzzySlop, scan_number(text, start, true)),
                (
                    TokenKind::RegexpTerm,
                    scan_delimited(text, start, SLASH, false),
                ),
            ],
            LexState::Boost => vec![(TokenKind::Number, scan_number(text, start, false))],
            LexState::Range => vec![
                (TokenKind::Skip, scan_one(text, start, is_whitespace)),
                (TokenKind::RangeTo, scan_literal(text, start, b"TO")),
                (TokenKind::RangeInEnd, scan_literal(text, start, b"]")),
                (TokenKind::RangeExEnd, scan_literal(text, start, b"}")),
                (
                    TokenKind::RangeQuoted,
                    scan_delimited(text, start, QUOTE, true),
                ),
                (TokenKind::RangeGoop, scan_goop(text, start)),
            ],
        };
        let mut best: Option<(TokenKind, usize)> = None;
        for &(kind, scan) in &scans {
            if let Some(length) = scan.matched
                && best.is_none_or(|(_, longest)| length > longest)
            {
                best = Some((kind, length));
            }
        }
        best.ok_or_else(|| self.lexical_error(start, &scans))
    }

    /// The `TokenMgrError` of a text no pattern matches at `start`, with
    /// the line, column and characters `getNextToken` reports.
    fn lexical_error(&self, start: usize, scans: &[(TokenKind, Scan)]) -> Failure {
        let text = self.text;
        let eof_while_alive = scans.iter().any(|(_, scan)| scan.at_eof && scan.alive > 0);
        // The characters the automaton read: up to the end of the text, or
        // up to and including the one that left no pattern alive.
        let read = if eof_while_alive {
            text.len() - start
        } else {
            scans.iter().map(|(_, scan)| scan.alive).max().unwrap_or(0) + 1
        };
        let current = text[start + read - 1];
        let mut column = start + read;
        let eof_seen = start + read >= text.len();
        let mut line = 1;
        let mut message: Vec<u16> = Vec::new();
        let after: &[u16] = if read <= 1 {
            &[]
        } else if eof_seen {
            &text[start..start + read]
        } else {
            &text[start..start + read - 1]
        };
        if eof_seen {
            if current == 0x0a || current == 0x0d {
                line += 1;
                column = 0;
            } else {
                column += 1;
            }
        }
        message.extend(
            format!("Lexical error at line {line}, column {column}.  Encountered: ").encode_utf16(),
        );
        if eof_seen {
            message.extend("<EOF> ".encode_utf16());
        } else {
            message.push(u16::from(b'"'));
            message.extend(add_escapes(&[current]));
            message.extend(format!("\" ({current}), ").encode_utf16());
        }
        message.extend("after : \"".encode_utf16());
        message.extend(add_escapes(after));
        message.push(u16::from(b'"'));
        Failure::Lexical(message)
    }
}

/// `TokenMgrError.addEscapes`.
fn add_escapes(text: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(text.len());
    for &unit in text {
        let escape = match unit {
            0 => continue,
            0x08 => "\\b",
            0x09 => "\\t",
            0x0a => "\\n",
            0x0c => "\\f",
            0x0d => "\\r",
            0x22 => "\\\"",
            0x27 => "\\'",
            0x5c => "\\\\",
            _ if !(0x20..=0x7e).contains(&unit) => {
                out.extend(format!("\\u{unit:04x}").encode_utf16());
                continue;
            }
            _ => {
                out.push(unit);
                continue;
            }
        };
        out.extend(escape.encode_utf16());
    }
    out
}

/// Why the syntax parser stopped.
enum Failure {
    /// A `ParseException`, whose message `parse` replaces.
    Parse,
    /// A `TokenMgrError` with its message.
    Lexical(Vec<u16>),
    /// `R-query-stack-depth`.
    TooDeep(usize),
}

/// `StandardSyntaxParser.parse(query, field)`: the query-node tree, or
/// the exception `parse` throws.
pub(super) fn parse(
    tree: &mut Tree,
    query: &[u16],
    field: &[u16],
    nesting_limit: usize,
) -> Result<NodeId, StandardParseError> {
    let mut parser = Parser {
        lexer: Lexer {
            text: query,
            position: 0,
            state: LexState::Default,
        },
        tokens: Vec::new(),
        next: 0,
        tree,
        depth: 0,
        nesting_limit,
    };
    let outcome = parser.query(field).and_then(|root| {
        parser.consume(TokenKind::Eof)?;
        Ok(root)
    });
    outcome.map_err(|failure| {
        // A grammar error is the `ParseException` rethrown; a lexical one
        // is `new QueryNodeParseException(tme)`, the `TokenMgrError` its
        // cause.
        let (class_name, detail, inner) = match failure {
            Failure::TooDeep(limit) => return StandardParseError::TooDeep { limit },
            Failure::Parse => (PARSE_EXCEPTION, Vec::new(), None),
            Failure::Lexical(message) => {
                let error = JavaException::with_units(TOKEN_MGR_ERROR, &message);
                (QUERY_NODE_PARSE_EXCEPTION, message, Some(error))
            }
        };
        // `INVALID_SYNTAX_CANNOT_PARSE`: "Syntax Error, cannot parse {0}: {1} ".
        let mut message: Vec<u16> = "Syntax Error, cannot parse ".encode_utf16().collect();
        message.extend_from_slice(query);
        message.extend(": ".encode_utf16());
        message.extend(detail);
        message.push(u16::from(b' '));
        super::query_node_exception_units(
            class_name,
            "INVALID_SYNTAX_CANNOT_PARSE",
            &message,
            inner,
        )
    })
}

/// The class of a grammar error.
const PARSE_EXCEPTION: &str =
    "org.apache.lucene.queryparser.flexible.standard.parser.ParseException";
/// The class `parse` wraps a `TokenMgrError` in.
const QUERY_NODE_PARSE_EXCEPTION: &str =
    "org.apache.lucene.queryparser.flexible.core.QueryNodeParseException";
/// The token manager's error.
const TOKEN_MGR_ERROR: &str =
    "org.apache.lucene.queryparser.flexible.standard.parser.TokenMgrError";

/// The grammar's state: the token chain and the tree being built.
struct Parser<'a, 't> {
    lexer: Lexer<'a>,
    tokens: Vec<Token>,
    /// The index of the next unconsumed token.
    next: usize,
    tree: &'t mut Tree,
    depth: usize,
    nesting_limit: usize,
}

impl Parser<'_, '_> {
    /// The kind of the `k`-th token ahead (1-based), lexed on demand.
    fn peek(&mut self, k: usize) -> Result<TokenKind, Failure> {
        while self.tokens.len() < self.next + k {
            let token = self.lexer.next_token()?;
            self.tokens.push(token);
        }
        Ok(self.tokens[self.next + k - 1].kind)
    }

    /// `jj_consume_token(kind)`.
    fn consume(&mut self, kind: TokenKind) -> Result<Token, Failure> {
        if self.peek(1)? != kind {
            return Err(Failure::Parse);
        }
        self.next += 1;
        Ok(self.tokens[self.next - 1])
    }

    /// Consumes whichever token comes next.
    fn consume_any(&mut self) -> Result<Token, Failure> {
        let kind = self.peek(1)?;
        self.consume(kind)
    }

    /// A token's image.
    fn image(&self, token: Token) -> &[u16] {
        &self.lexer.text[token.start..token.end]
    }

    /// `Query`: `DisjQuery (DisjQuery)*`.
    fn query(&mut self, field: &[u16]) -> Result<NodeId, Failure> {
        let first = self.disjunction(field)?;
        let mut clauses = vec![first];
        while matches!(
            self.peek(1)?,
            TokenKind::Not
                | TokenKind::Plus
                | TokenKind::Minus
                | TokenKind::LParen
                | TokenKind::Quoted
                | TokenKind::Term
                | TokenKind::RegexpTerm
                | TokenKind::RangeInStart
                | TokenKind::RangeExStart
                | TokenKind::Number
        ) {
            clauses.push(self.disjunction(field)?);
        }
        Ok(self.combine(Kind::Boolean, &clauses))
    }

    /// `DisjQuery`: `ConjQuery (OR ConjQuery)*`.
    fn disjunction(&mut self, field: &[u16]) -> Result<NodeId, Failure> {
        let mut clauses = vec![self.conjunction(field)?];
        while self.peek(1)? == TokenKind::Or {
            self.consume(TokenKind::Or)?;
            clauses.push(self.conjunction(field)?);
        }
        Ok(self.combine(Kind::Or, &clauses))
    }

    /// `ConjQuery`: `ModClause (AND ModClause)*`.
    fn conjunction(&mut self, field: &[u16]) -> Result<NodeId, Failure> {
        let mut clauses = vec![self.modified_clause(field)?];
        while self.peek(1)? == TokenKind::And {
            self.consume(TokenKind::And)?;
            clauses.push(self.modified_clause(field)?);
        }
        Ok(self.combine(Kind::And, &clauses))
    }

    /// One clause as itself, several under a node of `kind`.
    fn combine(&mut self, kind: Kind, clauses: &[NodeId]) -> NodeId {
        if clauses.len() == 1 {
            clauses[0]
        } else {
            self.tree.parent_of(kind, clauses)
        }
    }

    /// `ModClause`: `Modifiers() Clause()`.
    fn modified_clause(&mut self, field: &[u16]) -> Result<NodeId, Failure> {
        let modifier = match self.peek(1)? {
            TokenKind::Plus => Some(super::Modifier::Req),
            TokenKind::Minus | TokenKind::Not => Some(super::Modifier::Not),
            _ => None,
        };
        if modifier.is_some() {
            self.consume_any()?;
        }
        let clause = self.clause(field)?;
        Ok(match modifier {
            Some(modifier) => self.tree.parent_of(Kind::Modifier(modifier), &[clause]),
            None => clause,
        })
    }

    /// `LOOKAHEAD(3)` of `Clause`: a term, then `:` or `=` and the start of
    /// a `Term`, or a comparison and its operand.
    fn field_lookahead(&mut self) -> Result<bool, Failure> {
        if self.peek(1)? != TokenKind::Term {
            return Ok(false);
        }
        Ok(match self.peek(2)? {
            TokenKind::Colon | TokenKind::Equal => matches!(
                self.peek(3)?,
                TokenKind::Term
                    | TokenKind::RegexpTerm
                    | TokenKind::Number
                    | TokenKind::RangeInStart
                    | TokenKind::RangeExStart
                    | TokenKind::Quoted
            ),
            TokenKind::LessThan
            | TokenKind::LessThanEq
            | TokenKind::MoreThan
            | TokenKind::MoreThanEq => matches!(
                self.peek(3)?,
                TokenKind::Quoted | TokenKind::Term | TokenKind::Number
            ),
            _ => false,
        })
    }

    /// `Clause`.
    fn clause(&mut self, default_field: &[u16]) -> Result<NodeId, Failure> {
        let mut boost = None;
        let mut group = false;
        let query;
        if self.field_lookahead()? {
            let field_token = self.consume(TokenKind::Term)?;
            match self.peek(1)? {
                TokenKind::Colon | TokenKind::Equal => {
                    self.consume_any()?;
                    let field = discard_escape_char(self.image(field_token))?.units;
                    query = self.term(&field)?;
                }
                TokenKind::LessThan
                | TokenKind::LessThanEq
                | TokenKind::MoreThan
                | TokenKind::MoreThanEq => {
                    let operator = self.consume_any()?.kind;
                    let field = discard_escape_char(self.image(field_token))?.units;
                    let operand = match self.peek(1)? {
                        TokenKind::Term | TokenKind::Quoted | TokenKind::Number => {
                            self.consume_any()?
                        }
                        _ => return Err(Failure::Parse),
                    };
                    let mut image = self.image(operand);
                    if operand.kind == TokenKind::Quoted {
                        image = &image[1..image.len() - 1];
                    }
                    let open = Text::plain(vec![u16::from(b'*')]);
                    let bound = discard_escape_char(image)?;
                    let (lower, upper, lower_inclusive, upper_inclusive) = match operator {
                        TokenKind::LessThan => (open, bound, true, false),
                        TokenKind::LessThanEq => (open, bound, true, true),
                        TokenKind::MoreThan => (bound, open, false, true),
                        _ => (bound, open, true, true),
                    };
                    query = self.range(&field, lower, upper, lower_inclusive, upper_inclusive);
                }
                _ => return Err(Failure::Parse),
            }
        } else {
            let start = self.peek(1)?;
            if !matches!(
                start,
                TokenKind::LParen
                    | TokenKind::Quoted
                    | TokenKind::Term
                    | TokenKind::RegexpTerm
                    | TokenKind::RangeInStart
                    | TokenKind::RangeExStart
                    | TokenKind::Number
            ) {
                return Err(Failure::Parse);
            }
            let mut field = default_field.to_vec();
            // `LOOKAHEAD(2)`: a field name and `:` or `=`.
            if self.peek(1)? == TokenKind::Term
                && matches!(self.peek(2)?, TokenKind::Colon | TokenKind::Equal)
            {
                let field_token = self.consume(TokenKind::Term)?;
                self.consume_any()?;
                field = discard_escape_char(self.image(field_token))?.units;
            }
            if self.peek(1)? == TokenKind::LParen {
                self.consume(TokenKind::LParen)?;
                self.depth += 1;
                if self.depth > self.nesting_limit {
                    return Err(Failure::TooDeep(self.nesting_limit));
                }
                let inner = self.query(&field)?;
                self.depth -= 1;
                self.consume(TokenKind::RParen)?;
                if self.peek(1)? == TokenKind::Carat {
                    self.consume(TokenKind::Carat)?;
                    boost = Some(self.consume(TokenKind::Number)?);
                }
                group = true;
                query = inner;
            } else if matches!(
                self.peek(1)?,
                TokenKind::Quoted
                    | TokenKind::Term
                    | TokenKind::RegexpTerm
                    | TokenKind::RangeInStart
                    | TokenKind::RangeExStart
                    | TokenKind::Number
            ) {
                query = self.term(&field)?;
            } else {
                return Err(Failure::Parse);
            }
        }
        let mut query = query;
        if let Some(boost) = boost {
            query = self.boosted(query, boost);
        }
        if group {
            query = self.tree.parent_of(Kind::Group, &[query]);
        }
        Ok(query)
    }

    /// `new BoostQueryNode(q, Float.valueOf(boost.image))`; a `NUMBER`
    /// always parses.
    fn boosted(&mut self, query: NodeId, boost: Token) -> NodeId {
        let image = String::from_utf16_lossy(self.image(boost));
        match parse_float(&image) {
            Ok(value) => self.tree.parent_of(Kind::Boost(value), &[query]),
            Err(_) => query,
        }
    }

    /// A `TermRangeQueryNode` over two new field nodes.
    fn range(
        &mut self,
        field: &[u16],
        lower: Text,
        upper: Text,
        lower_inclusive: bool,
        upper_inclusive: bool,
    ) -> NodeId {
        let lower = self.tree.new_node(Kind::Field, field.to_vec(), lower);
        let upper = self.tree.new_node(Kind::Field, field.to_vec(), upper);
        self.tree.parent_of(
            Kind::TermRange(lower_inclusive, upper_inclusive),
            &[lower, upper],
        )
    }

    /// `Term`.
    fn term(&mut self, field: &[u16]) -> Result<NodeId, Failure> {
        let mut boost = None;
        let query;
        match self.peek(1)? {
            TokenKind::Term | TokenKind::RegexpTerm | TokenKind::Number => {
                let term = self.consume_any()?;
                let mut node = None;
                if term.kind == TokenKind::Term {
                    let text = discard_escape_char(self.image(term))?;
                    node = Some(self.tree.new_node(Kind::Field, field.to_vec(), text));
                }
                let mut fuzzy_slop = None;
                if self.peek(1)? == TokenKind::FuzzySlop {
                    fuzzy_slop = Some(self.consume(TokenKind::FuzzySlop)?);
                }
                if self.peek(1)? == TokenKind::Carat {
                    self.consume(TokenKind::Carat)?;
                    boost = Some(self.consume(TokenKind::Number)?);
                    if self.peek(1)? == TokenKind::FuzzySlop {
                        fuzzy_slop = Some(self.consume(TokenKind::FuzzySlop)?);
                    }
                }
                if let Some(slop) = fuzzy_slop {
                    let digits = String::from_utf16_lossy(&self.image(slop)[1..]);
                    // `FuzzyQuery.defaultMinSimilarity` when the digits are absent.
                    let similarity = parse_float(&digits).unwrap_or(2.0);
                    #[expect(
                        clippy::float_cmp,
                        clippy::cast_precision_loss,
                        reason = "Java compares the float with its int conversion"
                    )]
                    let fractional = similarity >= 1.0 && similarity != (similarity as i32) as f32;
                    if similarity < 0.0 || fractional {
                        return Err(Failure::Parse);
                    }
                    let text = discard_escape_char(self.image(term))?;
                    node = Some(self.tree.new_node(
                        Kind::Fuzzy(similarity, 0),
                        field.to_vec(),
                        text,
                    ));
                } else if term.kind == TokenKind::RegexpTerm {
                    let image = self.image(term);
                    let expression = Text::plain(image[1..image.len() - 1].to_vec());
                    node = Some(self.tree.new_node(Kind::Regexp, field.to_vec(), expression));
                }
                // A bare `NUMBER` has no node; only `Boost` lexes one.
                query = node.ok_or(Failure::Parse)?;
            }
            TokenKind::RangeInStart | TokenKind::RangeExStart => {
                let lower_inclusive = self.consume_any()?.kind == TokenKind::RangeInStart;
                let lower = self.range_bound()?;
                if self.peek(1)? == TokenKind::RangeTo {
                    self.consume(TokenKind::RangeTo)?;
                }
                let upper = self.range_bound()?;
                let upper_inclusive = match self.peek(1)? {
                    TokenKind::RangeInEnd => true,
                    TokenKind::RangeExEnd => false,
                    _ => return Err(Failure::Parse),
                };
                self.consume_any()?;
                if self.peek(1)? == TokenKind::Carat {
                    self.consume(TokenKind::Carat)?;
                    boost = Some(self.consume(TokenKind::Number)?);
                }
                let lower = discard_escape_char(self.unquoted(lower))?;
                let upper = discard_escape_char(self.unquoted(upper))?;
                query = self.range(field, lower, upper, lower_inclusive, upper_inclusive);
            }
            TokenKind::Quoted => {
                let term = self.consume(TokenKind::Quoted)?;
                let image = self.image(term);
                let text = discard_escape_char(&image[1..image.len() - 1])?;
                let mut node = self.tree.new_node(Kind::Quoted, field.to_vec(), text);
                let mut fuzzy_slop = None;
                if self.peek(1)? == TokenKind::FuzzySlop {
                    fuzzy_slop = Some(self.consume(TokenKind::FuzzySlop)?);
                }
                if self.peek(1)? == TokenKind::Carat {
                    self.consume(TokenKind::Carat)?;
                    boost = Some(self.consume(TokenKind::Number)?);
                }
                if let Some(slop) = fuzzy_slop {
                    let digits = String::from_utf16_lossy(&self.image(slop)[1..]);
                    // `Float.valueOf(...).intValue()`; no digits throws and
                    // leaves the phrase without a slop node.
                    if let Ok(value) = parse_float(&digits) {
                        node = self.tree.parent_of(Kind::Slop(value as i32), &[node]);
                    }
                }
                query = node;
            }
            _ => return Err(Failure::Parse),
        }
        Ok(match boost {
            Some(boost) => self.boosted(query, boost),
            None => query,
        })
    }

    /// A range bound: `RANGE_GOOP` or `RANGE_QUOTED`.
    fn range_bound(&mut self) -> Result<Token, Failure> {
        match self.peek(1)? {
            TokenKind::RangeGoop | TokenKind::RangeQuoted => self.consume_any(),
            _ => Err(Failure::Parse),
        }
    }

    /// A bound's image, its quotes removed when it is `RANGE_QUOTED`.
    fn unquoted(&self, token: Token) -> &[u16] {
        let image = self.image(token);
        if token.kind == TokenKind::RangeQuoted {
            &image[1..image.len() - 1]
        } else {
            image
        }
    }
}

/// `EscapeQuerySyntaxImpl.discardEscapeChar`: backslash escapes resolved,
/// each remembered, and `\uXXXX` read as its unit (not remembered).
fn discard_escape_char(input: &[u16]) -> Result<Text, Failure> {
    let mut units = Vec::with_capacity(input.len());
    let mut escaped = Vec::with_capacity(input.len());
    let mut last_was_escape = false;
    let mut multiplier = 0u32;
    let mut code_point = 0u32;
    for &unit in input {
        if multiplier > 0 {
            let digit = char::from_u32(u32::from(unit))
                .and_then(|character| character.to_digit(16))
                .filter(|_| unit < 0x80)
                .ok_or(Failure::Parse)?;
            code_point += digit * multiplier;
            multiplier >>= 4;
            if multiplier == 0 {
                units.push(code_point as u16);
                escaped.push(false);
                code_point = 0;
            }
        } else if last_was_escape {
            if unit == u16::from(b'u') {
                multiplier = 16 * 16 * 16;
            } else {
                units.push(unit);
                escaped.push(true);
            }
            last_was_escape = false;
        } else if unit == BACKSLASH {
            last_was_escape = true;
        } else {
            units.push(unit);
            escaped.push(false);
        }
    }
    if multiplier > 0 || last_was_escape {
        return Err(Failure::Parse);
    }
    Ok(Text {
        units,
        escaped: Some(escaped),
    })
}
