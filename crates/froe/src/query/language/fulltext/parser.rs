//! `FullTextParser` and the behaviour of the expression tree it builds:
//! `FullTextTerm`, `FullTextAnd`, `FullTextOr` and `FullTextContains`
//! (QL §8.2, §8.3; QI §4.2).
//!
//! Ported from Oak 1.90.0 `oak-query-spi` `spi/query/fulltext/`
//! `FullTextParser.java`, `FullTextTerm.java`, `FullTextAnd.java`,
//! `FullTextOr.java`, `FullTextContains.java` and
//! `FullTextExpression.java` (Apache-2.0). The parser walks the text as
//! UTF-16 units, as Java's `String.charAt` does, so error offsets are
//! Oak's.
//!
//! The grammar has no nesting: `parseOr`, `parseAnd` and `parseTerm` loop
//! and never recurse, and the tree is at most an `OR` of `AND`s of terms.
//! The only recursion on the way to the parser is the JSON check of an
//! inference configuration, which [`super`] bounds.

use std::collections::HashSet;

use crate::java::to_lower_case;
use crate::java::unicode::character::{category, general_category};
use crate::query::model::ast::FullTextExpression;
use crate::query::model::values::JavaText;

use super::like::LikePattern;

/// `FullTextExpression.PRECEDENCE_OR`.
const PRECEDENCE_OR: u8 = 1;
/// `FullTextExpression.PRECEDENCE_AND`.
const PRECEDENCE_AND: u8 = 2;
/// `FullTextExpression.PRECEDENCE_TERM`.
const PRECEDENCE_TERM: u8 = 3;

/// The `java.text.ParseException` `FullTextParser` throws.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FullTextParseError {
    /// `getMessage()`: `FullText expression: <before>(*)<after>; expected:
    /// <what>`, exactly: the mark can split a surrogate pair.
    pub(crate) message: JavaText,
    /// `getErrorOffset()`, in UTF-16 units.
    pub(crate) offset: usize,
}

/// `FullTextParser.parse(propertyName, text)`.
///
/// The text is parsed as given: `FullTextSearchImpl` hands over the
/// inference-stripped, usually trimmed, text ([`super::vector_query_text`]).
/// Both are Java strings: a bound text can hold a lone surrogate, and a
/// boost can eat the high half of a pair, leaving the low one to start the
/// next term.
pub(crate) fn parse_text(
    property_name: Option<&JavaText>,
    text: &JavaText,
) -> Result<FullTextExpression, FullTextParseError> {
    let mut parser = Parser {
        property_name,
        text: text.units().into_owned(),
        index: 0,
    };
    parser.parse_or()
}

/// [`parse_text`] of Rust text, for tests.
#[cfg(test)]
pub(crate) fn parse(
    property_name: Option<&str>,
    text: &str,
) -> Result<FullTextExpression, FullTextParseError> {
    let property_name = property_name.map(JavaText::from);
    parse_text(property_name.as_ref(), &JavaText::from(text))
}

/// `FullTextParser`'s state.
struct Parser<'a> {
    /// `propertyName`, stored in every term.
    property_name: Option<&'a JavaText>,
    /// `text`.
    text: Vec<u16>,
    /// `parseIndex`.
    index: usize,
}

/// The units of `"OR "`.
const OR_SPACE: [u16; 3] = [b'O' as u16, b'R' as u16, b' ' as u16];

impl Parser<'_> {
    /// Whether the rest of the text starts with `"OR "` (case sensitive).
    fn at_or(&self) -> bool {
        self.text[self.index..].starts_with(&OR_SPACE)
    }

    /// `parseOr`: `and { "OR " and }`, then `simplify`.
    fn parse_or(&mut self) -> Result<FullTextExpression, FullTextParseError> {
        let mut list = vec![self.parse_and()?];
        while self.index < self.text.len() && self.at_or() {
            self.index += OR_SPACE.len();
            list.push(self.parse_and()?);
        }
        Ok(FullTextExpression::Or(list).simplify())
    }

    /// `parseAnd`: terms until the end or an `"OR "`, then `simplify`.
    fn parse_and(&mut self) -> Result<FullTextExpression, FullTextParseError> {
        let mut list = vec![self.parse_term()?];
        while self.index < self.text.len() && !self.at_or() {
            list.push(self.parse_term()?);
        }
        Ok(FullTextExpression::And(list).simplify())
    }

    /// `parseTerm`.
    fn parse_term(&mut self) -> Result<FullTextExpression, FullTextParseError> {
        let length = self.text.len();
        if self.index >= length {
            return Err(self.syntax_error("term"));
        }
        let mut not = false;
        let mut buffer: Vec<u16> = Vec::new();
        let mut unit = self.text[self.index];
        if unit == u16::from(b'-') && self.index + 1 < length && self.text[self.index + 1] != SPACE
        {
            self.index += 1;
            unit = self.text[self.index];
            not = true;
        }
        let mut escaped = false;
        let mut boost: Option<Vec<u16>> = None;
        if unit == u16::from(b'"') || unit == u16::from(b'\'') {
            // `JACKRABBIT_2_SINGLE_QUOTED_PHRASE`: `'` quotes as `"` does.
            let quote = unit;
            let missing = if quote == u16::from(b'"') {
                "double quote"
            } else {
                "single quote"
            };
            self.index += 1;
            loop {
                if self.index >= length {
                    return Err(self.syntax_error(missing));
                }
                let next = self.text[self.index];
                self.index += 1;
                if next == BACKSLASH {
                    escaped = true;
                    if self.index >= length {
                        return Err(self.syntax_error("escaped char"));
                    }
                    buffer.push(self.text[self.index]);
                    self.index += 1;
                } else if next == quote {
                    if self.index < length {
                        if self.text[self.index] == CARET {
                            boost = Some(Vec::new());
                        } else if self.text[self.index] != SPACE {
                            return Err(self.syntax_error("space"));
                        }
                    }
                    self.index += 1;
                    break;
                } else {
                    buffer.push(next);
                }
            }
        } else {
            loop {
                let next = self.text[self.index];
                self.index += 1;
                if next == BACKSLASH {
                    escaped = true;
                    if self.index >= length {
                        return Err(self.syntax_error("escaped char"));
                    }
                    buffer.push(self.text[self.index]);
                    self.index += 1;
                } else if next == CARET {
                    boost = Some(Vec::new());
                    break;
                } else if next <= SPACE {
                    while self.index < length && self.text[self.index] <= SPACE {
                        self.index += 1;
                    }
                    break;
                } else {
                    buffer.push(next);
                }
                if self.index >= length {
                    break;
                }
            }
        }
        if let Some(digits) = boost.as_mut() {
            // The unit that ends the boost is consumed too.
            while self.index < length {
                let next = self.text[self.index];
                self.index += 1;
                if !(u16::from(b'0')..=u16::from(b'9')).contains(&next) && next != u16::from(b'.') {
                    break;
                }
                digits.push(next);
            }
        }
        if buffer.is_empty() {
            return Err(self.syntax_error("term"));
        }
        Ok(FullTextExpression::Term {
            property: self.property_name.cloned(),
            text: JavaText::from_units(&buffer),
            not,
            escaped,
            // Digits and dots only.
            boost: boost.map(|digits| String::from_utf16_lossy(&digits)),
        })
    }

    /// `getSyntaxError(expected)`: the offset is `parseIndex` clamped to
    /// `[0, length - 1]`, and the text after it is trimmed.
    fn syntax_error(&self, expected: &str) -> FullTextParseError {
        let length = self.text.len();
        let offset = self.index.min(length.saturating_sub(1));
        let mut message: Vec<u16> = "FullText expression: ".encode_utf16().collect();
        message.extend_from_slice(&self.text[..offset]);
        message.extend("(*)".encode_utf16());
        message.extend_from_slice(java_trim(&self.text[offset..]));
        message.extend("; expected: ".encode_utf16());
        message.extend(expected.encode_utf16());
        FullTextParseError {
            message: JavaText::from_units(&message),
            offset,
        }
    }
}

/// ` `.
const SPACE: u16 = b' ' as u16;
/// `\`.
const BACKSLASH: u16 = b'\\' as u16;
/// `^`.
const CARET: u16 = b'^' as u16;

/// `String.trim()`: drop leading and trailing units `<= U+0020`.
pub(crate) fn java_trim(text: &[u16]) -> &[u16] {
    let start = text
        .iter()
        .position(|unit| *unit > SPACE)
        .unwrap_or(text.len());
    let end = text
        .iter()
        .rposition(|unit| *unit > SPACE)
        .map_or(start, |last| last + 1);
    &text[start..end]
}

/// `FullTextTerm.isFullTextCharacter(c)`: letters, numbers, symbols,
/// surrogates, private use and unassigned units are kept; controls,
/// formats, marks, punctuation and separators are not.
fn is_full_text_character(unit: u16) -> bool {
    !matches!(
        general_category(u32::from(unit)),
        category::CONTROL
            | category::FORMAT
            | category::NON_SPACING_MARK
            | category::COMBINING_SPACING_MARK
            | category::ENCLOSING_MARK
            | category::CONNECTOR_PUNCTUATION
            | category::DASH_PUNCTUATION
            | category::START_PUNCTUATION
            | category::END_PUNCTUATION
            | category::INITIAL_QUOTE_PUNCTUATION
            | category::FINAL_QUOTE_PUNCTUATION
            | category::OTHER_PUNCTUATION
            | category::SPACE_SEPARATOR
            | category::LINE_SEPARATOR
            | category::PARAGRAPH_SEPARATOR
    )
}

/// `FullTextTerm`'s `filteredText` and `like` (QL §8.3).
///
/// An escaped term keeps its text, as is and not lower-cased, with no
/// pattern. Otherwise `*` → `%`, `?` → `_` and `_` → `\_` (each making a
/// pattern), full-text characters and ` +-:&/.` are kept, every other
/// unit is dropped, and the result is lower-cased in the image's default
/// locale, `en_US`.
fn filtered_text(text: &JavaText, escaped: bool) -> (Vec<u16>, Option<LikePattern>) {
    let units: Vec<u16> = text.units().into_owned();
    if escaped {
        return (units, None);
    }
    let mut buffer = Vec::with_capacity(units.len());
    let mut pattern = false;
    for unit in units {
        match unit {
            0x2A => {
                buffer.push(u16::from(b'%'));
                pattern = true;
            }
            0x3F => {
                buffer.push(u16::from(b'_'));
                pattern = true;
            }
            0x5F => {
                buffer.extend_from_slice(&[BACKSLASH, u16::from(b'_')]);
                pattern = true;
            }
            _ if is_full_text_character(unit) || " +-:&/.".encode_utf16().any(|u| u == unit) => {
                buffer.push(unit);
            }
            _ => {}
        }
    }
    let filtered = to_lower_case(&buffer);
    let like = pattern.then(|| {
        let mut wrapped = Vec::with_capacity(filtered.len() + 2);
        wrapped.push(u16::from(b'%'));
        wrapped.extend_from_slice(&filtered);
        wrapped.push(u16::from(b'%'));
        LikePattern::new(&wrapped)
    });
    (filtered, like)
}

/// `value.indexOf(part) >= 0` over UTF-16 units.
fn contains_units(value: &[u16], part: &[u16]) -> bool {
    part.is_empty() || value.windows(part.len()).any(|window| window == part)
}

impl FullTextExpression {
    /// `simplify()`: an `AND` or `OR` keeps its children, each simplified,
    /// once per text form in first-seen order (a `LinkedHashSet` keyed by
    /// `toString()`), and a single survivor replaces it; a `CONTAINS`
    /// simplifies its base; a term is itself.
    pub(crate) fn simplify(self) -> Self {
        match self {
            Self::And(list) => Self::unique(list, Self::And),
            Self::Or(list) => Self::unique(list, Self::Or),
            Self::Contains {
                property,
                raw_text,
                base,
            } => Self::Contains {
                property,
                raw_text,
                base: Box::new(base.simplify()),
            },
            term @ Self::Term { .. } => term,
        }
    }

    /// `FullTextOr.getUniqueSet` and the single-survivor collapse.
    fn unique(list: Vec<Self>, rebuild: fn(Vec<Self>) -> Self) -> Self {
        let mut seen = HashSet::new();
        let mut kept: Vec<Self> = Vec::with_capacity(list.len());
        for child in list {
            let child = child.simplify();
            if seen.insert(child.text_form()) {
                kept.push(child);
            }
        }
        if kept.len() == 1 {
            kept.pop().expect("one survivor")
        } else {
            rebuild(kept)
        }
    }

    /// `getPrecedence()`: `OR` 1, `AND` 2, a term 3, a `CONTAINS` its
    /// base's.
    fn precedence(&self) -> u8 {
        match self {
            Self::Or(_) => PRECEDENCE_OR,
            Self::And(_) => PRECEDENCE_AND,
            Self::Term { .. } => PRECEDENCE_TERM,
            Self::Contains { base, .. } => base.precedence(),
        }
    }

    /// `isNot()`: a term's `-`, a `CONTAINS`'s base's; never for `AND` and
    /// `OR`.
    pub(crate) fn is_not(&self) -> bool {
        match self {
            Self::Term { not, .. } => *not,
            Self::Contains { base, .. } => base.is_not(),
            Self::And(_) | Self::Or(_) => false,
        }
    }

    /// `toString()` (QL §8.3, QI §4.2): the text EXPLAIN shows after
    /// `fulltextCondition:` and the key `simplify` de-duplicates by.
    ///
    /// A term is `[-][<property>:]"<text>"[^<boost>]` (no property for
    /// `None` or `*`; `\` and `"` escaped with `\`); `AND` joins with ` `
    /// and `OR` with ` OR `, parenthesising a child of lower precedence; a
    /// `CONTAINS` is its base.
    pub(crate) fn text_form(&self) -> JavaText {
        let mut out = JavaText::new();
        self.write_text_form(&mut out);
        out
    }

    /// Appends [`text_form`](Self::text_form) to `out`.
    fn write_text_form(&self, out: &mut JavaText) {
        match self {
            Self::Term {
                property,
                text,
                not,
                boost,
                ..
            } => {
                if *not {
                    out.push('-');
                }
                if let Some(property) = property.as_ref().filter(|name| **name != "*") {
                    out.push_text(property);
                    out.push(':');
                }
                out.push('"');
                let mut escaped = Vec::with_capacity(text.len_utf16());
                for unit in text.units().iter().copied() {
                    if unit == BACKSLASH || unit == u16::from(b'"') {
                        escaped.push(BACKSLASH);
                    }
                    escaped.push(unit);
                }
                out.push_text(&JavaText::from_units(&escaped));
                out.push('"');
                if let Some(boost) = boost {
                    out.push('^');
                    out.push_str(boost);
                }
            }
            Self::And(list) | Self::Or(list) => {
                let separator = if matches!(self, Self::And(_)) {
                    " "
                } else {
                    " OR "
                };
                let precedence = self.precedence();
                for (index, child) in list.iter().enumerate() {
                    if index > 0 {
                        out.push_str(separator);
                    }
                    let parenthesise = child.precedence() < precedence;
                    if parenthesise {
                        out.push('(');
                    }
                    child.write_text_form(out);
                    if parenthesise {
                        out.push(')');
                    }
                }
            }
            Self::Contains { base, .. } => base.write_text_form(out),
        }
    }

    /// `evaluate(value)` (QL §8.3): whether the text `value` (UTF-16
    /// units) satisfies the expression without an index.
    ///
    /// A term lower-cases the value in the image's default locale and,
    /// with a wildcard, matches `%<filteredText>%` — ignoring `-` — or
    /// else tests `filteredText` as a substring, negated by `-`. `AND`
    /// needs every child and `OR` one, in order; a `CONTAINS` is its base.
    pub(crate) fn evaluate(&self, value: &[u16]) -> bool {
        match self {
            Self::Term {
                text, not, escaped, ..
            } => {
                let value = to_lower_case(value);
                let (filtered, like) = filtered_text(text, *escaped);
                if let Some(like) = like {
                    like.matches(&value)
                } else if *not {
                    !contains_units(&value, &filtered)
                } else {
                    contains_units(&value, &filtered)
                }
            }
            Self::And(list) => list.iter().all(|child| child.evaluate(value)),
            Self::Or(list) => list.iter().any(|child| child.evaluate(value)),
            Self::Contains { base, .. } => base.evaluate(value),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term(text: &str) -> FullTextExpression {
        FullTextExpression::Term {
            property: None,
            text: text.into(),
            not: false,
            escaped: false,
            boost: None,
        }
    }

    fn text_of(property: Option<&str>, text: &str) -> String {
        parse(property, text)
            .expect("parses")
            .text_form()
            .into_lossy()
    }

    fn error_of(text: &str) -> String {
        parse(None, text).expect_err("fails").message.into_lossy()
    }

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn words_and_or_build_the_tree() {
        assert_eq!(text_of(None, "hello world"), r#""hello" "world""#);
        assert_eq!(text_of(None, "a OR b"), r#""a" OR "b""#);
        assert_eq!(text_of(None, "a b OR c"), r#""a" "b" OR "c""#);
        assert_eq!(
            parse(None, "a b OR c").expect("parses"),
            FullTextExpression::Or(vec![
                FullTextExpression::And(vec![term("a"), term("b")]),
                term("c"),
            ])
        );
        // `OR` is an operator only upper-case and followed by a space.
        assert_eq!(text_of(None, "a or b"), r#""a" "or" "b""#);
        assert_eq!(text_of(None, "a Or b"), r#""a" "Or" "b""#);
        assert_eq!(text_of(None, "a OR"), r#""a" "OR""#);
        assert_eq!(text_of(None, "OR a"), r#""OR" "a""#);
        // Runs of whitespace after a word are skipped.
        assert_eq!(text_of(None, "a \t\n b"), r#""a" "b""#);
    }

    #[test]
    fn a_single_child_collapses_and_duplicates_go() {
        assert_eq!(parse(None, "hello").expect("parses"), term("hello"));
        assert_eq!(parse(None, "a a").expect("parses"), term("a"));
        assert_eq!(
            text_of(None, "a b a OR b a b OR c"),
            r#""a" "b" OR "b" "a" OR "c""#
        );
        assert_eq!(text_of(None, "a OR a"), r#""a""#);
        // `-a` and `a` differ in text, so both stay.
        assert_eq!(text_of(None, "a -a"), r#""a" -"a""#);
        // An escaped term prints as its unescaped twin, so the first wins.
        let kept = parse(None, r"\a a").expect("parses");
        assert!(matches!(
            kept,
            FullTextExpression::Term { escaped: true, .. }
        ));
    }

    #[test]
    fn negation_needs_a_unit_that_is_not_a_space() {
        assert_eq!(text_of(None, "-a"), r#"-"a""#);
        assert!(parse(None, "-a").expect("parses").is_not());
        assert_eq!(text_of(None, "- a"), r#""-" "a""#);
        assert_eq!(text_of(None, "-"), r#""-""#);
        assert_eq!(text_of(None, "a -"), r#""a" "-""#);
        assert_eq!(text_of(None, r#"-"a b""#), r#"-"a b""#);
        assert_eq!(text_of(None, "--a"), r#"-"-a""#);
        assert!(
            !parse(None, "-a b").expect("parses").is_not(),
            "an AND is never not"
        );
    }

    #[test]
    fn phrases_quote_with_either_quote() {
        assert_eq!(text_of(None, r#""a b" c"#), r#""a b" "c""#);
        assert_eq!(text_of(None, "'a b' c"), r#""a b" "c""#);
        assert_eq!(text_of(None, r#"'say "hi"'"#), r#""say \"hi\"""#);
        assert_eq!(text_of(None, r#""it's""#), r#""it's""#);
        assert_eq!(text_of(None, r#""a\"b""#), r#""a\"b""#);
        assert_eq!(text_of(None, r#""a\\b""#), r#""a\\b""#);
        let escaped = parse(None, r#""a\*""#).expect("parses");
        assert!(matches!(
            escaped,
            FullTextExpression::Term { ref text, escaped: true, .. } if text == "a*"
        ));
    }

    #[test]
    fn boosts_are_digits_and_dots_and_eat_the_next_unit() {
        assert_eq!(text_of(None, "foo^2"), r#""foo"^2"#);
        assert_eq!(text_of(None, "foo^2.5 bar"), r#""foo"^2.5 "bar""#);
        assert_eq!(text_of(None, r#""a b"^3 c"#), r#""a b"^3 "c""#);
        assert_eq!(text_of(None, "foo^ bar"), r#""foo"^ "bar""#);
        assert_eq!(text_of(None, "foo^"), r#""foo"^"#);
        // The unit that ends the boost is consumed: `b` loses its `x`.
        assert_eq!(text_of(None, "a^2xb"), r#""a"^2 "b""#);
        // Two spaces after a boost: the second starts an empty term.
        assert_eq!(
            error_of("a^2  b"),
            "FullText expression: a^2  (*)b; expected: term"
        );
        assert!(matches!(
            parse(None, "x^1.0").expect("parses"),
            FullTextExpression::Term { boost: Some(ref boost), .. } if boost == "1.0"
        ));
    }

    #[test]
    fn the_property_prefixes_each_term() {
        assert_eq!(
            text_of(Some("title"), "a OR -b"),
            r#"title:"a" OR -title:"b""#
        );
        assert_eq!(
            text_of(Some("jcr:content/title"), "a"),
            r#"jcr:content/title:"a""#
        );
        assert_eq!(text_of(Some("*"), "a"), r#""a""#);
        assert_eq!(text_of(None, "a"), r#""a""#);
    }

    #[test]
    fn every_syntax_error_has_oaks_text() {
        assert_eq!(error_of(""), "FullText expression: (*); expected: term");
        assert_eq!(parse(None, "").expect_err("fails").offset, 0);
        assert_eq!(
            error_of(r#""abc"#),
            r#"FullText expression: "ab(*)c; expected: double quote"#
        );
        assert_eq!(
            error_of("'abc"),
            "FullText expression: 'ab(*)c; expected: single quote"
        );
        assert_eq!(
            error_of(r#""ab\"#),
            r#"FullText expression: "ab(*)\; expected: escaped char"#
        );
        assert_eq!(
            error_of(r"ab\"),
            r"FullText expression: ab(*)\; expected: escaped char"
        );
        assert_eq!(
            error_of(r"'ab\"),
            r"FullText expression: 'ab(*)\; expected: escaped char"
        );
        assert_eq!(
            error_of(r#""a b"~2"#),
            r#"FullText expression: "a b"(*)~2; expected: space"#
        );
        assert_eq!(
            error_of("'x'y z"),
            "FullText expression: 'x'(*)y z; expected: space"
        );
        assert_eq!(
            error_of("a OR "),
            "FullText expression: a OR(*); expected: term"
        );
        assert_eq!(
            error_of("a OR  b"),
            "FullText expression: a OR  (*)b; expected: term"
        );
        assert_eq!(
            error_of(r#""a"  b"#),
            r#"FullText expression: "a"  (*)b; expected: term"#
        );
        assert_eq!(error_of(" a"), "FullText expression:  (*)a; expected: term");
        assert_eq!(
            error_of(r#""""#),
            r#"FullText expression: "(*)"; expected: term"#
        );
        assert_eq!(error_of("^2"), "FullText expression: ^(*)2; expected: term");
        let error = parse(None, r#""a b"~2"#).expect_err("fails");
        assert_eq!(error.offset, 5);
    }

    #[test]
    fn error_offsets_count_utf16_units() {
        let error = parse(None, "\"\u{1F600}x").expect_err("fails");
        assert_eq!(error.offset, 3);
        assert_eq!(
            error.message,
            "FullText expression: \"\u{1F600}(*)x; expected: double quote"
        );
        // A quote inside a word is an ordinary unit.
        assert_eq!(text_of(None, "\u{1F600}\"x"), r#""😀\"x""#);
        // The offset clamped to the last unit puts the mark between the
        // halves of a pair; the message keeps both halves unpaired.
        let error = parse(None, "\"\u{1F600}").expect_err("fails");
        assert_eq!(error.offset, 2);
        let mut expected: Vec<u16> = "FullText expression: \"".encode_utf16().collect();
        expected.push(0xD83D);
        expected.extend("(*)".encode_utf16());
        expected.push(0xDE00);
        expected.extend("; expected: double quote".encode_utf16());
        assert_eq!(&*error.message.units(), &expected[..]);
        assert!(error.message.has_unpaired_surrogate());
    }

    #[test]
    fn filtered_text_keeps_oaks_characters() {
        let filtered = |text: &str| {
            let (units, like) = filtered_text(&crate::java_text::JavaText::from(text), false);
            (String::from_utf16_lossy(&units), like.is_some())
        };
        assert_eq!(filtered("Hello"), ("hello".to_owned(), false));
        assert_eq!(filtered("a*b"), ("a%b".to_owned(), true));
        assert_eq!(filtered("a?b"), ("a_b".to_owned(), true));
        assert_eq!(filtered("a_b"), ("a\\_b".to_owned(), true));
        assert_eq!(
            filtered("a+b-c:d&e/f.g h"),
            ("a+b-c:d&e/f.g h".to_owned(), false)
        );
        assert_eq!(filtered("it's,(x)!"), ("itsx".to_owned(), false));
        assert_eq!(filtered("1$+€^~"), ("1$+€^~".to_owned(), false));
        assert_eq!(
            filtered("e\u{301}\u{200B}"),
            ("e".to_owned(), false),
            "marks and formats go"
        );
        assert_eq!(filtered("ΣΑΣ"), ("σας".to_owned(), false), "final sigma");
        assert_eq!(
            filtered("\u{1F600}"),
            ("\u{1F600}".to_owned(), false),
            "surrogates stay"
        );
        assert_eq!(
            filtered("\u{E000}\u{378}"),
            ("\u{E000}\u{378}".to_owned(), false)
        );
        let (escaped, like) = filtered_text(&crate::java_text::JavaText::from("A*_"), true);
        assert_eq!(escaped, units("A*_"));
        assert!(like.is_none());
    }

    #[test]
    fn terms_evaluate_as_oak_does_without_an_index() {
        // A wildcard term ignores its `-`; punctuation is dropped from the
        // term, not the value; an escaped term is not lower-cased, but the
        // value is; a term filtered to nothing matches everything.
        let cases = [
            ("hello", "Say HELLO world ", true),
            ("hello", "help ", false),
            ("-hello", "help ", true),
            ("-hello", "hello ", false),
            ("hello world", "world, hello ", true),
            ("hello world", "hello ", false),
            ("hello OR world", "world ", true),
            ("h*o", "xx HELLO yy", true),
            ("h*o", "xx HELL yy", false),
            ("h?llo", "hallo", true),
            ("a_b", "xa_by", true),
            ("a_b", "xacby", false),
            ("-h*o", "hello", true),
            ("it's", "its ", true),
            ("it's", "it's ", false),
            (r#""\Hello""#, "Hello ", false),
            (r#""\hello""#, "Hello ", true),
            (r#""a\*""#, "A* ", true),
            ("!!", "x", true),
            ("-!!", "x", false),
        ];
        for (expression, value, expected) in cases {
            let parsed = parse(None, expression).expect("parses");
            assert_eq!(
                parsed.evaluate(&units(value)),
                expected,
                "{expression:?} on {value:?}"
            );
        }
    }

    #[test]
    fn contains_delegates_to_its_base() {
        let base = parse(Some("title"), "a OR b").expect("parses");
        let contains = FullTextExpression::Contains {
            property: Some("title".into()),
            raw_text: "a OR b".into(),
            base: Box::new(base.clone()),
        };
        assert_eq!(contains.text_form(), base.text_form());
        assert!(contains.evaluate(&units("b")));
        assert!(!contains.is_not());
        let negated = FullTextExpression::Contains {
            property: None,
            raw_text: "-a".into(),
            base: Box::new(parse(None, "-a").expect("parses")),
        };
        assert!(negated.is_not());
        // A `CONTAINS` of an `OR` inside an `AND` is parenthesised, as its
        // precedence is its base's.
        let and = FullTextExpression::And(vec![contains, term("c")]);
        assert_eq!(and.text_form(), r#"(title:"a" OR title:"b") "c""#);
    }

    #[test]
    fn java_trim_drops_control_units_and_spaces() {
        assert_eq!(java_trim(&units("\t a b \n")), units("a b").as_slice());
        assert_eq!(java_trim(&units("  ")), units("").as_slice());
        assert_eq!(
            java_trim(&units("\u{a0}x\u{a0}")),
            units("\u{a0}x\u{a0}").as_slice()
        );
    }

    #[test]
    fn a_long_expression_parses_without_recursion() {
        let text = "a OR b ".repeat(50_000);
        let parsed = parse(None, text.trim()).expect("parses");
        assert_eq!(parsed.text_form(), r#""a" OR "b" "a" OR "b""#);
    }
}
