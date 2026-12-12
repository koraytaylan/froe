//! Lucene 4.7.2's classic `QueryParser`, which parses the text of
//! `native('lucene', …)` queries with `QueryParserBase`'s `LUCENE_47`
//! defaults, and its `ParseException` texts.
//!
//! QI §6.7 specifies it; task 1351 (`port-the-classic-query-parser`) of
//! plan 0013 ports it from the Apache-licensed
//! `org/apache/lucene/queryparser/classic/` sources of
//! `lucene-queryparser-4.7.2` and `util/QueryBuilder.java` of
//! `lucene-core-4.7.2`, the classes the image's `oak-lucene` 1.90.0 bundle
//! embeds. [`parse`] is what `LucenePropertyIndex.getLuceneRequest` does
//! with a native query that is not `mlt?`, `spellcheck?` or `suggest?`:
//! `new QueryParser(LUCENE_47, "", analyzer).parse(query)`, a
//! `ParseException` rethrown as `new RuntimeException(e)`.
//!
//! * `grammar` — the generated parser, with its `ParseException`
//!   messages;
//! * `build` — the actions: `QueryParserBase` and `createFieldQuery`;
//! * this module — the entry point, what `parse` lets escape, and the
//!   generated token manager (`QueryParserTokenManager`) with its
//!   `TokenMgrError` messages. It is longest match, a tie going to the kind
//!   declared first, over three lexical states: `DEFAULT`, `Boost` after
//!   `^` and `Range` after `[` or `{`.
//!
//! The image's JVM runs under `en_US` and `Etc/UTC` (QI §6.7), which
//! decide only the lower-casing of expanded terms here: a range endpoint is
//! parsed as a date but never converted (`build`).
//!
//! The vectors of `tests/fixtures/lucene-classic-query-parser/` are the
//! image's own `oak-lucene` jar parsing each text in the pinned image.

mod build;
mod grammar;

use crate::index::lucene::analysis::Analyzer;
use crate::index::lucene::analysis::custom::{AnalysisError, JavaException};
use crate::index::lucene::search::api::Query;

/// The bounds [`parse`] works under.
#[allow(dead_code, reason = "the native query of task 1364 is its caller")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ParserLimits {
    /// How deeply parentheses may nest before the text is refused with
    /// `R-query-stack-depth`: `Settings::native_nesting_limit`. Java's
    /// recursive descent overflows its thread stack instead, at a depth
    /// froe cannot know (the image answered 2000 and overflowed at 2250,
    /// QL §13.5).
    pub(crate) nesting_depth: usize,
    /// `BooleanQuery.getMaxClauseCount()`: the image's
    /// `booleanClauseLimit`, 1024 (QI §4.5.2).
    pub(crate) max_clause_count: usize,
}

/// What `QueryParser.parse` lets escape into Oak's `getLuceneRequest`, or
/// why froe refuses to answer.
#[allow(dead_code, reason = "the native query of task 1364 is its caller")]
#[derive(Debug)]
pub(crate) enum ClassicParseError {
    /// The exception, as Oak's caller sees it. A `ParseException` (every
    /// syntax and lexical error, an action's refusal, too many clauses)
    /// arrives as Oak rethrows it: `java.lang.RuntimeException` whose
    /// message is the exception's `toString()`, with it as the cause, and
    /// its own cause under that. Anything else — `RegexpQuery`'s
    /// `IllegalArgumentException`, a custom analyzer's runtime exception —
    /// propagates as it is.
    Java(JavaException),
    /// The definition's custom analyzer did something whose outcome the
    /// consumer JVM decides; its caller refuses by name.
    Refused(AnalysisError),
    /// Parentheses nested deeper than [`ParserLimits::nesting_depth`]:
    /// `R-query-stack-depth`.
    TooDeep {
        /// The bound that was passed.
        limit: usize,
    },
    /// A regular expression past one of froe's bounds on `RegExp`
    /// (`R-query-stack-depth` for its nesting, `R-query-heap` for its
    /// automaton), where the image's JVM would run out of stack or heap.
    Bound {
        /// The refusal rule.
        rule: &'static str,
        /// What was too large.
        message: String,
    },
}

impl std::fmt::Display for ClassicParseError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Java(exception) => write!(formatter, "{exception}"),
            Self::Refused(error) => write!(formatter, "{error}"),
            Self::TooDeep { limit } => write!(
                formatter,
                "R-query-stack-depth: a native Lucene query nested deeper than {limit}"
            ),
            Self::Bound { rule, message } => write!(formatter, "{rule}: {message}"),
        }
    }
}

/// How the parse stopped, before `parse` wraps it.
enum Failure {
    /// A `ParseException`, with its message.
    Parse(Vec<u16>),
    /// A `TokenMgrError`, with its message.
    Lexical(Vec<u16>),
    /// `BooleanQuery.TooManyClauses`.
    TooManyClauses,
    /// Something `parse` does not catch.
    Escaped(ClassicParseError),
}

/// `org.apache.lucene.queryparser.classic.ParseException`.
const PARSE_EXCEPTION: &str = "org.apache.lucene.queryparser.classic.ParseException";

/// [`parse_units`] of a Rust string.
#[allow(dead_code, reason = "the native query of task 1364 is its caller")]
pub(crate) fn parse(
    text: &str,
    analyzer: &Analyzer,
    limits: ParserLimits,
) -> Result<Query, ClassicParseError> {
    let units: Vec<u16> = text.encode_utf16().collect();
    parse_units(&units, analyzer, limits)
}

/// `new QueryParser(Version.LUCENE_47, "", analyzer).parse(text)`, with
/// Oak's `catch (ParseException e) { throw new RuntimeException(e); }`:
/// the query Lucene builds for a Java string's UTF-16 units, or what
/// escapes.
///
/// `analyzer` is the definition's analyzer
/// (`LuceneIndexDefinition.getAnalyzer()`), with its `maxFieldLength` cap.
/// A text that builds nothing is an empty `BooleanQuery`.
#[allow(dead_code, reason = "the native query of task 1364 is its caller")]
pub(crate) fn parse_units(
    text: &[u16],
    analyzer: &Analyzer,
    limits: ParserLimits,
) -> Result<Query, ClassicParseError> {
    let builder = build::Builder {
        analyzer,
        max_clause_count: limits.max_clause_count,
    };
    let mut parser = grammar::Parser::new(text, builder, limits.nesting_depth);
    let (cause, detail) = match parser.top_level_query(&[]) {
        Ok(query) => return Ok(query.unwrap_or_else(build::empty_boolean)),
        Err(Failure::Escaped(error)) => return Err(error),
        Err(Failure::Parse(message)) => (
            JavaException::with_units(PARSE_EXCEPTION, &message),
            message,
        ),
        Err(Failure::Lexical(message)) => (
            JavaException::with_units(
                "org.apache.lucene.queryparser.classic.TokenMgrError",
                &message,
            ),
            message,
        ),
        Err(Failure::TooManyClauses) => (
            JavaException::new(
                "org.apache.lucene.search.BooleanQuery$TooManyClauses",
                format!("maxClauseCount is set to {}", limits.max_clause_count),
            ),
            "too many boolean clauses".encode_utf16().collect(),
        ),
    };
    // `parse` rethrows: "Cannot parse '<query>': <message>", the original
    // as its cause.
    let mut message: Vec<u16> = "Cannot parse '".encode_utf16().collect();
    message.extend_from_slice(text);
    message.extend("': ".encode_utf16());
    message.extend(detail);
    let rethrown = JavaException::with_units(PARSE_EXCEPTION, &message).caused_by(cause);
    Err(ClassicParseError::Java(
        JavaException::with_units("java.lang.RuntimeException", &rethrown.link_units())
            .caused_by(rethrown),
    ))
}

// ---------------------------------------------------------------------------
// The token manager, `QueryParserTokenManager`, which `grammar` drives.

// `QueryParserConstants`: the token kinds.
const EOF: u8 = 0;
const SKIP: u8 = 7;
const AND: u8 = 8;
const OR: u8 = 9;
const NOT: u8 = 10;
const PLUS: u8 = 11;
const MINUS: u8 = 12;
const BAREOPER: u8 = 13;
const LPAREN: u8 = 14;
const RPAREN: u8 = 15;
const COLON: u8 = 16;
const STAR: u8 = 17;
const CARAT: u8 = 18;
const QUOTED: u8 = 19;
const TERM: u8 = 20;
const FUZZY_SLOP: u8 = 21;
const PREFIXTERM: u8 = 22;
const WILDTERM: u8 = 23;
const REGEXPTERM: u8 = 24;
const RANGEIN_START: u8 = 25;
const RANGEEX_START: u8 = 26;
const NUMBER: u8 = 27;
const RANGE_TO: u8 = 28;
const RANGEIN_END: u8 = 29;
const RANGEEX_END: u8 = 30;
const RANGE_QUOTED: u8 = 31;
const RANGE_GOOP: u8 = 32;

/// `curLexState`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LexState {
    Default,
    Boost,
    Range,
}

/// A token: its kind, where its image lies in the text, and so its
/// `beginColumn` (`FastCharStream` counts columns as offsets from 0 and
/// every line as 1).
#[derive(Clone, Copy, Debug)]
struct Token {
    kind: u8,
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

const BACKSLASH: u16 = 0x5c;
const QUOTE: u16 = 0x22;
const SLASH: u16 = 0x2f;
const ASTERISK: u16 = 0x2a;
const QUESTION: u16 = 0x3f;

/// `_WHITESPACE`.
fn is_whitespace(unit: u16) -> bool {
    matches!(unit, 0x20 | 0x09 | 0x0a | 0x0d | 0x3000)
}

/// A `_TERM_START_CHAR` that is not an escape: anything but whitespace
/// and `+-!():^[]"{}~*?\/`.
fn is_term_start(unit: u16) -> bool {
    !is_whitespace(unit)
        && !u8::try_from(unit).is_ok_and(|byte| b"+-!():^[]\"{}~*?\\/".contains(&byte))
}

/// A fixed string.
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

/// One character matching `accept`.
fn scan_one(text: &[u16], start: usize, accept: impl Fn(u16) -> bool) -> Scan {
    match text.get(start) {
        Some(&unit) if accept(unit) => Scan {
            matched: Some(1),
            alive: 1,
            at_eof: false,
        },
        _ => Scan::default(),
    }
}

/// `BAREOPER: ("+" | "-" | "!") <_WHITESPACE>`.
fn scan_bare_operator(text: &[u16], start: usize) -> Scan {
    let operator = |unit: u16| matches!(unit, 0x2b | 0x2d | 0x21);
    match (text.get(start), text.get(start + 1)) {
        (Some(&first), Some(&second)) if operator(first) && is_whitespace(second) => Scan {
            matched: Some(2),
            alive: 2,
            at_eof: false,
        },
        (Some(&first), None) if operator(first) => Scan {
            matched: None,
            alive: 1,
            at_eof: true,
        },
        _ => Scan::default(),
    }
}

/// The run of term characters from `start` (an escape is two of them),
/// with `*` and `?` too when `wild`; the first must be a term start (or a
/// wildcard, when `wild`). The three term patterns read off it:
/// `TERM: <_TERM_START_CHAR> (<_TERM_CHAR>)*`, `PREFIXTERM` and `WILDTERM`.
fn scan_run(text: &[u16], start: usize, wild: bool) -> Scan {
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
        } else if is_term_start(unit)
            || (!first && (unit == 0x2b || unit == 0x2d))
            || (wild && (unit == ASTERISK || unit == QUESTION))
        {
            position += 1;
        } else {
            return scan;
        }
        scan.alive = position - start;
        scan.matched = Some(position - start);
    }
}

/// `PREFIXTERM: ("*") | (<_TERM_START_CHAR> (<_TERM_CHAR>)* "*")`.
fn scan_prefix(text: &[u16], start: usize, term: Scan) -> Scan {
    if text.get(start) == Some(&ASTERISK) {
        return Scan {
            matched: Some(1),
            alive: 1,
            at_eof: false,
        };
    }
    match term.matched {
        Some(length) if text.get(start + length) == Some(&ASTERISK) => Scan {
            matched: Some(length + 1),
            alive: length + 1,
            at_eof: false,
        },
        _ => Scan {
            matched: None,
            ..term
        },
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

/// `NUMBER: (<_NUM_CHAR>)+ ("." (<_NUM_CHAR>)+)?`.
fn scan_number(text: &[u16], start: usize) -> Scan {
    let mut scan = Scan::default();
    let digits = |from: usize| {
        text[from.min(text.len())..]
            .iter()
            .take_while(|unit| (0x30..=0x39).contains(*unit))
            .count()
    };
    let whole = digits(start);
    if whole == 0 {
        scan.at_eof = start >= text.len();
        return scan;
    }
    let mut position = start + whole;
    scan.matched = Some(whole);
    scan.alive = whole;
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

/// `QueryParserTokenManager`.
struct Lexer<'a> {
    text: &'a [u16],
    position: usize,
    state: LexState,
}

impl Lexer<'_> {
    /// `getNextToken()`: an `EOF` token at the end, however often asked.
    fn next_token(&mut self) -> Result<Token, Failure> {
        loop {
            let start = self.position;
            if start >= self.text.len() {
                return Ok(Token {
                    kind: EOF,
                    start,
                    end: start,
                });
            }
            let (kind, length) = self.longest(start)?;
            self.position = start + length;
            match kind {
                SKIP => continue,
                CARAT => self.state = LexState::Boost,
                RANGEIN_START | RANGEEX_START => self.state = LexState::Range,
                NUMBER | RANGEIN_END | RANGEEX_END => self.state = LexState::Default,
                _ => {}
            }
            return Ok(Token {
                kind,
                start,
                end: start + length,
            });
        }
    }

    /// The token at `start`: the longest of the state's patterns, the
    /// first declared on a tie.
    fn longest(&self, start: usize) -> Result<(u8, usize), Failure> {
        let text = self.text;
        let literal = |kind: u8, literal: &[u8]| (kind, scan_literal(text, start, literal));
        let scans: Vec<(u8, Scan)> = match self.state {
            LexState::Default => {
                let term = scan_run(text, start, false);
                vec![
                    (SKIP, scan_one(text, start, is_whitespace)),
                    (
                        AND,
                        either(
                            scan_literal(text, start, b"AND"),
                            scan_literal(text, start, b"&&"),
                        ),
                    ),
                    (
                        OR,
                        either(
                            scan_literal(text, start, b"OR"),
                            scan_literal(text, start, b"||"),
                        ),
                    ),
                    (
                        NOT,
                        either(
                            scan_literal(text, start, b"NOT"),
                            scan_literal(text, start, b"!"),
                        ),
                    ),
                    literal(PLUS, b"+"),
                    literal(MINUS, b"-"),
                    (BAREOPER, scan_bare_operator(text, start)),
                    literal(LPAREN, b"("),
                    literal(RPAREN, b")"),
                    literal(COLON, b":"),
                    literal(STAR, b"*"),
                    literal(CARAT, b"^"),
                    (QUOTED, scan_quoted(text, start)),
                    (TERM, term),
                    (FUZZY_SLOP, fuzzy_slop(text, start)),
                    (PREFIXTERM, scan_prefix(text, start, term)),
                    (WILDTERM, scan_run(text, start, true)),
                    (REGEXPTERM, scan_delimited(text, start, SLASH, false)),
                    literal(RANGEIN_START, b"["),
                    literal(RANGEEX_START, b"{"),
                ]
            }
            LexState::Boost => vec![(NUMBER, scan_number(text, start))],
            LexState::Range => vec![
                (SKIP, scan_one(text, start, is_whitespace)),
                literal(RANGE_TO, b"TO"),
                literal(RANGEIN_END, b"]"),
                literal(RANGEEX_END, b"}"),
                (RANGE_QUOTED, scan_delimited(text, start, QUOTE, true)),
                (RANGE_GOOP, scan_goop(text, start)),
            ],
        };
        let mut best: Option<(u8, usize)> = None;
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
    fn lexical_error(&self, start: usize, scans: &[(u8, Scan)]) -> Failure {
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
        let mut message: Vec<u16> =
            format!("Lexical error at line {line}, column {column}.  Encountered: ")
                .encode_utf16()
                .collect();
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

/// `FUZZY_SLOP: "~" ((<_NUM_CHAR>)+ (("." (<_NUM_CHAR>)+)? (<_TERM_CHAR>)*)
/// | (<_TERM_CHAR>)*)`, which is `"~"` and any run of term characters:
/// digits and `.` are term characters.
fn fuzzy_slop(text: &[u16], start: usize) -> Scan {
    if text.get(start) != Some(&u16::from(b'~')) {
        return Scan::default();
    }
    // The run after `~` may begin with `+` or `-`, which are term
    // characters, so scan it as a continuation.
    let mut position = start + 1;
    let mut scan = Scan {
        matched: Some(1),
        alive: 1,
        at_eof: false,
    };
    loop {
        let Some(&unit) = text.get(position) else {
            scan.at_eof = true;
            return scan;
        };
        if unit == BACKSLASH {
            if position + 1 >= text.len() {
                scan.alive = position + 1 - start;
                scan.at_eof = true;
                return scan;
            }
            position += 2;
        } else if is_term_start(unit) || unit == 0x2b || unit == 0x2d {
            position += 1;
        } else {
            return scan;
        }
        scan.alive = position - start;
        scan.matched = Some(position - start);
    }
}

/// `TokenMgrError.addEscapes`, which `ParseException.add_escapes` repeats.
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

#[cfg(test)]
mod tests;
