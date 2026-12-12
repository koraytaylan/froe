//! `SimpleExcerptProvider` (QL §12.8, `docs/analysis/query-excerpts.md`):
//! the excerpt `Row.getValue` answers for a `rep:excerpt…` column the
//! statement did not select (OAK-318), and the `<div><span>` wrapping of an
//! index's excerpt.
//!
//! Text is UTF-16 units, as Java's `String`s are: escaping, the search,
//! the word-boundary tests and the `<strong>` marks all work per unit, so a
//! mark can split a surrogate pair. Such a result has an unpaired
//! surrogate, which the [`PropertyValue`] returned keeps exactly
//! ([`JavaText`]).
//!
//! Ported from Oak 1.90.0 `oak-core` `query/SimpleExcerptProvider.java`
//! and `query/ResultRowImpl.java` (`getValue`, `getFallbackExcerpt`),
//! `oak-commons` `commons/PathUtils.java` (`getParentPath`, `getName`,
//! `elements`) and Jackrabbit 2.22.3 `jackrabbit-jcr-commons`
//! `util/Text.java` (`encodeIllegalXMLCharacters`) (Apache-2.0). The JDK
//! behaviour (`String.equalsIgnoreCase`, `Character.isLetterOrDigit`,
//! `Pattern.CASE_INSENSITIVE` on a quoted literal, `substring`'s message)
//! is from the Java SE 21 Javadoc and the probe the specification records.

use std::collections::BTreeSet;

use crate::java::equals_ignore_case;
use crate::java::unicode::character::is_letter_or_digit;
use crate::query::QueryError;
use crate::query::model::ast::{Constraint, StaticOperand};
use crate::query::model::settings::Settings;
use crate::query::model::values::{BinaryReference, JavaText, PropertyType, PropertyValue, Value};

/// `QueryConstants.REP_EXCERPT`.
pub(crate) const REP_EXCERPT: &str = "rep:excerpt";
/// `SimpleExcerptProvider.REP_EXCERPT_FN`.
pub(crate) const REP_EXCERPT_FN: &str = "rep:excerpt(.)";
/// `EXCERPT_BEGIN`.
const EXCERPT_BEGIN: &str = "<div><span>";
/// `EXCERPT_END`.
const EXCERPT_END: &str = "</span></div>";
/// `getFallbackExcerpt` keeps a simple excerpt longer than this many
/// units: `"<div><span></span></div>".length()`, an empty text.
const EMPTY_EXCERPT_LENGTH: usize = 24;
/// `java.lang.StringIndexOutOfBoundsException`.
const STRING_INDEX_OUT_OF_BOUNDS: &str = "java.lang.StringIndexOutOfBoundsException";

/// The session's `Tree` of a result row, as the excerpt reads it.
pub(crate) trait ExcerptTree: Sized {
    /// `getProperties()`, in the node's property order, keeping those
    /// whose type tag is STRING (single or multi-valued) and every value
    /// of each. Hidden (`:`) properties are not visible through a `Tree`.
    ///
    /// # Errors
    ///
    /// A store read error.
    fn string_properties(&self) -> Result<Vec<(String, Vec<String>)>, QueryError>;

    /// `hasChild(name) ? getChild(name) : null`.
    ///
    /// # Errors
    ///
    /// A store read error.
    fn child(&self, name: &str) -> Result<Option<Self>, QueryError>;
}

/// `ResultRowImpl.getValue(column)` for a `column` that starts with
/// `rep:excerpt` and is not one of the statement's columns (OAK-318).
///
/// * `path` is the row's `getPath()`; `tree` is `query.getTree(path)` when
///   it exists, `None` otherwise.
/// * `selected_excerpt` is the row's value of a selected `rep:excerpt`
///   column, `None` when there is none or it is null.
/// * `constraint` is `QueryImpl.getConstraint()` after `init` (`None`
///   without a `WHERE`), whose full-text literals are highlighted.
///
/// # Errors
///
/// `StringIndexOutOfBoundsException` from the column name (the bare
/// `rep:excerpt`, QL §12.8), a store read error, or a literal froe cannot
/// yet convert to a string.
pub(crate) fn unselected_excerpt<T: ExcerptTree>(
    column: &str,
    path: &str,
    tree: Option<&T>,
    selected_excerpt: Option<&PropertyValue>,
    constraint: Option<&Constraint>,
    settings: &Settings,
) -> Result<PropertyValue, QueryError> {
    if let Some(value) = selected_excerpt
        && (column == REP_EXCERPT || column == REP_EXCERPT_FN)
    {
        return index_excerpt(value);
    }
    // `getFallbackExcerpt`.
    if let Some(excerpt) = simple_excerpt(column, tree, constraint, settings)?
        && excerpt.len() > EMPTY_EXCERPT_LENGTH
    {
        return Ok(string_value(JavaText::from_units(&excerpt)));
    }
    if let Some(value) = selected_excerpt {
        return index_excerpt(value);
    }
    Ok(string_value(path.into()))
}

/// `SimpleExcerptProvider.getExcerpt(path, column, query, true)`: `None`
/// where Oak returns null (no tree, or a missing node on the column's
/// relative path).
///
/// # Errors
///
/// As [`unselected_excerpt`].
pub(crate) fn simple_excerpt<T: ExcerptTree>(
    column: &str,
    tree: Option<&T>,
    constraint: Option<&Constraint>,
    settings: &Settings,
) -> Result<Option<Vec<u16>>, QueryError> {
    let Some(root) = tree else {
        return Ok(None);
    };
    let mut property = extract_excerpt_property(column)?;
    let mut descendant: Option<T> = None;
    if let Some(relative) = property.as_deref()
        && relative.contains('/')
    {
        for element in elements(parent_path(relative)) {
            let next = match &descendant {
                Some(node) => node.child(element)?,
                None => root.child(element)?,
            };
            match next {
                Some(node) => descendant = Some(node),
                None => return Ok(None),
            }
        }
        property = Some(name(relative).to_owned());
    }
    let node = descendant.as_ref().unwrap_or(root);
    let mut text = Vec::new();
    let mut separator = false;
    for (name, values) in node.string_properties()? {
        if property
            .as_deref()
            .is_none_or(|wanted| equals_ignore_case(wanted, &name))
        {
            if separator {
                text.push(u16::from(b' '));
            }
            separator = true;
            for value in values {
                text.extend(value.encode_utf16());
            }
        }
    }
    let searched = full_text_literals(constraint)?;
    Ok(Some(highlight(
        &text,
        &searched,
        settings.case_sensitive_highlight,
    )))
}

/// `SimpleExcerptProvider.getExcerpt(PropertyValue)`: the value's
/// `toString()` (its values joined with `,`) split at `,`, each piece
/// trimmed, the empty ones dropped, the rest concatenated and wrapped,
/// unescaped.
///
/// # Errors
///
/// A value froe cannot yet convert to a string (a stored binary).
pub(crate) fn index_excerpt(value: &PropertyValue) -> Result<PropertyValue, QueryError> {
    let comma = u16::from(b',');
    let mut joined: Vec<u16> = Vec::new();
    for (position, value) in value.values.iter().enumerate() {
        if position > 0 {
            joined.push(comma);
        }
        joined.extend_from_slice(&value_text(value)?.units());
    }
    let mut excerpt: Vec<u16> = EXCERPT_BEGIN.encode_utf16().collect();
    for piece in joined.split(|&unit| unit == comma) {
        excerpt.extend_from_slice(crate::query::language::fulltext::parser::java_trim(piece));
    }
    excerpt.extend(EXCERPT_END.encode_utf16());
    Ok(string_value(JavaText::from_units(&excerpt)))
}

/// `extractExcerptProperty(column)`: `None` for `rep:excerpt(.)` in any
/// case, else `column.substring(indexOf("(") + 1, indexOf(")"))`.
///
/// # Errors
///
/// Java's `StringIndexOutOfBoundsException` where the range is reversed,
/// as for the bare `rep:excerpt`: `Range [0, -1) out of bounds for
/// length 11`.
pub(crate) fn extract_excerpt_property(column: &str) -> Result<Option<String>, QueryError> {
    if equals_ignore_case(REP_EXCERPT_FN, column) {
        return Ok(None);
    }
    let units: Vec<u16> = column.encode_utf16().collect();
    let index_of = |wanted: u8| {
        units
            .iter()
            .position(|&unit| unit == u16::from(wanted))
            .map_or(-1, |at| i64::try_from(at).unwrap_or(i64::MAX))
    };
    let begin = index_of(b'(') + 1;
    let end = index_of(b')');
    if begin > end {
        return Err(QueryError::new(
            STRING_INDEX_OUT_OF_BOUNDS,
            format!(
                "Range [{begin}, {end}) out of bounds for length {}",
                units.len()
            ),
        ));
    }
    // Both ends sit next to an ASCII parenthesis (or at 0), so the units
    // between them are whole characters.
    let range = usize::try_from(begin).unwrap_or(0)..usize::try_from(end).unwrap_or(0);
    Ok(Some(String::from_utf16_lossy(&units[range])))
}

/// `highlight(text, searchToken)`: `text` escaped, every whole-word match
/// of each search token wrapped in `<strong>`, the whole wrapped in
/// `<div><span>`. `searched` are the full-text literals, which are
/// tokenized here.
pub(crate) fn highlight(text: &[u16], searched: &[String], case_sensitive: bool) -> Vec<u16> {
    let escaped = encode_illegal_xml_characters(text);
    let mut marked = vec![false; escaped.len()];
    for token in tokenize(searched) {
        highlight_token(&escaped, &mut marked, &token, case_sensitive);
    }
    let mut excerpt: Vec<u16> = EXCERPT_BEGIN.encode_utf16().collect();
    let mut strong = false;
    for (&unit, &mark) in escaped.iter().zip(&marked) {
        if mark && !strong {
            strong = true;
            excerpt.extend("<strong>".encode_utf16());
        } else if !mark && strong {
            strong = false;
            excerpt.extend("</strong>".encode_utf16());
        }
        excerpt.push(unit);
    }
    if strong {
        excerpt.extend("</strong>".encode_utf16());
    }
    excerpt.extend(EXCERPT_END.encode_utf16());
    excerpt
}

/// `extractFulltext(constraint)`: the string value of every
/// `FullTextSearchImpl` (or `NotFullTextSearchImpl`) whose expression is
/// a literal, through `AndImpl` and `OrImpl` only.
fn full_text_literals(constraint: Option<&Constraint>) -> Result<Vec<String>, QueryError> {
    fn collect(constraint: &Constraint, out: &mut Vec<String>) -> Result<(), QueryError> {
        match constraint {
            Constraint::FullTextSearch { expression, .. } => match expression {
                StaticOperand::Literal(value) => {
                    if let Some(first) = value.values.first() {
                        // A literal of the statement: Rust text.
                        out.push(value_text(first)?.into_lossy());
                    }
                }
                StaticOperand::BindVariable(_) => {}
                // Oak's parser has already converted it to a `LiteralImpl`.
                StaticOperand::Cast { .. } => return Err(QueryError::not_built("1319")),
            },
            Constraint::And(children) | Constraint::Or(children) => {
                for child in children {
                    collect(child, out)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    let mut out = Vec::new();
    if let Some(constraint) = constraint {
        collect(constraint, &mut out)?;
    }
    Ok(out)
}

/// One value's `getValue(Type.STRING)` form.
fn value_text(value: &Value) -> Result<JavaText, QueryError> {
    Ok(match value {
        Value::String(text) => text.clone(),
        Value::Date(text) | Value::StoredDecimal(text) => JavaText::from(text),
        Value::Long(number) => number.to_string().into(),
        Value::Double(number) => crate::java_number::double_to_string(*number).into(),
        Value::Decimal(number) => number.to_string().into(),
        Value::Boolean(flag) => flag.to_string().into(),
        // A literal cast to BINARY holds its string's UTF-8 bytes.
        Value::Binary(BinaryReference::Bytes(bytes) | BinaryReference::Created(bytes)) => {
            String::from_utf8_lossy(bytes).into_owned().into()
        }
        Value::Binary(BinaryReference::Stored(_)) => return Err(QueryError::not_built("1319")),
    })
}

/// `PropertyValues.newString(text)`.
fn string_value(text: JavaText) -> PropertyValue {
    PropertyValue::single(PropertyType::String, Value::String(text))
}

/// `tokenize(Set<String>)`: each literal split at spaces outside quotes;
/// `"` and `'` open and close a quoted token. A set, so order and repeats
/// do not matter.
fn tokenize(searched: &[String]) -> BTreeSet<Vec<u16>> {
    let mut out = BTreeSet::new();
    for text in searched {
        let mut token: Vec<u16> = Vec::new();
        let mut quote = false;
        for character in text.chars() {
            match character {
                ' ' if quote => token.push(u16::from(b' ')),
                ' ' => {
                    if !token.is_empty() {
                        out.insert(std::mem::take(&mut token));
                    }
                }
                '"' | '\'' if quote => {
                    quote = false;
                    if !token.is_empty() {
                        out.insert(std::mem::take(&mut token));
                    }
                }
                '"' | '\'' => quote = true,
                other => {
                    let mut buffer = [0u16; 2];
                    token.extend_from_slice(other.encode_utf16(&mut buffer));
                }
            }
        }
        if !token.is_empty() {
            out.insert(token);
        }
    }
    out
}

/// `highlight(text, highlightBits, token)`: marks each match of `token`
/// that starts and ends at a word boundary; a token ending in `*` (not
/// `*` alone) matches its prefix and runs on to the next delimiter.
fn highlight_token(text: &[u16], marked: &mut [bool], token: &[u16], case_sensitive: bool) {
    let star = u16::from(b'*');
    let (token, like) = match token.split_last() {
        Some((&last, _)) if last == star && token.len() == 1 => return,
        Some((&last, prefix)) if last == star => (prefix, true),
        _ => (token, false),
    };
    let mut index = 0;
    while index < text.len() {
        let Some(found) = index_of(text, token, index, case_sensitive) else {
            break;
        };
        index = found;
        let mut end = index + token.len();
        if like {
            while end < text.len() && !is_delimiter(code_point_at(text, end)) {
                end += 1;
            }
        }
        let start_ok = index == 0 || is_delimiter(code_point_at(text, index - 1));
        let end_ok = end == text.len() || is_delimiter(code_point_at(text, end));
        if start_ok && end_ok {
            marked[index..end].fill(true);
        }
        index = end;
    }
}

/// `indexOfSearchText`: `text.indexOf(token, from)`, or, by default,
/// `Pattern.compile(Pattern.quote(token), CASE_INSENSITIVE)` found from
/// `from`. Without `UNICODE_CASE` only ASCII letters fold (Javadoc; the
/// probe of `query-excerpts.md` §3 confirms it on `Ä`, `K`, `ſ`, `İ`,
/// `ß`, `µ`, Deseret and ASCII punctuation).
fn index_of(text: &[u16], token: &[u16], from: usize, case_sensitive: bool) -> Option<usize> {
    let fold = |unit: u16| {
        if (u16::from(b'A')..=u16::from(b'Z')).contains(&unit) {
            unit + 32
        } else {
            unit
        }
    };
    let last = text.len().checked_sub(token.len())?;
    (from..=last).find(|&start| {
        text[start..start + token.len()]
            .iter()
            .zip(token)
            .all(|(&have, &want)| have == want || (!case_sensitive && fold(have) == fold(want)))
    })
}

/// `isDelimeter(codePoint)`: not `Character.isLetterOrDigit`.
fn is_delimiter(point: u32) -> bool {
    !is_letter_or_digit(point)
}

/// `String.codePointAt(at)`: a pair from a high surrogate followed by a
/// low one, else the unit alone (a low surrogate stands for itself).
fn code_point_at(text: &[u16], at: usize) -> u32 {
    let unit = text[at];
    if (0xD800..0xDC00).contains(&unit)
        && let Some(&low) = text.get(at + 1)
        && (0xDC00..0xE000).contains(&low)
    {
        return 0x10000 + ((u32::from(unit) - 0xD800) << 10) + (u32::from(low) - 0xDC00);
    }
    u32::from(unit)
}

/// `Text.encodeIllegalXMLCharacters`: `<`, `>`, `&`, `"`, `'` as `&lt;`,
/// `&gt;`, `&amp;`, `&quot;`, `&apos;`.
fn encode_illegal_xml_characters(text: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(text.len());
    for &unit in text {
        let entity = match u8::try_from(unit) {
            Ok(b'<') => "&lt;",
            Ok(b'>') => "&gt;",
            Ok(b'&') => "&amp;",
            Ok(b'"') => "&quot;",
            Ok(b'\'') => "&apos;",
            _ => {
                out.push(unit);
                continue;
            }
        };
        out.extend(entity.encode_utf16());
    }
    out
}

/// `PathUtils.getParentPath` (assertions off).
fn parent_path(path: &str) -> &str {
    if path.is_empty() || path == "/" {
        return path;
    }
    match path.rfind('/') {
        Some(0) => "/",
        Some(at) => &path[..at],
        None => "",
    }
}

/// `PathUtils.getName` (assertions off).
fn name(path: &str) -> &str {
    if path.is_empty() || path == "/" {
        return "";
    }
    path.rfind('/').map_or(path, |at| &path[at + 1..])
}

/// `PathUtils.elements` (assertions off): the names between slashes,
/// empty ones included, without a leading empty one for an absolute path
/// or a trailing one after a final slash.
fn elements(path: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut position = usize::from(path.starts_with('/'));
    while position < path.len() {
        let end = path[position..]
            .find('/')
            .map_or(path.len(), |offset| position + offset);
        out.push(&path[position..end]);
        position = end + 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::java::unicode::character::{to_lower_case, to_upper_case};

    /// A node of the tests' tree: its STRING properties and children.
    #[derive(Clone, Default)]
    struct Node {
        properties: Vec<(String, Vec<String>)>,
        children: Vec<(String, Node)>,
    }

    impl Node {
        fn with(properties: &[(&str, &[&str])]) -> Self {
            Self {
                properties: properties
                    .iter()
                    .map(|(name, values)| {
                        let values = values.iter().map(|&value| value.to_owned()).collect();
                        ((*name).to_owned(), values)
                    })
                    .collect(),
                children: Vec::new(),
            }
        }
    }

    impl ExcerptTree for Node {
        fn string_properties(&self) -> Result<Vec<(String, Vec<String>)>, QueryError> {
            Ok(self.properties.clone())
        }

        fn child(&self, name: &str) -> Result<Option<Self>, QueryError> {
            Ok(self
                .children
                .iter()
                .find(|(child, _)| child == name)
                .map(|(_, node)| node.clone()))
        }
    }

    /// The probe's `\uXXXX` escapes as UTF-16 units; anything else as is.
    fn unescape(text: &str) -> Vec<u16> {
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut out = Vec::new();
        let mut at = 0;
        while at < units.len() {
            if units[at] == u16::from(b'\\') && units.get(at + 1) == Some(&u16::from(b'u')) {
                let hex = String::from_utf16(&units[at + 2..at + 6]).unwrap();
                out.push(u16::from_str_radix(&hex, 16).unwrap());
                at += 6;
            } else {
                out.push(units[at]);
                at += 1;
            }
        }
        out
    }

    fn text(units: &[u16]) -> String {
        String::from_utf16(units).unwrap()
    }

    fn literal(text: &str) -> StaticOperand {
        StaticOperand::Literal(string_value(text.into()))
    }

    fn contains(text: &str, negated: bool) -> Constraint {
        Constraint::FullTextSearch {
            selector_name: "s".to_owned(),
            relative_path: None,
            property_name: None,
            expression: literal(text),
            negated,
        }
    }

    fn existence() -> Constraint {
        Constraint::PropertyExistence {
            selector_name: "s".to_owned(),
            property_name: "k".to_owned(),
        }
    }

    fn string_of(value: &PropertyValue) -> &str {
        match value.values.as_slice() {
            [Value::String(text)] => text.lossy(),
            other => panic!("not a single string: {other:?}"),
        }
    }

    /// `query-excerpts.md` §6: every row the probe recorded against Oak's
    /// own `SimpleExcerptProvider` and `String.equalsIgnoreCase` in the
    /// pinned image.
    #[test]
    fn every_probe_row_matches_oak() {
        for row in PROBE.lines() {
            let (input, expected) = row.split_once('\t').unwrap();
            let fields: Vec<String> = input
                .split('|')
                .map(|field| text(&unescape(field)))
                .collect();
            let expected = if expected == "<empty>" {
                Vec::new()
            } else {
                unescape(expected)
            };
            let actual: Vec<u16> = match fields[0].as_str() {
                "hl" => highlight(
                    &fields[1].encode_utf16().collect::<Vec<_>>(),
                    &fields[2..],
                    false,
                ),
                "prop" => match extract_excerpt_property(&fields[1]) {
                    Ok(Some(property)) => property.encode_utf16().collect(),
                    Ok(None) => "null".encode_utf16().collect(),
                    Err(error) => format!("threw {}: {}", error.java_class, error.message.lossy())
                        .encode_utf16()
                        .collect(),
                },
                "idx" => {
                    let excerpt = index_excerpt(&string_value(fields[1].clone().into())).unwrap();
                    // Exactly, an unpaired surrogate included.
                    match excerpt.values.as_slice() {
                        [Value::String(text)] => text.units().into_owned(),
                        other => panic!("not a single string: {other:?}"),
                    }
                }
                "eic" => equals_ignore_case(&fields[1], &fields[2])
                    .to_string()
                    .encode_utf16()
                    .collect(),
                other => panic!("unknown probe row {other}"),
            };
            assert_eq!(
                String::from_utf16_lossy(&actual),
                String::from_utf16_lossy(&expected),
                "{row}"
            );
            assert_eq!(actual, expected, "{row}");
        }
    }

    /// A highlight that splits a pair (probe row `hl|ab𝐀 cd|a*`)
    /// reaches the row's value with both halves unpaired, as Oak's
    /// `PropertyValues.newString` holds them (plan 0013, the UTF-16
    /// follow-up).
    #[test]
    fn a_split_pair_reaches_the_row_value_exactly() {
        let node = Node::with(&[("text", &["ab\u{1D400} cd"])]);
        let constraint = Constraint::And(vec![existence(), contains("a*", false)]);
        let value = unselected_excerpt(
            "rep:excerpt(text)",
            "/x",
            Some(&node),
            None,
            Some(&constraint),
            &Settings::IMAGE,
        )
        .expect("an excerpt");
        let mut expected: Vec<u16> = "<div><span><strong>ab".encode_utf16().collect();
        expected.push(0xD835);
        expected.extend("</strong>".encode_utf16());
        expected.push(0xDC00);
        expected.extend(" cd</span></div>".encode_utf16());
        assert_eq!(
            value.values,
            [Value::String(JavaText::from_units(&expected))]
        );
    }

    /// `query-excerpts.md` §7: the node of QL §12.8, through
    /// `Row.getValue` of columns the statement did not select.
    #[test]
    fn unselected_columns_answer_as_the_image_did() {
        let path = "/content/oracle/x/e1";
        let html = "x <b>Alpha</b> & 'alphas' \"q\" alpha-beta ALPHA";
        let node = Node::with(&[
            ("html", &[html]),
            ("kind", &["x"]),
            ("text", &["alpha"]),
            ("html2", &["second alpha"]),
        ]);
        let constraint = Constraint::And(vec![existence(), contains("alpha", false)]);
        let settings = Settings::IMAGE;
        let value = |column: &str| {
            unselected_excerpt(
                column,
                path,
                Some(&node),
                None,
                Some(&constraint),
                &settings,
            )
            .map(|value| string_of(&value).to_owned())
        };
        let escaped = "x &lt;b&gt;<strong>Alpha</strong>&lt;/b&gt; &amp; &apos;alphas&apos; \
                       &quot;q&quot; <strong>alpha</strong>-beta <strong>ALPHA</strong>";
        let error = value("rep:excerpt").unwrap_err();
        assert_eq!(
            error.java_class,
            "java.lang.StringIndexOutOfBoundsException"
        );
        assert_eq!(error.message, "Range [0, -1) out of bounds for length 11");
        assert_eq!(
            value("rep:excerpt(.)").unwrap(),
            format!(
                "<div><span>{escaped} x <strong>alpha</strong> second <strong>alpha</strong></span></div>"
            )
        );
        assert_eq!(
            value("rep:excerpt(text)").unwrap(),
            "<div><span><strong>alpha</strong></span></div>"
        );
        assert_eq!(
            value("rep:excerpt(HTML)").unwrap(),
            format!("<div><span>{escaped}</span></div>")
        );
        assert_eq!(value("rep:excerpt(nothing)").unwrap(), path);
    }

    /// `query-excerpts.md` §7: what `getFallbackExcerpt` does without a
    /// node, with a selected excerpt, and with relative property paths.
    #[test]
    fn the_fallbacks_follow_result_row_impl() {
        let settings = Settings::IMAGE;
        let path = "/a";
        let mut node = Node::with(&[("t", &["one", "two"]), ("u", &["x"])]);
        let mut child = Node::with(&[("t", &["inner"])]);
        child
            .children
            .push(("d".to_owned(), Node::with(&[("t", &["deep"])])));
        node.children.push(("c".to_owned(), child));
        let selected = string_value(" a , b ".into());
        let answer = |column: &str, tree: Option<&Node>, selected: Option<&PropertyValue>| {
            unselected_excerpt(column, path, tree, selected, None, &settings)
                .map(|value| string_of(&value).to_owned())
        };
        // No tree: null before the column is read, so no exception.
        assert_eq!(answer("rep:excerpt", None, None).unwrap(), path);
        assert_eq!(
            answer("rep:excerpt", None, Some(&selected)).unwrap(),
            "<div><span>ab</span></div>"
        );
        // A selected `rep:excerpt` answers `rep:excerpt(.)` (exact case)
        // without the node.
        assert_eq!(
            answer("rep:excerpt(.)", Some(&node), Some(&selected)).unwrap(),
            "<div><span>ab</span></div>"
        );
        assert_eq!(
            answer("REP:EXCERPT(.)", Some(&node), Some(&selected)).unwrap(),
            "<div><span>onetwo x</span></div>"
        );
        // An empty simple excerpt (24 units) falls back to the selected
        // value, then to the path.
        assert_eq!(
            answer("rep:excerpt(none)", Some(&node), Some(&selected)).unwrap(),
            "<div><span>ab</span></div>"
        );
        assert_eq!(answer("rep:excerpt()", Some(&node), None).unwrap(), path);
        // Multi-valued strings join without a separator.
        assert_eq!(
            answer("rep:excerpt(T)", Some(&node), None).unwrap(),
            "<div><span>onetwo</span></div>"
        );
        // Relative paths walk children; a missing one is null.
        assert_eq!(
            answer("rep:excerpt(c/t)", Some(&node), None).unwrap(),
            "<div><span>inner</span></div>"
        );
        assert_eq!(
            answer("rep:excerpt(c/d/t)", Some(&node), None).unwrap(),
            "<div><span>deep</span></div>"
        );
        assert_eq!(
            answer("rep:excerpt(/t)", Some(&node), None).unwrap(),
            "<div><span>onetwo</span></div>"
        );
        assert_eq!(answer("rep:excerpt(x/t)", Some(&node), None).unwrap(), path);
        assert_eq!(answer("rep:excerpt(c/)", Some(&node), None).unwrap(), path);
        assert_eq!(
            answer("rep:excerpt(c//t)", Some(&node), None).unwrap(),
            "<div><span>inner</span></div>"
        );
        assert_eq!(
            answer("rep:excerpt(c//d/t)", Some(&node), None).unwrap(),
            path
        );
    }

    /// `query-excerpts.md` §4: the literals `extractFulltext` collects.
    #[test]
    fn search_tokens_come_from_literal_full_text_conditions() {
        let settings = Settings::IMAGE;
        let node = Node::with(&[("t", &["one two three"])]);
        let excerpt = |constraint: &Constraint| {
            let units = simple_excerpt("rep:excerpt(.)", Some(&node), Some(constraint), &settings)
                .unwrap()
                .unwrap();
            text(&units)
        };
        let both = Constraint::Or(vec![
            contains("one", false),
            Constraint::And(vec![existence(), contains("three", true)]),
        ]);
        assert_eq!(
            excerpt(&both),
            "<div><span><strong>one</strong> two <strong>three</strong></span></div>"
        );
        // Not through `NotImpl`, and not from a bind variable.
        let hidden = Constraint::And(vec![
            Constraint::Not(Box::new(contains("one", false))),
            Constraint::FullTextSearch {
                selector_name: "s".to_owned(),
                relative_path: None,
                property_name: None,
                expression: StaticOperand::BindVariable("x".to_owned()),
                negated: false,
            },
        ]);
        assert_eq!(excerpt(&hidden), "<div><span>one two three</span></div>");
        // A non-string literal is highlighted by its string form.
        let number = Constraint::FullTextSearch {
            selector_name: "s".to_owned(),
            relative_path: None,
            property_name: None,
            expression: StaticOperand::Literal(PropertyValue::single(
                PropertyType::Long,
                Value::Long(2),
            )),
            negated: false,
        };
        let node = Node::with(&[("t", &["1 2 3"])]);
        let units = simple_excerpt("rep:excerpt(.)", Some(&node), Some(&number), &settings)
            .unwrap()
            .unwrap();
        assert_eq!(
            text(&units),
            "<div><span>1 <strong>2</strong> 3</span></div>"
        );
    }

    /// `query-excerpts.md` §5: `oak.query.caseSensitiveHighlight`.
    #[test]
    fn case_sensitive_highlight_uses_index_of() {
        let units: Vec<u16> = "Fox fox".encode_utf16().collect();
        let searched = ["fox".to_owned()];
        assert_eq!(
            text(&highlight(&units, &searched, true)),
            "<div><span>Fox <strong>fox</strong></span></div>"
        );
        assert_eq!(
            text(&highlight(&units, &searched, false)),
            "<div><span><strong>Fox</strong> <strong>fox</strong></span></div>"
        );
    }

    /// The ASCII-only folding agrees with froe's clean-room
    /// `java.util.regex` on `(?i)` literals over the BMP's first block of
    /// cased letters and every ASCII unit.
    #[test]
    fn folding_agrees_with_the_regex_port() {
        for first in 0u32..0x250 {
            let Some(first) = char::from_u32(first) else {
                continue;
            };
            let pattern = crate::regex::Pattern::compile(&format!("(?i)\\Q{first}\\E")).unwrap();
            let partners = [
                char::from_u32(to_upper_case(u32::from(first))),
                char::from_u32(to_lower_case(u32::from(first))),
                Some(first),
                Some('a'),
            ];
            for second in partners.into_iter().flatten() {
                let haystack: Vec<u16> = second.to_string().encode_utf16().collect();
                let needle: Vec<u16> = first.to_string().encode_utf16().collect();
                let ours = index_of(&haystack, &needle, 0, false) == Some(0);
                let theirs = pattern.matches(&second.to_string()).unwrap();
                assert_eq!(ours, theirs, "{first:?} against {second:?}");
            }
        }
    }

    /// A mark can split a surrogate pair; the value shows the unpaired
    /// surrogates as U+FFFD.
    #[test]
    fn a_split_pair_reads_as_replacement_characters() {
        let node = Node::with(&[("t", &["ab\u{1D400} cd"])]);
        let constraint = contains("a*", false);
        let value = unselected_excerpt(
            "rep:excerpt(.)",
            "/n",
            Some(&node),
            None,
            Some(&constraint),
            &Settings::IMAGE,
        )
        .unwrap();
        assert_eq!(
            string_of(&value),
            "<div><span><strong>ab\u{FFFD}</strong>\u{FFFD} cd</span></div>"
        );
    }

    /// `PathUtils` with assertions off, on the shapes a column can take.
    #[test]
    fn path_utils_follow_oak() {
        assert_eq!(parent_path("a/b"), "a");
        assert_eq!(parent_path("/b"), "/");
        assert_eq!(parent_path("a/"), "a");
        assert_eq!(parent_path("a//b"), "a/");
        assert_eq!(parent_path("/"), "/");
        assert_eq!(name("a/b"), "b");
        assert_eq!(name("a/"), "");
        assert_eq!(name("/"), "");
        assert_eq!(elements("/a/b"), ["a", "b"]);
        assert_eq!(elements("a//b"), ["a", "", "b"]);
        assert_eq!(elements("a/"), ["a"]);
        assert!(elements("/").is_empty());
    }

    /// The probe of `query-excerpts.md` §6, as it printed: the input
    /// (`|`-separated, `\uXXXX` escapes), a tab, and Oak's answer
    /// (`<empty>` for the empty string).
    const PROBE: &str = r#"hl|fox is jumping and dancing foxtrot|Fox	<div><span><strong>fox</strong> is jumping and dancing foxtrot</span></div>
hl|fox is jumping|jUmP*	<div><span>fox is <strong>jumping</strong></span></div>
hl|fox is jumping|fox *	<div><span><strong>fox</strong> is jumping</span></div>
hl|10 * 10|fox *	<div><span>10 * 10</span></div>
hl|To be, or not to be. That is the question!|quest*|b*	<div><span>To <strong>be</strong>, or not to <strong>be</strong>. That is the <strong>question</strong>!</span></div>
hl|x <b>Alpha</b> & 'alphas' "q" alpha-beta ALPHA x alpha second alpha|alpha	<div><span>x &lt;b&gt;<strong>Alpha</strong>&lt;/b&gt; &amp; &apos;alphas&apos; &quot;q&quot; <strong>alpha</strong>-beta <strong>ALPHA</strong> x <strong>alpha</strong> second <strong>alpha</strong></span></div>
hl|a & b|amp	<div><span>a &<strong>amp</strong>; b</span></div>
hl|a & b|amp;	<div><span>a &<strong>amp;</strong> b</span></div>
hl|a < b|lt	<div><span>a &<strong>lt</strong>; b</span></div>
hl|a < b|<	<div><span>a &lt; b</span></div>
hl|a<b|a	<div><span><strong>a</strong>&lt;b</span></div>
hl|ab\uD835\uDC00 cd|a*	<div><span><strong>ab\uD835</strong>\uDC00 cd</span></div>
hl|\uD835\uDC00fox|fox	<div><span>\uD835\uDC00<strong>fox</strong></span></div>
hl|fox\uD835\uDC00|fox	<div><span>fox\uD835\uDC00</span></div>
hl|\uD835\uDC00\uD835\uDC01 x|\uD835\uDC00*	<div><span><strong>\uD835\uDC00\uD835</strong>\uDC01 x</span></div>
hl|\uD835\uDC00\uD835\uDC01 x|\uD835\uDC00	<div><span>\uD835\uDC00\uD835\uDC01 x</span></div>
hl|Stra\u00DFe STRASSE|stra\u00DFe	<div><span><strong>Stra\u00DFe</strong> STRASSE</span></div>
hl|\u00E4b \u00C4B|\u00C4b	<div><span>\u00E4b <strong>\u00C4B</strong></span></div>
hl|\u212A k K|k	<div><span>\u212A <strong>k</strong> <strong>K</strong></span></div>
hl|\u017F s S|s	<div><span>\u017F <strong>s</strong> <strong>S</strong></span></div>
hl|\u0130 i I \u0131|i	<div><span>\u0130 <strong>i</strong> <strong>I</strong> \u0131</span></div>
hl|aaa|aa	<div><span>aaa</span></div>
hl|aa aa|a*	<div><span><strong>aa</strong> <strong>aa</strong></span></div>
hl|roof of off|of*	<div><span>roof <strong>of</strong> <strong>off</strong></span></div>
hl|hello world foo|"hello world" foo	<div><span><strong>hello world</strong> <strong>foo</strong></span></div>
hl|hello world foo|'hello world	<div><span><strong>hello world</strong> foo</span></div>
hl|a\u0009b a|a\u0009b	<div><span><strong>a\u0009b</strong> a</span></div>
hl|x*y x|x*y	<div><span><strong>x*y</strong> x</span></div>
hl|a**b a*|a**	<div><span><strong>a*</strong>*b <strong>a*</strong></span></div>
hl|*a a|*a	<div><span><strong>*a</strong> a</span></div>
hl|a\Eb a|a\Eb	<div><span><strong>a\u005CEb</strong> a</span></div>
hl|a\E\Q.b a|a\E\Q.b	<div><span><strong>a\u005CE\u005CQ.b</strong> a</span></div>
hl|a.b axb|a.b	<div><span><strong>a.b</strong> axb</span></div>
hl||x	<div><span></span></div>
hl|abc|	<div><span>abc</span></div>
hl|abc|abc|b	<div><span><strong>abc</strong></span></div>
hl|abc abc|abc|abc*	<div><span><strong>abc</strong> <strong>abc</strong></span></div>
hl|caf\u00E9 cafe|caf	<div><span>caf\u00E9 cafe</span></div>
hl|caf\u00E9s cafe|caf*	<div><span><strong>caf\u00E9s</strong> <strong>cafe</strong></span></div>
hl|x\u0301 x|x	<div><span><strong>x</strong>\u0301 <strong>x</strong></span></div>
hl|\u0661\u0662 12|12	<div><span>\u0661\u0662 <strong>12</strong></span></div>
hl|a1 a|a	<div><span>a1 <strong>a</strong></span></div>
hl|a_b a|a	<div><span><strong>a</strong>_b <strong>a</strong></span></div>
hl|a""b|""	<div><span>a&quot;&quot;b</span></div>
hl|a b|" "	<div><span>a b</span></div>
hl|a  b|a  b	<div><span><strong>a</strong>  <strong>b</strong></span></div>
hl|ab|ab*	<div><span><strong>ab</strong></span></div>
hl|ab|*	<div><span>ab</span></div>
hl|ab |b*	<div><span>ab </span></div>
hl|\uD801\uDC00 \uD801\uDC28|\uD801\uDC28	<div><span>\uD801\uDC00 <strong>\uD801\uDC28</strong></span></div>
prop|rep:excerpt	threw java.lang.StringIndexOutOfBoundsException: Range [0, -1) out of bounds for length 11
prop|rep:excerpt(.)	null
prop|REP:EXCERPT(.)	null
prop|rep:excerpt(text)	text
prop|rep:excerpt()	<empty>
prop|rep:excerpt(	threw java.lang.StringIndexOutOfBoundsException: Range [12, -1) out of bounds for length 12
prop|rep:excerpt)(	threw java.lang.StringIndexOutOfBoundsException: Range [13, 11) out of bounds for length 13
prop|rep:excerpt)x(a	threw java.lang.StringIndexOutOfBoundsException: Range [14, 11) out of bounds for length 15
prop|rep:excerptX(a)b)	a
prop|rep:excerpt(a(b))	a(b
prop|rep:excerpt(a/b)	a/b
prop|rep:excerpt( . )	\u0020.\u0020
idx|one,two,three	<div><span>onetwothree</span></div>
idx|  one  ,  two  ,  three	<div><span>onetwothree</span></div>
idx| , ,	<div><span></span></div>
idx|	<div><span></span></div>
idx|a\u00A0,b	<div><span>a\u00A0b</span></div>
idx|<b>x</b>	<div><span><b>x</b></span></div>
eic|\uD801\uDC00|\uD801\uDC28	true
eic|html|HTML	true
eic|\u212A|k	true
eic|\u0130|i	true
eic|\u017F|S	true
hl|@ `|@	<div><span><strong>@</strong> `</span></div>
hl|` @|`	<div><span><strong>`</strong> @</span></div>
hl|[ {|[	<div><span><strong>[</strong> {</span></div>
hl|{ [|{	<div><span><strong>{</strong> [</span></div>
hl|^ ~|^	<div><span><strong>^</strong> ~</span></div>
hl|\u00B5 \u039C \u03BC|\u00B5	<div><span><strong>\u00B5</strong> \u039C \u03BC</span></div>
hl|\u00FF \u0178|\u00FF	<div><span><strong>\u00FF</strong> \u0178</span></div>
hl|\u00DF ss SS|\u00DF	<div><span><strong>\u00DF</strong> ss SS</span></div>
hl|ss \u00DF|ss	<div><span><strong>ss</strong> \u00DF</span></div>"#;
}
