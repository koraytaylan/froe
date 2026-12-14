//! Full-text expressions: the `CONTAINS` grammar, its terms and how they
//! match without an index, `LIKE` patterns, vector (inference) queries and
//! the simple excerpt Oak returns when no index provides one.
//!
//! QL §8 and QI §4.1–§4.2 specify the grammar, `LIKE` and the inference
//! prefix; QL §12.8 specifies the simple excerpt. Task 1326
//! `parse-full-text-and-like` of plan 0013 fills this module; task 1327
//! `provide-simple-excerpts` fills its `excerpt` child.
//!
//! * [`full_text_constraint`] is `FullTextSearchImpl.getFullTextConstraint`
//!   from the operand's string value on: strip the inference prefix
//!   ([`vector_query_text`]), parse ([`parser::parse`]) and wrap in a
//!   `CONTAINS`;
//! * `FullTextExpression`'s `simplify`, `is_not`, `text_form` (its
//!   `toString`, the EXPLAIN `fulltextCondition:` text) and `evaluate`
//!   are in [`parser`];
//! * [`like::LikePattern`] is `LIKE`'s matcher and bounds.
//!
//! Ported from Oak 1.90.0 `oak-query-spi` `spi/query/fulltext/`
//! (`VectorQuery.java` here), `oak-core` `query/ast/FullTextSearchImpl.java`,
//! `oak-store-spi` `json/JsonUtils.java` and `oak-commons`
//! `commons/json/JsopTokenizer.java` (Apache-2.0).

pub(crate) mod excerpt;
pub(crate) mod like;
pub(crate) mod parser;

use crate::query::QueryError;
use crate::query::model::ast::FullTextExpression;
use crate::query::model::settings::Settings;
use crate::query::model::values::JavaText;

/// `VectorQuery.INFERENCE_QUERY_CONFIG_PREFIX`: the system property
/// `org.apache.jackrabbit.oak.search.inference.query.prefix` is unset in
/// the image, so the default `?` (QL §2.2).
const INFERENCE_PREFIX: char = '?';

/// `java.lang.IllegalArgumentException`.
const ILLEGAL_ARGUMENT_EXCEPTION: &str = "java.lang.IllegalArgumentException";
/// `java.text.ParseException`.
const PARSE_EXCEPTION: &str = "java.text.ParseException";
/// `java.lang.StringIndexOutOfBoundsException`.
const STRING_INDEX_OUT_OF_BOUNDS: &str = "java.lang.StringIndexOutOfBoundsException";

/// The deepest inference configuration (`?{"a":[[…]]}?…`) froe checks
/// before refusing with `R-query-stack-depth`: the image answered 8000
/// levels (task 1318, QL §13.5) and was not seen to overflow.
pub(crate) const INFERENCE_NESTING_LIMIT: usize = 8000;

/// `FullTextSearchImpl.getFullTextConstraint` (QL §8.1, QI §4.1), from the
/// static operand's string value on.
///
/// `property_name` is the normalised `p2` (`None` for `*` with no relative
/// path), `raw_text` the operand's `getValue(STRING)` (for
/// `NOT CONTAINS`, `NotFullTextSearchImpl.getRawText`'s rewrite of it) and
/// `operand_text` the operand's own text (`'…'` or `$name`), which the
/// error names. The parser sees [`vector_query_text`]`(raw_text)`; the
/// `CONTAINS` keeps `raw_text`, not simplified.
///
/// # Errors
///
/// A syntax error is `IllegalArgumentException("Invalid expression: " +
/// operand)` caused by the parser's `ParseException`; the prefix's own
/// failures are [`vector_query_text`]'s.
pub(crate) fn full_text_constraint(
    property_name: Option<&JavaText>,
    raw_text: &JavaText,
    operand_text: &JavaText,
    settings: &Settings,
) -> Result<FullTextExpression, QueryError> {
    let query_text = vector_query_text(raw_text, settings)?;
    let base = parser::parse_text(property_name, &query_text).map_err(|error| {
        let mut message = JavaText::from("Invalid expression: ");
        message.push_text(operand_text);
        QueryError::new(ILLEGAL_ARGUMENT_EXCEPTION, message)
            .caused_by(QueryError::new(PARSE_EXCEPTION, error.message))
    })?;
    Ok(FullTextExpression::Contains {
        property: property_name.cloned(),
        raw_text: raw_text.clone(),
        base: Box::new(base),
    })
}

/// [`full_text_constraint`] of Rust texts.
///
/// # Errors
///
/// [`full_text_constraint`]'s.
#[cfg(test)]
pub(crate) fn full_text_constraint_str(
    property_name: Option<&str>,
    raw_text: &str,
    operand_text: &str,
    // The frozen interface's; no setting bears on the grammar since the
    // inference nesting bound became [`INFERENCE_NESTING_LIMIT`].
    settings: &Settings,
) -> Result<FullTextExpression, QueryError> {
    full_text_constraint(
        property_name.map(JavaText::from).as_ref(),
        &raw_text.into(),
        &operand_text.into(),
        settings,
    )
}

/// [`vector_query_str`] of a Java string: the prefix, the `?` and the
/// JSON check never look at a lone surrogate's value, so each stands in
/// as a character the text does not hold ([`JavaText::map_opaque`]).
///
/// # Errors
///
/// [`vector_query_str`]'s.
pub(crate) fn vector_query_text(
    text: &JavaText,
    settings: &Settings,
) -> Result<JavaText, QueryError> {
    let mut failure = None;
    let mapped = text.map_opaque(|text| match vector_query_str(text, settings) {
        Ok(query) => Some(query),
        Err(error) => {
            failure = Some(error);
            None
        }
    });
    match (mapped, failure) {
        (Some(query), _) => Ok(query),
        (None, Some(error)) => Err(error),
        (None, None) => unreachable!(
            "map_opaque runs out of stand-ins only for a text holding every character above U+DFFF"
        ),
    }
}

/// `new VectorQuery(text).getQueryText()` (QI §4.1 step 3): the text the
/// full-text parser sees, and the Lucene index for a `*` property.
///
/// With `text.trim()` not starting with `?`, the trimmed text. After a
/// leading `?` and a `{`, the configuration runs to the first later `?`
/// before which it is a valid JSON object (`JsonUtils.isValidJson`), and
/// the query is what follows that `?`; with no such `?`, the query is the
/// trimmed text after the leading `?`. After a `?` not followed by `{`,
/// the **untrimmed** original, the experimental compatibility mode being
/// off in the image.
///
/// # Errors
///
/// `StringIndexOutOfBoundsException` for a text that trims to `?` alone
/// (`text.charAt(0)` of the empty rest; message probed in the image's JDK
/// 21), and `R-query-stack-depth` for a configuration nested deeper than
/// [`INFERENCE_NESTING_LIMIT`], where Oak's recursive JSON check would at
/// some depth overflow the stack.
pub(crate) fn vector_query_str(text: &str, _settings: &Settings) -> Result<String, QueryError> {
    let trimmed = text.trim_matches(|character| character <= ' ');
    let Some(rest) = trimmed.strip_prefix(INFERENCE_PREFIX) else {
        return Ok(trimmed.to_owned());
    };
    match rest.as_bytes().first() {
        None => Err(QueryError::new(
            STRING_INDEX_OUT_OF_BOUNDS,
            "Index 0 out of bounds for length 0",
        )),
        Some(b'{') => {
            let Some(last_offset) = rest[1..].rfind(INFERENCE_PREFIX) else {
                return Ok(rest.to_owned());
            };
            let last_q = 1 + last_offset;
            let mut json_end = 0;
            if let Some(close_end) =
                validate_json_object_prefix(&rest[..last_q], INFERENCE_NESTING_LIMIT)?
                && let Some(ws_len) = rest.as_bytes()[close_end..]
                    .iter()
                    .position(|&byte| byte > b' ')
                && rest.as_bytes()[close_end + ws_len] == b'?'
            {
                json_end = close_end + ws_len;
            }
            let query = &rest[json_end..];
            Ok(query
                .strip_prefix(INFERENCE_PREFIX)
                .unwrap_or(query)
                .to_owned())
        }
        Some(_) => Ok(text.to_owned()),
    }
}

/// A `JsopTokenizer` token type, as far as `JsonUtils` tells them apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token {
    /// `END`.
    End,
    /// `STRING`.
    String,
    /// `NUMBER`, `TRUE`, `FALSE` or `NULL`.
    Scalar,
    /// `IDENTIFIER` or `COMMENT`.
    Other,
    /// `ERROR`: `readToken` threw, and `read` swallowed it.
    Error,
    /// A one-character token: `{ } [ ] + : , > ^ * = ; / -`.
    Punctuation(u8),
}

/// `JsopTokenizer`, reduced to token types (its token texts are never
/// read by `JsonUtils.isValidJson`).
///
/// Every token the check accepts is ASCII and a non-ASCII unit outside a
/// string or comment is an error, so the tokenizer walks UTF-8 bytes; a
/// `\` in a string skips one byte where Java skips one UTF-16 unit, and
/// either way the units or bytes skipped can only be a non-`"` part of a
/// character.
struct Tokenizer<'a> {
    /// The text.
    text: &'a [u8],
    /// `pos`.
    position: usize,
    /// `currentType`: the token read ahead.
    current: Token,
}

impl<'a> Tokenizer<'a> {
    /// `new JsopTokenizer(json)`: reads the first token ahead.
    fn new(text: &'a str) -> Self {
        let mut tokenizer = Self {
            text: text.as_bytes(),
            position: 0,
            current: Token::End,
        };
        tokenizer.read();
        tokenizer
    }

    /// `read()`: returns the token read ahead and reads the next.
    fn read(&mut self) -> Token {
        let last = self.current;
        self.current = self.read_token().unwrap_or(Token::Error);
        last
    }

    /// `matches(type)`: consume the token read ahead if it is `token`.
    fn matches(&mut self, token: Token) -> bool {
        if self.current == token {
            self.read();
            true
        } else {
            false
        }
    }

    /// `jsop.charAt(position)`; `None` where Java throws
    /// `StringIndexOutOfBoundsException`.
    fn at(&self, position: usize) -> Option<u8> {
        self.text.get(position).copied()
    }

    /// `readToken()`; `None` where it throws.
    fn read_token(&mut self) -> Option<Token> {
        let mut unit;
        loop {
            unit = match self.at(self.position) {
                None => return Some(Token::End),
                Some(unit) => unit,
            };
            if unit > b' ' {
                break;
            }
            self.position += 1;
        }
        self.position += 1;
        match unit {
            b'"' => loop {
                let next = self.at(self.position)?;
                self.position += 1;
                if next == b'"' {
                    return Some(Token::String);
                } else if next == b'\\' {
                    self.position += 1;
                }
            },
            b'{' | b'}' | b'[' | b']' | b'+' | b':' | b',' | b'>' | b'^' | b'*' | b'=' | b';' => {
                Some(Token::Punctuation(unit))
            }
            b'/' => {
                if self.at(self.position)? != b'*' {
                    return Some(Token::Punctuation(b'/'));
                }
                self.position += 1;
                loop {
                    let next = self.at(self.position)?;
                    self.position += 1;
                    if next == b'*' && self.at(self.position)? == b'/' {
                        break;
                    }
                }
                self.position += 2;
                Some(Token::Other)
            }
            b'-' => {
                let next = self.at(self.position)?;
                if next.is_ascii_digit() {
                    self.number(next)
                } else {
                    Some(Token::Punctuation(b'-'))
                }
            }
            b'0'..=b'9' => self.number(unit),
            b'a'..=b'z' => {
                let start = self.position - 1;
                while let Some(next) = self.at(self.position) {
                    if !(next.is_ascii_lowercase() || next == b'_' || next.is_ascii_digit()) {
                        break;
                    }
                    self.position += 1;
                }
                match &self.text[start..self.position] {
                    b"null" | b"true" | b"false" => Some(Token::Scalar),
                    _ => Some(Token::Other),
                }
            }
            _ => None,
        }
    }

    /// The number branch of `readToken`, `unit` being the last unit Java
    /// looked at (the first digit).
    fn number(&mut self, mut unit: u8) -> Option<Token> {
        unit = self.digits(unit);
        if unit == b'.' {
            self.position += 1;
            unit = self.digits(unit);
        }
        if unit == b'e' || unit == b'E' {
            self.position += 1;
            unit = self.at(self.position)?;
            if unit == b'+' || unit == b'-' {
                self.position += 1;
                self.at(self.position)?;
            }
            self.digits(unit);
        }
        Some(Token::Scalar)
    }

    /// Skip digits; the last unit looked at (`unit` if none was).
    fn digits(&mut self, mut unit: u8) -> u8 {
        while let Some(next) = self.at(self.position) {
            unit = next;
            if !next.is_ascii_digit() {
                break;
            }
            self.position += 1;
        }
        unit
    }
}

/// `JsonUtils.isValidJson(text, false)`: a JSON object and nothing after
/// it, as `JsopTokenizer` reads tokens (comments and identifiers are not
/// values; a top-level array is refused).
///
/// Oak recurses once per nested object or array; froe refuses past
/// `depth_limit` levels with `R-query-stack-depth`.
#[cfg(test)]
fn is_valid_json_object(text: &str, depth_limit: usize) -> Result<bool, QueryError> {
    Ok(
        validate_json_object_prefix(text, depth_limit)?.is_some_and(|close_end| {
            text.as_bytes()[close_end..]
                .iter()
                .all(|&byte| byte <= b' ')
        }),
    )
}

/// Validates a leading JSON object in `text` in a single linear pass,
/// returning the byte index immediately past the closing top-level `}`.
fn validate_json_object_prefix(
    text: &str,
    depth_limit: usize,
) -> Result<Option<usize>, QueryError> {
    let mut reader = Tokenizer::new(text);
    if reader.matches(Token::Punctuation(b'{')) {
        validate_container(&mut reader, b'}', 1, depth_limit)
    } else {
        Ok(None)
    }
}

/// `validateObject` (`close` = `}`) and `validateArray` (`]`), the opening
/// bracket consumed, `depth` levels deep. Returns the byte index right
/// past the closing top-level `close` token when valid.
fn validate_container(
    reader: &mut Tokenizer<'_>,
    close: u8,
    depth: usize,
    depth_limit: usize,
) -> Result<Option<usize>, QueryError> {
    let check_depth = |depth: usize| -> Result<(), QueryError> {
        if depth > depth_limit {
            return Err(QueryError::refused(
                "R-query-stack-depth",
                format!(
                    "the inference configuration of a full-text expression is nested deeper than {depth_limit}"
                ),
            ));
        }
        Ok(())
    };
    check_depth(depth)?;
    let mut stack = vec![(close, true)];
    while let Some(&(close, first)) = stack.last() {
        if stack.len() == 1 && reader.current == Token::Punctuation(close) {
            return Ok(Some(reader.position));
        }
        if reader.matches(Token::Punctuation(close)) {
            stack.pop();
            continue;
        }
        if !first && !reader.matches(Token::Punctuation(b',')) {
            return Ok(None);
        }
        stack.last_mut().expect("non-empty stack").1 = false;
        if close == b'}'
            && !(reader.matches(Token::String) && reader.matches(Token::Punctuation(b':')))
        {
            return Ok(None);
        }
        match reader.read() {
            Token::String | Token::Scalar => {}
            Token::Punctuation(b'{') => {
                check_depth(depth + stack.len())?;
                stack.push((b'}', true));
            }
            Token::Punctuation(b'[') => {
                check_depth(depth + stack.len())?;
                stack.push((b']', true));
            }
            _ => return Ok(None),
        }
    }
    unreachable!("top-level container close returns early")
}

#[cfg(test)]
mod tests {
    use super::full_text_constraint_str as full_text_constraint;
    use super::*;

    fn stripped(text: &str) -> String {
        vector_query_text(&JavaText::from(text), &Settings::IMAGE)
            .expect("strips")
            .into_lossy()
    }

    fn valid(json: &str) -> bool {
        is_valid_json_object(json, INFERENCE_NESTING_LIMIT).expect("checks")
    }

    #[test]
    fn the_inference_prefix_is_stripped_as_oak_strips_it() {
        assert_eq!(stripped("  hello world \t"), "hello world");
        assert_eq!(stripped(r#"?{"inferenceModelConfig":"m"}?hello"#), "hello");
        assert_eq!(stripped(r#" ?{"a":1}?  x y "#), "  x y");
        assert_eq!(stripped("?{}?"), "");
        // The first `?` inside a string does not end a valid object.
        assert_eq!(stripped(r#"?{"a":"x?y"}?q"#), "q");
        assert_eq!(stripped(r#"?{"a":{"b":[1,-2.5e+3,true,null,"s"]}}?q"#), "q");
        // No valid object before any `?`: the text after the prefix.
        assert_eq!(stripped(r#"?{"a"?b"#), r#"{"a"?b"#);
        assert_eq!(stripped(r#"?{"a":/*c*/1}?q"#), r#"{"a":/*c*/1}?q"#);
        assert_eq!(stripped("?{abc"), "{abc");
        // A `?` not followed by `{`: the untrimmed original.
        assert_eq!(stripped(" ?x "), " ?x ");
        assert_eq!(stripped("?[1]?q"), "?[1]?q");
    }

    #[test]
    fn a_lone_prefix_fails_with_string_index_out_of_bounds() {
        for text in ["?", "  ?\t"] {
            let error =
                vector_query_text(&crate::java_text::JavaText::from(text), &Settings::IMAGE)
                    .expect_err("fails");
            assert_eq!(
                error.java_class,
                "java.lang.StringIndexOutOfBoundsException"
            );
            assert_eq!(error.message, "Index 0 out of bounds for length 0");
            assert!(error.refusal.is_none());
            // Not an `IllegalArgumentException`: the JCR layer passes it on.
            assert_eq!(
                error.jcr_class(),
                Some("java.lang.StringIndexOutOfBoundsException")
            );
        }
    }

    #[test]
    fn json_objects_are_checked_as_jsop_tokenizer_reads_them() {
        // A top-level array is refused; an identifier or comment is not a
        // value; an exponent needs no digits; reading past the end (`1e`,
        // `/`, an open string) is an error token.
        let cases = [
            ("{}", true),
            (r#" { "a" : 1 , "b" : [ ] } "#, true),
            (r#"{"a":[1,[2,{}]],"b":false}"#, true),
            (r#"{"a\"b":"c\\"}"#, true),
            (r#"{"a":1.}"#, true),
            (r#"{"a":1E5}"#, true),
            (r#"{"a":"é😀"}"#, true),
            ("[1]", false),
            (r#"{"a":1,}"#, false),
            (r#"{,"a":1}"#, false),
            (r#"{"a" 1}"#, false),
            ("{1:1}", false),
            (r#"{"a":x}"#, false),
            (r#"{"a":-x}"#, false),
            (r#"{"a":1e}"#, true),
            (r#"{"a":1e"#, false),
            (r#"{"a":/"#, false),
            (r#"{"a":"x"#, false),
            (r#"{"a":1}x"#, false),
            (r#"{"a":1}}"#, false),
            (r#"{"a":1} @"#, false),
            (r#"{"a":é}"#, false),
            (r#"{"a":1"#, false),
            ("", false),
        ];
        for (json, expected) in cases {
            assert_eq!(valid(json), expected, "{json:?}");
        }
    }

    #[test]
    fn deep_nesting_is_refused_by_name() {
        let limit = INFERENCE_NESTING_LIMIT;
        // An object holding `limit - 1` nested arrays is `limit` deep.
        let at_limit = format!(
            "{{\"a\":{}{}}}",
            "[".repeat(limit - 1),
            "]".repeat(limit - 1)
        );
        assert!(valid(&at_limit));
        let deeper = format!("?{{\"a\":{}{}}}?q", "[".repeat(limit), "]".repeat(limit));
        let error = vector_query_text(&crate::java_text::JavaText::from(&deeper), &Settings::IMAGE)
            .expect_err("refused");
        assert_eq!(error.refusal, Some("R-query-stack-depth"));
        assert!(error.to_string().starts_with("R-query-stack-depth: "));
        let error =
            full_text_constraint(None, &deeper, "'…'", &Settings::IMAGE).expect_err("refused");
        assert_eq!(error.refusal, Some("R-query-stack-depth"));
        // Nesting that fails before it gets deep is not refused.
        assert_eq!(
            stripped(&format!("?{{x{}?q", "[".repeat(10_000))),
            format!("{{x{}?q", "[".repeat(10_000))
        );
    }

    #[test]
    fn inference_prefix_scan_is_linear_over_many_question_marks() {
        let many_questions = format!(r#"?{{"a":"{}"#, "?".repeat(200_000));
        let started = std::time::Instant::now();
        assert_eq!(stripped(&many_questions), &many_questions[1..]);
        assert!(
            started.elapsed() < std::time::Duration::from_secs(1),
            "200k-question scan took {:?}",
            started.elapsed()
        );

        assert_eq!(stripped(r#"?{"k":"a?b"}?hello"#), "hello");

        let limit = INFERENCE_NESTING_LIMIT;
        let deep_without_q = format!(
            "?{{\"a\":{}{}}}",
            "[".repeat(limit + 50),
            "]".repeat(limit + 50)
        );
        assert_eq!(stripped(&deep_without_q), &deep_without_q[1..]);

        let deep_with_q = format!("{deep_without_q}?hello");
        let err = vector_query_text(&JavaText::from(&deep_with_q), &Settings::IMAGE)
            .expect_err("deep nesting with trailing ? is refused");
        assert_eq!(err.refusal, Some("R-query-stack-depth"));
    }

    #[test]
    fn the_constraint_wraps_the_parsed_text_and_keeps_the_raw_text() {
        let raw = r#"?{"m":1}?hello world"#;
        let constraint =
            full_text_constraint(Some("title"), raw, "'x'", &Settings::IMAGE).expect("parses");
        let FullTextExpression::Contains {
            property,
            raw_text,
            base,
        } = &constraint
        else {
            panic!("a CONTAINS");
        };
        assert_eq!(
            property.as_ref().and_then(|text| text.as_str()),
            Some("title")
        );
        assert_eq!(raw_text, raw);
        assert_eq!(base.text_form(), r#"title:"hello" title:"world""#);
        assert_eq!(constraint.text_form(), r#"title:"hello" title:"world""#);
    }

    #[test]
    fn a_syntax_error_is_an_invalid_expression() {
        let error = full_text_constraint(None, r#""a b"~2"#, r#"'"a b"~2'"#, &Settings::IMAGE)
            .expect_err("fails");
        assert_eq!(error.java_class, "java.lang.IllegalArgumentException");
        assert_eq!(error.message, r#"Invalid expression: '"a b"~2'"#);
        let cause = error.cause.as_deref().expect("a cause");
        assert_eq!(cause.java_class, "java.text.ParseException");
        assert_eq!(
            cause.message,
            r#"FullText expression: "a b"(*)~2; expected: space"#
        );
        assert_eq!(
            error.jcr_class(),
            Some("javax.jcr.query.InvalidQueryException")
        );
        // Trailing spaces are trimmed before parsing: no error for them.
        assert!(full_text_constraint(None, "a OR b  ", "$x", &Settings::IMAGE).is_ok());
        let error =
            full_text_constraint(None, "?{}?", "$x", &Settings::IMAGE).expect_err("no term");
        assert_eq!(
            error.cause.expect("a cause").message,
            "FullText expression: (*); expected: term"
        );
    }

    /// `sql2-fulltext.txt` from Oak's `oak-core` test resources, replayed
    /// as Oak evaluates `CONTAINS` without a full-text index (QL §8.6):
    /// with `fullTextComparisonWithoutIndex` on, the expected rows; with
    /// the image's setting (off), none. Oak 1.90.0's own tests no longer
    /// run this file.
    #[test]
    fn every_sql2_fulltext_vector_holds() {
        let fixture = include_str!("../../../../tests/fixtures/query/sql2-fulltext.txt");
        let mut nodes: Vec<(String, Vec<(String, String)>)> = Vec::new();
        let mut lines = fixture.lines().peekable();
        let mut queries = 0;
        while let Some(line) = lines.next() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(change) = line.strip_prefix("commit / ") {
                apply_commit(&mut nodes, change);
                continue;
            }
            assert!(line.starts_with("select"), "unexpected line {line:?}");
            let mut statement = line.to_owned();
            while let Some(next) = lines.peek().filter(|next| next.starts_with(' ')) {
                statement.push_str(next);
                lines.next();
            }
            let mut expected = Vec::new();
            for result in lines.by_ref() {
                if result.is_empty() {
                    break;
                }
                expected.push(result.to_owned());
            }
            let (property, text) = contains_arguments(&statement);
            let property = (property != "*").then_some(property.as_str());
            let operand = format!("'{text}'");
            let constraint =
                full_text_constraint(property, &text, &operand, &Settings::IMAGE).expect("parses");
            let with_comparison: Vec<String> = nodes
                .iter()
                .filter(|(name, properties)| {
                    evaluation_text(name, properties, property)
                        .is_some_and(|value| constraint.evaluate(&value))
                })
                .map(|(name, _)| format!("/{name}"))
                .collect();
            assert_eq!(with_comparison, expected, "{statement}");
            queries += 1;
        }
        assert_eq!(queries, 2);
        let image = Settings::IMAGE;
        assert!(
            !image.full_text_comparison_without_index,
            "in the image, these queries by traversal return no rows"
        );
        assert!(nodes.is_empty(), "the fixture removes what it adds");
    }

    /// `commit / + "name": { "p": "v", … }` or `commit / - "name"`, for
    /// children of the root with string properties.
    fn apply_commit(nodes: &mut Vec<(String, Vec<(String, String)>)>, change: &str) {
        let quoted: Vec<&str> = change.split('"').skip(1).step_by(2).collect();
        if change.starts_with('+') {
            let properties = quoted[1..]
                .chunks(2)
                .map(|pair| (pair[0].to_owned(), pair[1].to_owned()))
                .collect();
            nodes.push((quoted[0].to_owned(), properties));
        } else {
            nodes.retain(|(name, _)| name != quoted[0]);
        }
    }

    /// The property and text of the statement's `contains(p, 't')`.
    fn contains_arguments(statement: &str) -> (String, String) {
        let arguments = statement.split_once("contains(").expect("a contains").1;
        let (property, rest) = arguments.split_once(',').expect("two arguments");
        let text = rest.split('\'').nth(1).expect("a literal");
        (property.trim().to_owned(), text.to_owned())
    }

    /// The text `FullTextSearchImpl.evaluate` builds for a node below the
    /// root: the property's value, or the node's name and every property
    /// value, each followed by a space; `None` for a missing property.
    fn evaluation_text(
        name: &str,
        properties: &[(String, String)],
        property: Option<&str>,
    ) -> Option<Vec<u16>> {
        let mut text = String::new();
        if let Some(wanted) = property {
            let (_, value) = properties.iter().find(|(key, _)| key == wanted)?;
            text.push_str(value);
            text.push(' ');
        } else {
            text.push_str(name);
            text.push(' ');
            for (_, value) in properties {
                text.push_str(value);
                text.push(' ');
            }
        }
        Some(text.encode_utf16().collect())
    }
}
