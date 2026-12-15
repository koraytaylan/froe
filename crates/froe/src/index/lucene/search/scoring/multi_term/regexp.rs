//! Lucene 4.7.2's `RegExp` with the flags `RegexpQuery` passes
//! (`RegExp.ALL`): the parser, which `oak-lucene` 1.90.0 vendors with an
//! iterative union, intersection and concatenation loop, and the automaton
//! each expression denotes.
//!
//! Ported from the Apache-licensed `util/automaton/{RegExp,BasicAutomata}.java`
//! of `oak-lucene` 1.90.0. The syntax is Lucene's own, not
//! `java.util.regex`: `|` union, `&` intersection, `~` complement, `*` `+`
//! `?` `{n}` `{n,}` `{n,m}` repetition, `[…]` and `[^…]` classes, `.` any
//! code point, `#` the empty language, `@` any string, `"…"` a literal
//! string, `()` the empty string, `<n-m>` a decimal interval and `<name>`
//! a named automaton (which `RegexpQuery`'s provider never has), `\`
//! quoting the next code point. Positions in messages count UTF-16 units,
//! as Java's do.
//!
//! The parser recurses on `(` and `~` as Lucene's does, and repetition
//! operators wrap the expression before them; froe bounds both at
//! [`MAX_NESTING`], so neither parsing, building nor dropping an
//! expression recurses deeper. Runs of one associative operator are kept
//! flat, as `findLeaves` flattens them.

use crate::java_number::parse_int;

use super::automaton::{Dfa, MAX_CODE_POINT, Nfa, TooComplex, code_points_of_units};

/// The deepest `(` or `~` nesting, and the most repetition operators
/// around one expression, froe parses.
pub(crate) const MAX_NESTING: usize = 200;

/// The widest `<min-max>` decimal interval froe compiles.
const MAX_INTERVAL_WIDTH: usize = 256;

/// The Java exception constructing a `RegexpQuery` throws.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RegexpError {
    /// `IllegalArgumentException`, with its message (`None` for Lucene's
    /// message-less `makeInterval` refusal).
    IllegalArgument(Option<String>),
    /// `NumberFormatException` from a repetition count, with its message.
    NumberFormat(String),
    /// Nesting past [`MAX_NESTING`]: froe's bound, not a Java exception.
    TooDeep,
    /// An automaton past the state budget: froe's bound, not a Java
    /// exception.
    TooComplex,
}

impl std::fmt::Display for RegexpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::IllegalArgument(Some(message)) | Self::NumberFormat(message) => {
                f.write_str(message)
            }
            Self::IllegalArgument(None) => f.write_str("null"),
            Self::TooDeep => write!(f, "regular expression nested deeper than {MAX_NESTING}"),
            Self::TooComplex => f.write_str("regular expression automaton too large"),
        }
    }
}

impl From<TooComplex> for RegexpError {
    fn from(_: TooComplex) -> Self {
        Self::TooComplex
    }
}

fn illegal(message: String) -> RegexpError {
    RegexpError::IllegalArgument(Some(message))
}

/// A parsed expression: `RegExp`'s kinds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Expression {
    /// `exp1|exp2|…`.
    Union(Vec<Expression>),
    /// `exp1 exp2 …`, adjacent literals folded as `makeConcatenation`
    /// folds them.
    Concatenation(Vec<Expression>),
    /// `exp1&exp2&…`.
    Intersection(Vec<Expression>),
    /// `exp?`.
    Optional(Box<Expression>),
    /// `exp*`.
    Repeat(Box<Expression>),
    /// `exp{min,}` and `exp+`.
    RepeatAtLeast(Box<Expression>, i32),
    /// `exp{min,max}` and `exp{n}`.
    RepeatBetween(Box<Expression>, i32, i32),
    /// `~exp`.
    Complement(Box<Expression>),
    /// One code point.
    Char(u32),
    /// `[from-to]`.
    CharRange(u32, u32),
    /// `.`.
    AnyChar,
    /// `#`.
    Empty,
    /// A literal string, as UTF-16 units.
    String(Vec<u16>),
    /// `@`.
    AnyString,
    /// `<name>`.
    Automaton(Vec<u16>),
    /// `<min-max>` with its digit count (0: any number of leading zeros).
    Interval {
        /// The smaller bound.
        min: i32,
        /// The larger bound.
        max: i32,
        /// The fixed width, or 0.
        digits: usize,
    },
}

/// `new RegExp(text, RegExp.ALL)`.
pub(crate) fn parse(text: &[u16]) -> Result<Expression, RegexpError> {
    if text.is_empty() {
        return Ok(Expression::String(Vec::new()));
    }
    let mut parser = Parser {
        text,
        position: 0,
        depth: 0,
    };
    let expression = parser.union()?.expression;
    if parser.position < text.len() {
        return Err(illegal(format!(
            "end-of-string expected at position {}",
            parser.position
        )));
    }
    Ok(expression)
}

/// An expression and the depth of its tree, flat runs not counted.
struct Parsed {
    expression: Expression,
    depth: usize,
}

impl Parsed {
    fn leaf(expression: Expression) -> Self {
        Self {
            expression,
            depth: 0,
        }
    }

    /// A flat run of one associative operator.
    fn flat(operands: Vec<Self>, make: fn(Vec<Expression>) -> Expression) -> Self {
        let depth = operands
            .iter()
            .map(|operand| operand.depth)
            .max()
            .unwrap_or(0);
        let expression = make(
            operands
                .into_iter()
                .map(|operand| operand.expression)
                .collect(),
        );
        Self { expression, depth }
    }
}

/// The parser's state: the text, the position in UTF-16 units, and the
/// current `(`/`~` nesting.
struct Parser<'t> {
    text: &'t [u16],
    position: usize,
    depth: usize,
}

impl Parser<'_> {
    /// `b.codePointAt(pos)` and its length in units.
    fn code_point_at(&self, position: usize) -> (u32, usize) {
        let end = (position + 2).min(self.text.len());
        let code_point = code_points_of_units(&self.text[position..end])[0];
        (code_point, if code_point > 0xFFFF { 2 } else { 1 })
    }

    fn more(&self) -> bool {
        self.position < self.text.len()
    }

    /// `peek(s)`: whether the next code point is one of `set`.
    fn peek(&self, set: &str) -> bool {
        self.more()
            && set
                .chars()
                .any(|member| u32::from(member) == self.code_point_at(self.position).0)
    }

    /// `match(c)`: consumes `expected` if it is next.
    fn eat(&mut self, expected: char) -> bool {
        if !self.more() {
            return false;
        }
        let (code_point, length) = self.code_point_at(self.position);
        if code_point == u32::from(expected) {
            self.position += length;
            return true;
        }
        false
    }

    /// `next()`.
    fn next(&mut self) -> Result<u32, RegexpError> {
        if !self.more() {
            return Err(illegal("unexpected end-of-string".to_owned()));
        }
        let (code_point, length) = self.code_point_at(self.position);
        self.position += length;
        Ok(code_point)
    }

    /// Enters one level of `(` or `~` nesting.
    fn descend(&mut self) -> Result<(), RegexpError> {
        self.depth += 1;
        if self.depth > MAX_NESTING {
            return Err(RegexpError::TooDeep);
        }
        Ok(())
    }

    /// `parseUnionExp`.
    fn union(&mut self) -> Result<Parsed, RegexpError> {
        let first = self.intersection()?;
        if !self.peek("|") {
            return Ok(first);
        }
        let mut operands = vec![first];
        while self.eat('|') {
            operands.push(self.intersection()?);
        }
        Ok(Parsed::flat(operands, Expression::Union))
    }

    /// `parseInterExp`.
    fn intersection(&mut self) -> Result<Parsed, RegexpError> {
        let first = self.concatenation()?;
        if !self.peek("&") {
            return Ok(first);
        }
        let mut operands = vec![first];
        while self.eat('&') {
            operands.push(self.concatenation()?);
        }
        Ok(Parsed::flat(operands, Expression::Intersection))
    }

    /// `parseConcatExp`.
    fn concatenation(&mut self) -> Result<Parsed, RegexpError> {
        let first = self.repeat()?;
        let mut depth = first.depth;
        let mut items = Vec::new();
        append(&mut items, first.expression);
        while self.more() && !self.peek(")|") && !self.peek("&") {
            let next = self.repeat()?;
            depth = depth.max(next.depth);
            append(&mut items, next.expression);
        }
        let expression = if items.len() == 1 {
            items.pop().expect("one item")
        } else {
            Expression::Concatenation(items)
        };
        Ok(Parsed { expression, depth })
    }

    /// `parseRepeatExp`.
    fn repeat(&mut self) -> Result<Parsed, RegexpError> {
        let Parsed {
            mut expression,
            mut depth,
        } = self.complement()?;
        while self.peek("?*+{") {
            depth += 1;
            if depth > MAX_NESTING {
                return Err(RegexpError::TooDeep);
            }
            expression = if self.eat('?') {
                Expression::Optional(Box::new(expression))
            } else if self.eat('*') {
                Expression::Repeat(Box::new(expression))
            } else if self.eat('+') {
                Expression::RepeatAtLeast(Box::new(expression), 1)
            } else {
                self.eat('{');
                self.counted(expression)?
            };
        }
        Ok(Parsed { expression, depth })
    }

    /// The `{n}`, `{n,}` and `{n,m}` forms, after the `{`.
    fn counted(&mut self, expression: Expression) -> Result<Expression, RegexpError> {
        let min = self.digits()?;
        let max = if self.eat(',') {
            let start = self.position;
            self.skip_digits();
            if start == self.position {
                None
            } else {
                Some(self.integer(start)?)
            }
        } else {
            Some(min)
        };
        if !self.eat('}') {
            return Err(illegal(format!(
                "expected '}}' at position {}",
                self.position
            )));
        }
        Ok(match max {
            None => Expression::RepeatAtLeast(Box::new(expression), min),
            Some(max) => Expression::RepeatBetween(Box::new(expression), min, max),
        })
    }

    /// One or more ASCII digits, as an `int`.
    fn digits(&mut self) -> Result<i32, RegexpError> {
        let start = self.position;
        self.skip_digits();
        if start == self.position {
            return Err(illegal(format!(
                "integer expected at position {}",
                self.position
            )));
        }
        self.integer(start)
    }

    fn skip_digits(&mut self) {
        while self.peek("0123456789") {
            self.position += 1;
        }
    }

    /// `Integer.parseInt(b.substring(start, pos))`.
    fn integer(&self, start: usize) -> Result<i32, RegexpError> {
        parse_int(&self.text[start..self.position], 10)
            .map_err(|error| RegexpError::NumberFormat(error.message().unwrap_or_default()))
    }

    /// `parseComplExp`.
    fn complement(&mut self) -> Result<Parsed, RegexpError> {
        if self.eat('~') {
            self.descend()?;
            let inner = self.complement()?;
            self.depth -= 1;
            return Ok(Parsed {
                expression: Expression::Complement(Box::new(inner.expression)),
                depth: inner.depth + 1,
            });
        }
        self.char_class()
    }

    /// `parseCharClassExp`.
    fn char_class(&mut self) -> Result<Parsed, RegexpError> {
        if !self.eat('[') {
            return self.simple();
        }
        let negate = self.eat('^');
        let mut items = vec![self.char_class_item()?];
        while self.more() && !self.peek("]") {
            items.push(self.char_class_item()?);
        }
        let mut expression = if items.len() == 1 {
            items.pop().expect("one item")
        } else {
            Expression::Union(items)
        };
        if negate {
            let complement = Expression::Complement(Box::new(expression));
            expression = Expression::Intersection(vec![Expression::AnyChar, complement]);
        }
        if !self.eat(']') {
            return Err(illegal(format!(
                "expected ']' at position {}",
                self.position
            )));
        }
        Ok(Parsed {
            expression,
            depth: 1,
        })
    }

    /// `parseCharClass`.
    fn char_class_item(&mut self) -> Result<Expression, RegexpError> {
        let from = self.char_expression()?;
        if !self.eat('-') {
            return Ok(Expression::Char(from));
        }
        let to = self.char_expression()?;
        if from > to {
            return Err(illegal(format!(
                "invalid range: from ({from}) cannot be > to ({to})"
            )));
        }
        Ok(Expression::CharRange(from, to))
    }

    /// `parseCharExp`.
    fn char_expression(&mut self) -> Result<u32, RegexpError> {
        self.eat('\\');
        self.next()
    }

    /// `parseSimpleExp`.
    fn simple(&mut self) -> Result<Parsed, RegexpError> {
        let expression = if self.eat('.') {
            Expression::AnyChar
        } else if self.eat('#') {
            Expression::Empty
        } else if self.eat('@') {
            Expression::AnyString
        } else if self.eat('"') {
            self.quoted()?
        } else if self.eat('(') {
            return self.group();
        } else if self.eat('<') {
            self.angle()?
        } else {
            Expression::Char(self.char_expression()?)
        };
        Ok(Parsed::leaf(expression))
    }

    /// `"…"`, after the opening quote.
    fn quoted(&mut self) -> Result<Expression, RegexpError> {
        let start = self.position;
        while self.more() && !self.peek("\"") {
            self.next()?;
        }
        if !self.eat('"') {
            return Err(illegal(format!(
                "expected '\"' at position {}",
                self.position
            )));
        }
        Ok(Expression::String(
            self.text[start..self.position - 1].to_vec(),
        ))
    }

    /// `(…)`, after the opening parenthesis.
    fn group(&mut self) -> Result<Parsed, RegexpError> {
        if self.eat(')') {
            return Ok(Parsed::leaf(Expression::String(Vec::new())));
        }
        self.descend()?;
        let parsed = self.union()?;
        self.depth -= 1;
        if !self.eat(')') {
            return Err(illegal(format!(
                "expected ')' at position {}",
                self.position
            )));
        }
        Ok(parsed)
    }

    /// `<name>` or `<min-max>`, after the `<`.
    fn angle(&mut self) -> Result<Expression, RegexpError> {
        let start = self.position;
        while self.more() && !self.peek(">") {
            self.next()?;
        }
        if !self.eat('>') {
            return Err(illegal(format!(
                "expected '>' at position {}",
                self.position
            )));
        }
        let body = &self.text[start..self.position - 1];
        let dash = u16::from(b'-');
        let Some(first) = body.iter().position(|&unit| unit == dash) else {
            return Ok(Expression::Automaton(body.to_vec()));
        };
        let syntax = || {
            illegal(format!(
                "interval syntax error at position {}",
                self.position - 1
            ))
        };
        let last = body.iter().rposition(|&unit| unit == dash);
        if first == 0 || first == body.len() - 1 || last != Some(first) {
            return Err(syntax());
        }
        let (low, high) = (&body[..first], &body[first + 1..]);
        let (Ok(low_value), Ok(high_value)) = (parse_int(low, 10), parse_int(high, 10)) else {
            return Err(syntax());
        };
        let digits = if low.len() == high.len() {
            low.len()
        } else {
            0
        };
        Ok(Expression::Interval {
            min: low_value.min(high_value),
            max: low_value.max(high_value),
            digits,
        })
    }
}

/// `RegExp.makeConcatenation`, appending to a flat run: adjacent
/// characters and strings fold into one string, and a parenthesized
/// concatenation joins the run, as `findLeaves` would flatten it.
fn append(items: &mut Vec<Expression>, next: Expression) {
    let parts = match next {
        Expression::Concatenation(parts) => parts,
        single => vec![single],
    };
    for part in parts {
        match items.last_mut() {
            Some(last) if is_literal(last) && is_literal(&part) => *last = join(last, &part),
            _ => items.push(part),
        }
    }
}

fn is_literal(expression: &Expression) -> bool {
    matches!(expression, Expression::Char(_) | Expression::String(_))
}

/// `RegExp.makeString(exp1, exp2)` for two literals.
fn join(first: &Expression, second: &Expression) -> Expression {
    let mut units = Vec::new();
    for part in [first, second] {
        match part {
            Expression::String(text) => units.extend_from_slice(text),
            Expression::Char(code_point) => match char::from_u32(*code_point) {
                Some(character) => units.extend(character.encode_utf16(&mut [0; 2]).iter()),
                // A surrogate code point is one unit, as `appendCodePoint`
                // writes it; it fits a `u16`.
                None => units.push(u16::try_from(*code_point).unwrap_or(0xFFFD)),
            },
            _ => {}
        }
    }
    Expression::String(units)
}

impl Expression {
    /// `RegExp.toAutomaton(provider)` with `RegexpQuery`'s provider, which
    /// knows no named automaton.
    pub(crate) fn to_automaton(&self) -> Result<Dfa, RegexpError> {
        Ok(match self {
            Self::Union(operands) => Dfa::union(&automata(operands)?)?,
            Self::Concatenation(operands) => Dfa::concatenate(&automata(operands)?)?,
            Self::Intersection(operands) => {
                let mut operands = automata(operands)?.into_iter();
                let first = operands.next().unwrap_or_else(Dfa::empty_string);
                operands.try_fold(first, |result, next| result.intersection(&next))?
            }
            Self::Optional(inner) => inner.to_automaton()?.optional()?,
            Self::Repeat(inner) => inner.to_automaton()?.repeat()?,
            Self::RepeatAtLeast(inner, min) => {
                inner.to_automaton()?.repeat_at_least(count(*min))?
            }
            Self::RepeatBetween(inner, min, max) => {
                // `exp1.toAutomaton(…).repeat(min, max)`: the operand is
                // built (and may throw) before `repeat` answers the empty
                // automaton for `min > max`.
                let inner = inner.to_automaton()?;
                if min > max {
                    Dfa::empty()
                } else {
                    inner.repeat_between(count(*min), count(*max))?
                }
            }
            Self::Complement(inner) => inner.to_automaton()?.complement()?,
            Self::Char(code_point) => Dfa::char_range(*code_point, *code_point),
            Self::CharRange(from, to) => Dfa::char_range(*from, *to),
            Self::AnyChar => Dfa::char_range(0, MAX_CODE_POINT),
            Self::Empty => Dfa::empty(),
            Self::String(units) => Dfa::string(&code_points_of_units(units))?,
            Self::AnyString => Dfa::any_string(),
            Self::Automaton(name) => {
                let name = String::from_utf16_lossy(name);
                return Err(illegal(format!("'{name}' not found")));
            }
            Self::Interval { min, max, digits } => interval(*min, *max, *digits)?,
        })
    }
}

/// The automata of a flat run's operands, in order.
fn automata(operands: &[Expression]) -> Result<Vec<Dfa>, RegexpError> {
    operands.iter().map(Expression::to_automaton).collect()
}

/// A parsed repetition count; `Integer.parseInt` of ASCII digits is never
/// negative.
fn count(value: i32) -> usize {
    usize::try_from(value).unwrap_or(0)
}

/// `BasicAutomata.makeInterval(min, max, digits)`: the decimal numbers in
/// `min..=max`, `digits` wide when positive, else with any number of
/// leading zeros.
fn interval(min: i32, max: i32, digits: usize) -> Result<Dfa, RegexpError> {
    let low = min.to_string();
    let high = max.to_string();
    if min > max || (digits > 0 && high.len() > digits) {
        return Err(RegexpError::IllegalArgument(None));
    }
    let width = if digits > 0 { digits } else { high.len() };
    if width > MAX_INTERVAL_WIDTH {
        return Err(RegexpError::TooComplex);
    }
    let low: Vec<u8> = format!("{low:0>width$}").into_bytes();
    let high: Vec<u8> = format!("{high:0>width$}").into_bytes();
    let mut builder = IntervalBuilder {
        nfa: Nfa::default(),
        initials: Vec::new(),
    };
    let leading_zeros = digits == 0;
    let initial = builder.between(&low, &high, leading_zeros)?;
    if leading_zeros {
        for &state in &builder.initials {
            if state != initial {
                builder.nfa.add_epsilon(initial, state)?;
            }
        }
        let zero = u32::from(b'0');
        builder.nfa.add_transition(initial, zero, zero, initial)?;
    }
    Ok(builder.nfa.determinize(initial)?)
}

/// `BasicAutomata`'s `between`, `atLeast`, `atMost` and
/// `anyOfRightLength`, building into one automaton.
struct IntervalBuilder {
    nfa: Nfa,
    /// The states a leading zero may be skipped to.
    initials: Vec<usize>,
}

impl IntervalBuilder {
    /// A transition on the digits `from..=to`.
    fn digits(&mut self, state: usize, from: u8, to: u8, next: usize) -> Result<(), TooComplex> {
        self.nfa
            .add_transition(state, u32::from(from), u32::from(to), next)
    }

    fn any_of_right_length(&mut self, length: usize, at: usize) -> Result<usize, TooComplex> {
        let mut next = self.nfa.add_state(true)?;
        for _ in at..length {
            let state = self.nfa.add_state(false)?;
            self.digits(state, b'0', b'9', next)?;
            next = state;
        }
        Ok(next)
    }

    fn at_least(&mut self, low: &[u8], at: usize, mut zeros: bool) -> Result<usize, TooComplex> {
        let mut states = Vec::with_capacity(low.len() - at + 1);
        for pos in at..=low.len() {
            let state = self.nfa.add_state(low.len() == pos)?;
            if low.len() != pos {
                if zeros {
                    self.initials.push(state);
                }
                zeros = zeros && low[pos] == b'0';
            }
            states.push(state);
        }
        for (offset, &digit) in low[at..].iter().enumerate() {
            let state = states[offset];
            let next = states[offset + 1];
            self.digits(state, digit, digit, next)?;
            if digit < b'9' {
                let any = self.any_of_right_length(low.len(), at + offset + 1)?;
                self.digits(state, digit + 1, b'9', any)?;
            }
        }
        Ok(states[0])
    }

    fn at_most(&mut self, high: &[u8], at: usize) -> Result<usize, TooComplex> {
        let mut next = self.nfa.add_state(true)?;
        for pos in (at..high.len()).rev() {
            let digit = high[pos];
            let state = self.nfa.add_state(false)?;
            self.digits(state, digit, digit, next)?;
            if digit > b'0' {
                let any = self.any_of_right_length(high.len(), pos + 1)?;
                self.digits(state, b'0', digit - 1, any)?;
            }
            next = state;
        }
        Ok(next)
    }

    fn between(&mut self, low: &[u8], high: &[u8], mut zeros: bool) -> Result<usize, TooComplex> {
        let mut prefix_states = Vec::new();
        let mut at = 0;
        let end_state = loop {
            let state = self.nfa.add_state(low.len() == at)?;
            if low.len() == at {
                break state;
            }
            if zeros {
                self.initials.push(state);
            }
            let (from, to) = (low[at], high[at]);
            if from == to {
                prefix_states.push((state, from));
                zeros = zeros && from == b'0';
                at += 1;
            } else {
                let lower = self.at_least(low, at + 1, zeros && from == b'0')?;
                self.digits(state, from, from, lower)?;
                let upper = self.at_most(high, at + 1)?;
                self.digits(state, to, to, upper)?;
                if from + 1 < to {
                    let any = self.any_of_right_length(low.len(), at + 1)?;
                    self.digits(state, from + 1, to - 1, any)?;
                }
                break state;
            }
        };
        let mut next = end_state;
        for (state, digit) in prefix_states.into_iter().rev() {
            self.digits(state, digit, digit, next)?;
            next = state;
        }
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn compile(pattern: &str) -> Result<Dfa, RegexpError> {
        parse(&units(pattern)).and_then(|expression| expression.to_automaton())
    }

    fn accepts(pattern: &str, text: &str) -> bool {
        let code_points: Vec<u32> = text.chars().map(u32::from).collect();
        compile(pattern).expect("valid").accepts(&code_points)
    }

    #[test]
    fn adjacent_literals_fold_into_one_string() {
        assert_eq!(parse(&units("abc")), Ok(Expression::String(units("abc"))));
        assert_eq!(parse(&units("")), Ok(Expression::String(Vec::new())));
        assert_eq!(parse(&units("|a")), Ok(Expression::String(units("|a"))));
        let grouped =
            Expression::Concatenation(vec![Expression::String(units("abc")), Expression::AnyChar]);
        assert_eq!(parse(&units("a(bc.)")), Ok(grouped));
    }

    #[test]
    fn operators_denote_lucene_languages() {
        assert!(accepts("a.*&.*b", "axb") && !accepts("a.*&.*b", "ax"));
        assert!(accepts("~(ab)", "") && !accepts("~(ab)", "ab"));
        assert!(accepts("[^ab]", "c") && !accepts("[^ab]", "a") && !accepts("[^ab]", "cc"));
        assert!(accepts("a{2,3}", "aaa") && !accepts("a{2,3}", "a"));
        assert!(!accepts("#", "") && accepts("@", "anything"));
    }

    #[test]
    fn intervals_match_decimal_numbers() {
        assert!(accepts("<1-12>", "12") && accepts("<1-12>", "007") && !accepts("<1-12>", "13"));
        assert!(accepts("<01-10>", "05") && !accepts("<01-10>", "5"));
        assert!(!accepts("<01-10>", "005"));
        assert!(accepts("<12-1>", "3"));
    }

    #[test]
    fn malformed_expressions_raise_lucenes_messages() {
        let failure = |pattern: &str| compile(pattern).unwrap_err();
        assert_eq!(
            failure("a{"),
            illegal("integer expected at position 2".to_owned())
        );
        assert_eq!(
            failure("(a"),
            illegal("expected ')' at position 2".to_owned())
        );
        assert_eq!(
            failure("a)"),
            illegal("end-of-string expected at position 1".to_owned())
        );
        assert_eq!(failure("<a>"), illegal("'a' not found".to_owned()));
        // `{n,m}` with n > m builds its operand first (`RegExp.toAutomaton`
        // before `BasicOperations.repeat`'s empty automaton).
        assert_eq!(failure("<x>{3,2}"), illegal("'x' not found".to_owned()));
        assert!(compile("a{3,2}").is_ok());
        assert_eq!(
            failure("[c-a]"),
            illegal("invalid range: from (99) cannot be > to (97)".to_owned())
        );
        assert_eq!(
            failure("a{99999999999}"),
            RegexpError::NumberFormat("For input string: \"99999999999\"".to_owned())
        );
    }

    #[test]
    fn nesting_past_the_bound_is_refused() {
        let deep = "(".repeat(MAX_NESTING + 1) + "a" + &")".repeat(MAX_NESTING + 1);
        assert_eq!(parse(&units(&deep)), Err(RegexpError::TooDeep));
        let complements = "~".repeat(MAX_NESTING + 1) + "a";
        assert_eq!(parse(&units(&complements)), Err(RegexpError::TooDeep));
        let stars = "a".to_owned() + &"*".repeat(MAX_NESTING + 1);
        assert_eq!(parse(&units(&stars)), Err(RegexpError::TooDeep));
        let long = "a|".repeat(10 * MAX_NESTING) + "b";
        assert!(parse(&units(&long)).is_ok());
    }

    #[test]
    fn huge_padded_interval_returns_too_complex_without_stack_overflow() {
        let zeros = "0".repeat(90_000);
        let pattern = format!("<{zeros}1-{zeros}2>");
        assert_eq!(compile(&pattern), Err(RegexpError::TooComplex));
    }

    #[test]
    fn wide_disjoint_char_class_repetition_returns_too_complex_promptly() {
        let class_body: String = (0..50u32)
            .map(|i| char::from_u32(0x0100 + 2 * i).unwrap())
            .collect();
        let exact = format!("[{class_body}]{{49999}}");
        let at_least = format!("[{class_body}]{{49998,}}");

        let start = std::time::Instant::now();
        assert_eq!(compile(&exact), Err(RegexpError::TooComplex));
        assert_eq!(compile(&at_least), Err(RegexpError::TooComplex));
        assert!(
            start.elapsed() < std::time::Duration::from_secs(1),
            "expected prompt TooComplex refusal, took {:?}",
            start.elapsed()
        );
    }
}
