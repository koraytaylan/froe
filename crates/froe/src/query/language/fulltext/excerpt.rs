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
use crate::query::model::values::conversion::{self, NO_STORE, ValueError, cast};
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
                // Oak's parser has already converted it to a `LiteralImpl`
                // (`parseCastAs`); froe converts it now, as its comparisons
                // do.
                StaticOperand::Cast { value, target } => {
                    let literal = cast(value, *target).map_err(ValueError::into_query_error)?;
                    if let Some(first) = literal.values.first() {
                        out.push(value_text(first)?.into_lossy());
                    }
                }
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
        // A literal never holds a stored binary; read without a store, as
        // any other value read of one.
        Value::Binary(BinaryReference::Stored(_) | BinaryReference::StoredExternal { .. }) => {
            conversion::text(value, NO_STORE).map_err(ValueError::into_query_error)?
        }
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
mod tests;
