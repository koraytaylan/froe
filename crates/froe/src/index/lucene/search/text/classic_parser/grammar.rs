//! The classic `QueryParser`'s `JavaCC` grammar
//! (`queryparser/classic/QueryParser.jj` and the `QueryParser.java` and
//! `ParseException.java` generated from it, Lucene 4.7.2,
//! Apache-licensed).
//!
//! Tokens are made when the grammar asks the token manager (the parent
//! module) for them, and the grammar's actions run as it goes, so whichever
//! of a lexical error, a syntax error and an action's exception comes first
//! in Java comes first here.
//!
//! The generated parser's error bookkeeping is ported as it is: the
//! `jj_la1` generations, the one syntactic lookahead of `Clause` and its
//! rescan, and `jj_add_error_token`, whose search for an equal entry adds a
//! duplicate rather than a new one — which is why `Was expecting one of:`
//! can list `<TERM>` twice.

use super::build::{self, Bare, Builder, Clauses, Conjunction, Modifier};
use super::{
    AND, BAREOPER, CARAT, COLON, EOF, FUZZY_SLOP, Failure, LPAREN, LexState, Lexer, MINUS, NOT,
    NUMBER, OR, PLUS, PREFIXTERM, QUOTED, RANGE_GOOP, RANGE_QUOTED, RANGE_TO, RANGEEX_END,
    RANGEEX_START, RANGEIN_END, RANGEIN_START, REGEXPTERM, RPAREN, STAR, TERM, Token, WILDTERM,
    add_escapes,
};
use crate::index::lucene::search::api::Query;

/// `QueryParserConstants.tokenImage`.
const TOKEN_IMAGE: [&str; 33] = [
    "<EOF>",
    "<_NUM_CHAR>",
    "<_ESCAPED_CHAR>",
    "<_TERM_START_CHAR>",
    "<_TERM_CHAR>",
    "<_WHITESPACE>",
    "<_QUOTED_CHAR>",
    "<token of kind 7>",
    "<AND>",
    "<OR>",
    "<NOT>",
    "\"+\"",
    "\"-\"",
    "<BAREOPER>",
    "\"(\"",
    "\")\"",
    "\":\"",
    "\"*\"",
    "\"^\"",
    "<QUOTED>",
    "<TERM>",
    "<FUZZY_SLOP>",
    "<PREFIXTERM>",
    "<WILDTERM>",
    "<REGEXPTERM>",
    "\"[\"",
    "\"{\"",
    "<NUMBER>",
    "\"TO\"",
    "\"]\"",
    "\"}\"",
    "<RANGE_QUOTED>",
    "<RANGE_GOOP>",
];

/// `jj_la1_0` and `jj_la1_1` together: the kinds each of the 21 choice
/// points accepts, as a bit per kind.
const LA1_MASKS: [u64; 21] = [
    0x300,
    0x300,
    0x1c00,
    0x1c00,
    0xfda_7f00,
    0x12_0000,
    0x4_0000,
    0xfda_6000,
    0x9d2_2000,
    0x20_0000,
    0x20_0000,
    0x4_0000,
    0x600_0000,
    0x1_8000_0000,
    0x1000_0000,
    0x1_8000_0000,
    0x6000_0000,
    0x4_0000,
    0x20_0000,
    0x4_0000,
    0xfda_2000,
];

/// `JJCalls`: one pending syntactic lookahead.
#[derive(Clone, Copy)]
struct Call {
    generation: i64,
    first: usize,
    arg: i32,
}

/// How a lookahead scan stopped early.
enum Stop {
    /// `LookaheadSuccess`.
    Success,
    /// An exception while making a token.
    Failed(Failure),
}

impl From<Failure> for Stop {
    fn from(failure: Failure) -> Self {
        Self::Failed(failure)
    }
}

/// One `Query` production in progress.
struct Level {
    /// The field its clauses default to.
    field: Vec<u16>,
    /// The clauses so far.
    clauses: Clauses,
    /// Whether the first clause has been added.
    started: bool,
    /// `firstQuery != null`: the first clause had no modifier and built a
    /// query.
    bare_first: bool,
    /// What introduced the clause being parsed.
    conjunction: Conjunction,
    /// Its modifier.
    modifier: Modifier,
}

impl Level {
    /// A production that has read nothing yet.
    const fn new(field: Vec<u16>) -> Self {
        Self {
            field,
            clauses: Vec::new(),
            started: false,
            bare_first: false,
            conjunction: Conjunction::None,
            modifier: Modifier::None,
        }
    }

    /// `addClause` of the clause just parsed.
    fn add(&mut self, query: Option<Query>) {
        if !self.started {
            self.started = true;
            self.bare_first = self.modifier == Modifier::None && query.is_some();
        }
        build::add_clause(&mut self.clauses, self.conjunction, self.modifier, query);
    }

    /// The production's query: its single bare clause, or the clauses'
    /// `BooleanQuery`.
    fn finish(mut self, max_clause_count: usize) -> Result<Option<Query>, Failure> {
        if self.clauses.len() == 1 && self.bare_first {
            return Ok(self.clauses.pop().map(|(query, _)| query));
        }
        build::boolean_query(self.clauses, max_clause_count)
    }
}

/// The generated `QueryParser`, with `QueryParserBase`'s actions.
pub(super) struct Parser<'a> {
    lexer: Lexer<'a>,
    /// Every token made, in order: Java's linked list. The first is the
    /// parser's initial `new Token()`.
    tokens: Vec<Token>,
    /// `token`: the last consumed.
    token: usize,
    jj_gen: i64,
    jj_la1: [i64; 21],
    calls: Vec<Call>,
    jj_la: i32,
    scan_position: usize,
    last_position: usize,
    rescan: bool,
    expected: Vec<Vec<u8>>,
    jj_kind: Option<u8>,
    last_tokens: [u8; 100],
    end_position: usize,
    builder: Builder<'a>,
    depth: usize,
    nesting_limit: usize,
}

impl<'a> Parser<'a> {
    /// A parser over `text`.
    pub(super) fn new(text: &'a [u16], builder: Builder<'a>, nesting_limit: usize) -> Self {
        Self {
            lexer: Lexer {
                text,
                position: 0,
                state: LexState::Default,
            },
            tokens: vec![Token {
                kind: EOF,
                start: 0,
                end: 0,
            }],
            token: 0,
            jj_gen: 0,
            jj_la1: [-1; 21],
            calls: vec![Call {
                generation: 0,
                first: 0,
                arg: 0,
            }],
            jj_la: 0,
            scan_position: 0,
            last_position: 0,
            rescan: false,
            expected: Vec::new(),
            jj_kind: None,
            last_tokens: [0; 100],
            end_position: 0,
            builder,
            depth: 0,
            nesting_limit,
        }
    }

    /// The token after `index`, made now if it has not been.
    fn next_of(&mut self, index: usize) -> Result<usize, Failure> {
        if index + 1 == self.tokens.len() {
            let token = self.lexer.next_token()?;
            self.tokens.push(token);
        }
        Ok(index + 1)
    }

    /// `jj_ntk`: the next token's kind.
    fn ntk(&mut self) -> Result<u8, Failure> {
        let next = self.next_of(self.token)?;
        Ok(self.tokens[next].kind)
    }

    /// `jj_consume_token(kind)`; `None` is the `-1` every unmatched
    /// choice consumes to throw.
    fn consume(&mut self, kind: Option<u8>) -> Result<Token, Failure> {
        let old = self.token;
        self.token = self.next_of(self.token)?;
        if Some(self.tokens[self.token].kind) == kind {
            self.jj_gen += 1;
            // `jj_gc` only forgets the first token of lookaheads no rescan
            // reads again.
            return Ok(self.tokens[self.token]);
        }
        self.token = old;
        self.jj_kind = kind;
        Err(self.parse_exception())
    }

    /// `jj_la1[index] = jj_gen`.
    fn mark(&mut self, index: usize) {
        self.jj_la1[index] = self.jj_gen;
    }

    /// The image of a consumed token.
    fn image(&self, token: Token) -> &'a [u16] {
        &self.lexer.text[token.start..token.end]
    }

    // -----------------------------------------------------------------
    // The grammar.

    /// `Conjunction()`.
    fn conjunction(&mut self) -> Result<Conjunction, Failure> {
        match self.ntk()? {
            AND => {
                self.consume(Some(AND))?;
                Ok(Conjunction::And)
            }
            OR => {
                self.consume(Some(OR))?;
                Ok(Conjunction::Or)
            }
            _ => {
                self.mark(1);
                Ok(Conjunction::None)
            }
        }
    }

    /// `Modifiers()`.
    fn modifiers(&mut self) -> Result<Modifier, Failure> {
        let kind = self.ntk()?;
        match kind {
            PLUS | MINUS | NOT => {
                self.consume(Some(kind))?;
                Ok(if kind == PLUS {
                    Modifier::Req
                } else {
                    Modifier::Not
                })
            }
            _ => {
                self.mark(3);
                Ok(Modifier::None)
            }
        }
    }

    /// `TopLevelQuery(field)`: a `Query` and the end of the text.
    pub(super) fn top_level_query(&mut self, field: &[u16]) -> Result<Option<Query>, Failure> {
        let query = self.query(field)?;
        self.consume(Some(EOF))?;
        Ok(query)
    }

    /// `Query(field)`: clauses until none can start; a single clause
    /// without a modifier is returned as it is. `Clause` recurses into
    /// `Query` through parentheses; the productions open at once are kept
    /// on the heap, so only the nesting bound limits the depth.
    fn query(&mut self, field: &[u16]) -> Result<Option<Query>, Failure> {
        let mut levels = vec![Level::new(field.to_vec())];
        loop {
            let started = levels.last().is_some_and(|level| level.started);
            let (conjunction, modifier) = if !started {
                (Conjunction::None, self.modifiers()?)
            } else if matches!(
                self.ntk()?,
                AND | OR
                    | NOT
                    | PLUS
                    | MINUS
                    | BAREOPER
                    | LPAREN
                    | STAR
                    | QUOTED
                    | TERM
                    | PREFIXTERM
                    | WILDTERM
                    | REGEXPTERM
                    | RANGEIN_START
                    | RANGEEX_START
                    | NUMBER
            ) {
                (self.conjunction()?, self.modifiers()?)
            } else {
                self.mark(4);
                let Some(level) = levels.pop() else {
                    return Ok(None);
                };
                let query = level.finish(self.builder.max_clause_count)?;
                let Some(parent) = levels.last_mut() else {
                    return Ok(query);
                };
                // Back in the parent's `Clause`, after `"(" Query`.
                self.depth -= 1;
                self.consume(Some(RPAREN))?;
                let mut boost = None;
                if self.ntk()? == CARAT {
                    self.consume(Some(CARAT))?;
                    boost = Some(self.consume(Some(NUMBER))?);
                } else {
                    self.mark(6);
                }
                parent.add(build::handle_boost(
                    query,
                    boost.map(|token| self.image(token)),
                ));
                continue;
            };
            // `Clause(field)`.
            let Some(level) = levels.last_mut() else {
                return Ok(None);
            };
            level.conjunction = conjunction;
            level.modifier = modifier;
            let field = self.clause_field(&level.field)?;
            match self.ntk()? {
                BAREOPER | STAR | QUOTED | TERM | PREFIXTERM | WILDTERM | REGEXPTERM
                | RANGEIN_START | RANGEEX_START | NUMBER => {
                    let query = self.term(&field)?;
                    if let Some(level) = levels.last_mut() {
                        level.add(query);
                    }
                }
                LPAREN => {
                    self.consume(Some(LPAREN))?;
                    self.depth += 1;
                    if self.depth > self.nesting_limit {
                        return Err(Failure::Escaped(super::ClassicParseError::TooDeep {
                            limit: self.nesting_limit,
                        }));
                    }
                    levels.push(Level::new(field));
                }
                _ => {
                    self.mark(7);
                    return Err(self.unexpected());
                }
            }
        }
    }

    /// The optional `field:` that begins a `Clause`, after the syntactic
    /// lookahead: the field its term or group takes.
    fn clause_field(&mut self, field: &[u16]) -> Result<Vec<u16>, Failure> {
        if !self.lookahead()? {
            return Ok(field.to_vec());
        }
        match self.ntk()? {
            TERM => {
                let name = self.consume(Some(TERM))?;
                self.consume(Some(COLON))?;
                build::discard_escape_char(self.image(name))
            }
            STAR => {
                self.consume(Some(STAR))?;
                self.consume(Some(COLON))?;
                Ok(vec![u16::from(b'*')])
            }
            _ => {
                self.mark(5);
                Err(self.unexpected())
            }
        }
    }

    /// `jj_consume_token(-1)`, which no token matches: the
    /// `ParseException` of a choice nothing could take.
    fn unexpected(&mut self) -> Failure {
        match self.consume(None) {
            Err(failure) => failure,
            Ok(_) => self.parse_exception(),
        }
    }

    /// `Term(field)`: a bare term, a range or a phrase, each with its
    /// optional slop and boost.
    fn term(&mut self, field: &[u16]) -> Result<Option<Query>, Failure> {
        let mut boost = None;
        let query = match self.ntk()? {
            RANGEIN_START | RANGEEX_START => {
                let (query, range_boost) = self.range(field)?;
                boost = range_boost;
                Some(query)
            }
            QUOTED => {
                let term = self.consume(Some(QUOTED))?;
                let mut slop = None;
                if self.ntk()? == FUZZY_SLOP {
                    slop = Some(self.consume(Some(FUZZY_SLOP))?);
                } else {
                    self.mark(18);
                }
                if self.ntk()? == CARAT {
                    self.consume(Some(CARAT))?;
                    boost = Some(self.consume(Some(NUMBER))?);
                } else {
                    self.mark(19);
                }
                let slop = slop.map(|token| self.image(token));
                self.builder.quoted_term(field, self.image(term), slop)?
            }
            kind => {
                let bare = match kind {
                    STAR | WILDTERM => Bare::Wildcard,
                    PREFIXTERM => Bare::Prefix,
                    REGEXPTERM => Bare::Regexp,
                    _ => Bare::Plain,
                };
                let term = self.consume(Some(kind))?;
                let mut image = self.image(term);
                if kind == BAREOPER {
                    image = &image[..1];
                }
                let mut slop = None;
                if self.ntk()? == FUZZY_SLOP {
                    slop = Some(self.consume(Some(FUZZY_SLOP))?);
                } else {
                    self.mark(9);
                }
                if self.ntk()? == CARAT {
                    self.consume(Some(CARAT))?;
                    boost = Some(self.consume(Some(NUMBER))?);
                    if self.ntk()? == FUZZY_SLOP {
                        slop = Some(self.consume(Some(FUZZY_SLOP))?);
                    } else {
                        self.mark(10);
                    }
                } else {
                    self.mark(11);
                }
                let slop = slop.map(|token| self.image(token));
                self.builder.bare_token(field, image, bare, slop)?
            }
        };
        Ok(build::handle_boost(
            query,
            boost.map(|token| self.image(token)),
        ))
    }

    /// The range branch of `Term`: `[` or `{`, two endpoints with an
    /// optional `TO`, `]` or `}`, and an optional boost.
    fn range(&mut self, field: &[u16]) -> Result<(Query, Option<Token>), Failure> {
        let include_lower = self.ntk()? == RANGEIN_START;
        let start = if include_lower {
            RANGEIN_START
        } else {
            RANGEEX_START
        };
        self.consume(Some(start))?;
        let lower = self.range_part(13)?;
        if self.ntk()? == RANGE_TO {
            self.consume(Some(RANGE_TO))?;
        } else {
            self.mark(14);
        }
        let upper = self.range_part(15)?;
        let include_upper = match self.ntk()? {
            RANGEIN_END => {
                self.consume(Some(RANGEIN_END))?;
                true
            }
            RANGEEX_END => {
                self.consume(Some(RANGEEX_END))?;
                false
            }
            _ => {
                self.mark(16);
                return Err(self.unexpected());
            }
        };
        let mut boost = None;
        if self.ntk()? == CARAT {
            self.consume(Some(CARAT))?;
            boost = Some(self.consume(Some(NUMBER))?);
        } else {
            self.mark(17);
        }
        // A quoted endpoint loses its quotes and is never open; an
        // unquoted `*` is open. Both are unescaped, the lower first.
        let endpoint = |token: Token| -> Result<Option<Vec<u16>>, Failure> {
            let image = self.image(token);
            if token.kind == RANGE_QUOTED {
                build::discard_escape_char(&image[1..image.len() - 1]).map(Some)
            } else if image == [u16::from(b'*')] {
                Ok(None)
            } else {
                build::discard_escape_char(image).map(Some)
            }
        };
        let lower = endpoint(lower)?;
        let upper = endpoint(upper)?;
        let query = Builder::range_query(
            field,
            lower.as_deref(),
            upper.as_deref(),
            include_lower,
            include_upper,
        );
        Ok((query, boost))
    }

    /// One range endpoint: `RANGE_GOOP` or `RANGE_QUOTED`.
    fn range_part(&mut self, choice: usize) -> Result<Token, Failure> {
        let kind = self.ntk()?;
        if kind == RANGE_GOOP || kind == RANGE_QUOTED {
            return self.consume(Some(kind));
        }
        self.mark(choice);
        self.consume(None)
    }

    // -----------------------------------------------------------------
    // The syntactic lookahead and the error message.

    /// `jj_2_1(2)`: whether `<TERM> ":"` or `"*" ":"` comes next.
    fn lookahead(&mut self) -> Result<bool, Failure> {
        self.jj_la = 2;
        self.scan_position = self.token;
        self.last_position = self.token;
        let outcome = match self.lookahead_body() {
            Ok(failed) => Ok(!failed),
            Err(Stop::Success) => Ok(true),
            Err(Stop::Failed(failure)) => Err(failure),
        };
        self.save(2);
        outcome
    }

    /// `jj_3_1`: true when neither alternative matches.
    fn lookahead_body(&mut self) -> Result<bool, Stop> {
        let saved = self.scan_position;
        if self.scan_token(TERM)? || self.scan_token(COLON)? {
            self.scan_position = saved;
            if self.scan_token(STAR)? || self.scan_token(COLON)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// `jj_scan_token(kind)`: true on a mismatch.
    fn scan_token(&mut self, kind: u8) -> Result<bool, Stop> {
        if self.scan_position == self.last_position {
            self.jj_la -= 1;
            self.scan_position = self.next_of(self.scan_position)?;
            self.last_position = self.scan_position;
        } else {
            self.scan_position += 1;
        }
        if self.rescan && self.scan_position >= self.token {
            self.add_error_token(kind, self.scan_position - self.token);
        }
        if self.tokens[self.scan_position].kind != kind {
            return Ok(true);
        }
        if self.jj_la == 0 && self.scan_position == self.last_position {
            return Err(Stop::Success);
        }
        Ok(false)
    }

    /// `jj_save(0, xla)`.
    fn save(&mut self, xla: i32) {
        let mut index = 0;
        while self.calls[index].generation > self.jj_gen {
            if index + 1 == self.calls.len() {
                self.calls.push(Call {
                    generation: 0,
                    first: 0,
                    arg: 0,
                });
                index += 1;
                break;
            }
            index += 1;
        }
        self.calls[index] = Call {
            generation: self.jj_gen + i64::from(xla - self.jj_la),
            first: self.token,
            arg: xla,
        };
    }

    /// `jj_add_error_token(kind, pos)`.
    fn add_error_token(&mut self, kind: u8, position: usize) {
        if position >= 100 {
            return;
        }
        if position == self.end_position + 1 {
            self.last_tokens[self.end_position] = kind;
            self.end_position += 1;
        } else if self.end_position != 0 {
            let entry = self.last_tokens[..self.end_position].to_vec();
            // Added only beside an equal entry, as the generated loop does.
            if self.expected.contains(&entry) {
                self.expected.push(entry);
            }
            if position != 0 {
                self.end_position = position;
                self.last_tokens[position - 1] = kind;
            }
        }
    }

    /// `jj_rescan_token()`: every pending lookahead scanned again,
    /// recording what it expected.
    fn rescan_lookaheads(&mut self) -> Result<(), Failure> {
        self.rescan = true;
        for index in 0..self.calls.len() {
            let call = self.calls[index];
            if call.generation > self.jj_gen {
                self.jj_la = call.arg;
                self.scan_position = call.first;
                self.last_position = call.first;
                match self.lookahead_body() {
                    Ok(_) => {}
                    Err(Stop::Success) => break,
                    Err(Stop::Failed(failure)) => {
                        self.rescan = false;
                        return Err(failure);
                    }
                }
            }
        }
        self.rescan = false;
        Ok(())
    }

    /// `generateParseException()`, and the message `ParseException`
    /// builds from it with the image's line separator, `\n`.
    fn parse_exception(&mut self) -> Failure {
        self.expected.clear();
        let mut kinds = [false; 33];
        if let Some(kind) = self.jj_kind.take() {
            kinds[usize::from(kind)] = true;
        }
        for (choice, &generation) in self.jj_la1.iter().enumerate() {
            if generation == self.jj_gen {
                for (kind, flag) in kinds.iter_mut().enumerate() {
                    if LA1_MASKS[choice] & (1 << kind) != 0 {
                        *flag = true;
                    }
                }
            }
        }
        for (kind, &flag) in kinds.iter().enumerate() {
            if flag {
                self.expected.push(vec![u8::try_from(kind).unwrap_or(0)]);
            }
        }
        self.end_position = 0;
        if let Err(failure) = self.rescan_lookaheads() {
            return failure;
        }
        self.add_error_token(0, 0);
        self.message()
    }

    /// `ParseException.initialise(token, expected, tokenImage)`.
    fn message(&self) -> Failure {
        let mut expected: Vec<u16> = Vec::new();
        let mut max_size = 0;
        for sequence in &self.expected {
            max_size = max_size.max(sequence.len());
            for &kind in sequence {
                expected.extend(TOKEN_IMAGE[usize::from(kind)].encode_utf16());
                expected.push(u16::from(b' '));
            }
            if sequence.last() != Some(&EOF) {
                expected.extend("...".encode_utf16());
            }
            expected.extend("\n    ".encode_utf16());
        }
        let mut message: Vec<u16> = "Encountered \"".encode_utf16().collect();
        let next = self.token + 1;
        for (offset, token) in self.tokens[next..].iter().take(max_size).enumerate() {
            if offset != 0 {
                message.push(u16::from(b' '));
            }
            if token.kind == EOF {
                message.extend(TOKEN_IMAGE[0].encode_utf16());
                break;
            }
            message.push(u16::from(b' '));
            message.extend(TOKEN_IMAGE[usize::from(token.kind)].encode_utf16());
            message.extend(" \"".encode_utf16());
            message.extend(add_escapes(&self.lexer.text[token.start..token.end]));
            message.extend(" \"".encode_utf16());
        }
        message
            .extend(format!("\" at line 1, column {}.\n", self.tokens[next].start).encode_utf16());
        if self.expected.len() == 1 {
            message.extend("Was expecting:\n    ".encode_utf16());
        } else {
            message.extend("Was expecting one of:\n    ".encode_utf16());
        }
        message.extend(expected);
        Failure::Parse(message)
    }
}
