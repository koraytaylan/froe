//! Facet columns across a union: `UnionQueryImpl.FacetMerger` and
//! `MappingRowIterator`, `ResultRowImpl.getMappingResultRow`, and
//! `oak-query-spi` `query/facet/FacetResult` over `oak-commons`
//! `json/JsopTokenizer` (QI §6.3.3, QL §12.4).
//!
//! When a column name of the union's left side starts with `rep:facet(`
//! and **both** sides have a row (the left side's `hasNext()` first, the
//! right's only when it is true), the first row of each side is read:
//! for each column starting with `rep:facet` (in column order, left row
//! then right row) the dimension is the name between `rep:facet(` and the
//! last character, and the column's value, read as a STRING, is tokenized:
//! each label (still escaped) and count are summed per dimension in
//! first-seen order, then sorted by count, highest first, stably. Every row
//! of both sides then carries, in column `rep:facet(<dimension>)`, the
//! merged list written by `JsopBuilder` — so a label with `"` or `\` is
//! escaped twice, and the list is not cut to `topChildren`. An exception
//! while reading the two rows is rethrown as `new RuntimeException(e)`.

use std::collections::HashMap;

use super::{Peeked, ResultRow, RowStream, Rows};
use crate::java_number::parse_int_str;
use crate::query::QueryError;
use crate::query::indexes::lucene::auxiliary::facets::{LabelCount, facet_json};
use crate::query::model::values::conversion::{BinaryContent, Origin, ValueError, text};
use crate::query::model::values::{JavaText, PropertyType, PropertyValue, Value};

/// `java.lang.RuntimeException`.
const RUNTIME_EXCEPTION: &str = "java.lang.RuntimeException";
/// `java.lang.IllegalArgumentException`.
const ILLEGAL_ARGUMENT: &str = "java.lang.IllegalArgumentException";
/// `java.lang.StringIndexOutOfBoundsException`.
const STRING_INDEX_OUT_OF_BOUNDS: &str = "java.lang.StringIndexOutOfBoundsException";
/// `java.lang.ArrayIndexOutOfBoundsException`.
const ARRAY_INDEX_OUT_OF_BOUNDS: &str = "java.lang.ArrayIndexOutOfBoundsException";

/// `QueryConstants.REP_FACET`.
const REP_FACET: &str = "rep:facet";

/// `new FacetMerger(left, right)`: the two sides, each wrapped to carry the
/// merged facets when there are facet columns and both sides have rows,
/// otherwise as they came (module docs).
pub(crate) fn merge_facets<'a>(
    column_names: &[JavaText],
    left: Rows<'a>,
    right: Rows<'a>,
    binaries: &dyn BinaryContent,
) -> Result<(Rows<'a>, Rows<'a>), QueryError> {
    let facet_prefix = format!("{REP_FACET}(");
    if !column_names
        .iter()
        .any(|name| name.lossy().starts_with(&facet_prefix))
    {
        return Ok((left, right));
    }
    let mut left = Peeked::new(left);
    if !left.has_next()? {
        return Ok((Box::new(left), right));
    }
    let mut right = Peeked::new(right);
    if !right.has_next()? {
        return Ok((Box::new(left), Box::new(right)));
    }
    let mut facets = FacetResult::default();
    for peeked in [&mut left, &mut right] {
        if let Some(row) = peeked.peek()? {
            facets
                .parse_row(column_names, row, binaries)
                .map_err(|error| error.into_runtime().while_iterating())?;
        }
    }
    let columns = facets.column_to_facet_json();
    Ok((
        Box::new(MappingRows {
            source: Box::new(left),
            columns: columns.clone(),
        }),
        Box::new(MappingRows {
            source: Box::new(right),
            columns,
        }),
    ))
}

/// An exception `FacetResult`'s constructor catches.
enum Caught {
    /// A Java exception and its `toString()`.
    Java(Box<(QueryError, JavaText)>),
    /// froe failed to read a stored binary: passed through unchanged.
    Read(Box<QueryError>),
}

impl Caught {
    /// `java_class` with a non-null `message`.
    fn java(java_class: &str, message: impl Into<JavaText>) -> Self {
        let message = message.into();
        let mut text: Vec<u16> = format!("{java_class}: ").encode_utf16().collect();
        text.extend_from_slice(&message.units());
        Self::Java(Box::new((
            QueryError::new(java_class, message),
            JavaText::from_units(&text),
        )))
    }

    /// `throw new RuntimeException(e)`: the message is `e.toString()`.
    fn into_runtime(self) -> QueryError {
        match self {
            Self::Java(pair) => {
                let (error, text) = *pair;
                QueryError::new(RUNTIME_EXCEPTION, text).caused_by(error)
            }
            Self::Read(error) => *error,
        }
    }
}

impl From<ValueError> for Caught {
    fn from(error: ValueError) -> Self {
        match error {
            ValueError::Java(ref exception) => {
                let text = match &exception.message {
                    Some(message) => {
                        let mut units: Vec<u16> = format!("{}: ", exception.java_class)
                            .encode_utf16()
                            .collect();
                        units.extend_from_slice(&message.units());
                        JavaText::from_units(&units)
                    }
                    None => JavaText::from(exception.java_class),
                };
                Self::Java(Box::new((error.into_query_error(), text)))
            }
            ValueError::Read(error) => Self::Read(Box::new(error)),
        }
    }
}

/// `FacetResult.perDimFacets`: the facets of each dimension.
#[derive(Default)]
struct FacetResult {
    /// The dimensions, as UTF-16 units, and their facets in order. The
    /// `HashMap`'s order is never observed: each dimension writes its own
    /// column.
    per_dimension: HashMap<Vec<u16>, Vec<LabelCount>>,
}

impl FacetResult {
    /// `parseJson(columnNames, row)`.
    fn parse_row(
        &mut self,
        column_names: &[JavaText],
        row: &ResultRow,
        binaries: &dyn BinaryContent,
    ) -> Result<(), Caught> {
        for column in column_names {
            if !column.lossy().starts_with(REP_FACET) {
                continue;
            }
            let units = column.units();
            // `column.substring(REP_FACET.length() + 1, column.length() - 1)`.
            // The name starts with `rep:facet`, so it has at least 9 units.
            let (begin, end) = (REP_FACET.len() + 1, units.len() - 1);
            if begin > end {
                return Err(Caught::java(
                    STRING_INDEX_OUT_OF_BOUNDS,
                    format!("begin {begin}, end {end}, length {}", units.len()),
                ));
            }
            let dimension = units[begin..end].to_vec();
            if let Some(json) = row_value(row, column, binaries)? {
                self.parse_json(dimension, &json.encode_utf16().collect::<Vec<_>>())?;
            }
        }
        Ok(())
    }

    /// `parseJson(dimension, jsonFacetString)`.
    fn parse_json(&mut self, dimension: Vec<u16>, json: &[u16]) -> Result<(), Caught> {
        let mut facets: Vec<LabelCount> = Vec::new();
        let mut positions: HashMap<Vec<u16>, usize> = HashMap::new();
        for (label, count) in self.per_dimension.get(&dimension).into_iter().flatten() {
            if !positions.contains_key(label) {
                positions.insert(label.clone(), facets.len());
                facets.push((label.clone(), *count));
            }
        }
        let mut tokenizer = JsopTokenizer::new(json);
        let mut label: Option<Vec<u16>> = None;
        loop {
            let token = tokenizer.read();
            match token {
                Token::End => break,
                Token::String(text) => label = Some(text),
                Token::Number(text) => {
                    let mut count = parse_int_str(&String::from_utf16_lossy(&text), 10)
                        .map_err(|error| Caught::from(ValueError::from(error)))?;
                    if let Some(label) = label.take() {
                        if let Some(&at) = positions.get(&label) {
                            count = count.wrapping_add(facets[at].1);
                            facets[at].1 = count;
                        } else {
                            positions.insert(label.clone(), facets.len());
                            facets.push((label, count));
                        }
                    }
                }
                Token::Other => {}
            }
        }
        // `Collections.sort(facets, reverseOrder(comparingInt(getCount)))`.
        facets.sort_by_key(|facet| std::cmp::Reverse(facet.1));
        self.per_dimension.insert(dimension, facets);
        Ok(())
    }

    /// `asColumnToFacetJsonMap()`: `rep:facet(<dimension>)` to the
    /// facets as `JsopBuilder` writes them.
    fn column_to_facet_json(&self) -> Vec<(Vec<u16>, String)> {
        self.per_dimension
            .iter()
            .map(|(dimension, facets)| {
                let mut key: Vec<u16> = format!("{REP_FACET}(").encode_utf16().collect();
                key.extend_from_slice(dimension);
                key.push(u16::from(b')'));
                (key, facet_json(facets))
            })
            .collect()
    }
}

/// The merger's lambda: `row.getValue(columnName)`, then
/// `getValue(Type.STRING)` unless null. `ResultRowImpl.getValue` answers a
/// column of the row's own query; a `rep:facet…` name it lacks throws
/// `IllegalArgumentException("Column not found: …")`.
fn row_value(
    row: &ResultRow,
    column: &JavaText,
    binaries: &dyn BinaryContent,
) -> Result<Option<String>, Caught> {
    let Some(index) = row.columns.names.iter().position(|name| name == column) else {
        let mut message: Vec<u16> = "Column not found: ".encode_utf16().collect();
        message.extend_from_slice(&column.units());
        return Err(Caught::java(
            ILLEGAL_ARGUMENT,
            JavaText::from_units(&message),
        ));
    };
    let Some(Some(value)) = row.values.get(index) else {
        return Ok(None);
    };
    let origin = row.origins.get(index).copied().unwrap_or(Origin::Memory);
    let string = value.value_as(PropertyType::String, origin, binaries)?;
    // Facet JSON is built from index labels, UTF-8 doc values that hold
    // no unpaired surrogate.
    Ok(Some(text(&string, binaries)?.into_lossy()))
}

/// `MappingRowIterator`: each row with the merged facet columns set
/// (`getMappingResultRow`).
struct MappingRows<'a> {
    /// The side's rows.
    source: Rows<'a>,
    /// `columnToFacetMap`: column name (UTF-16) to merged JSON.
    columns: Vec<(Vec<u16>, String)>,
}

impl RowStream for MappingRows<'_> {
    fn next_row(&mut self) -> Result<Option<ResultRow>, QueryError> {
        let Some(mut row) = self.source.next_row()? else {
            return Ok(None);
        };
        for (key, json) in &self.columns {
            // `mappedVals[delegate.query.getColumnIndex(key)]`.
            let index = row
                .columns
                .names
                .iter()
                .position(|name| name.units().iter().eq(key.iter()));
            let Some(slot) = index.and_then(|index| row.values.get_mut(index)) else {
                return Err(QueryError::new(
                    ARRAY_INDEX_OUT_OF_BOUNDS,
                    format!("Index -1 out of bounds for length {}", row.values.len()),
                )
                .while_iterating());
            };
            *slot = Some(PropertyValue::single(
                PropertyType::String,
                Value::String(json.clone().into()),
            ));
        }
        Ok(Some(row))
    }
}

/// What `FacetResult` distinguishes of a `JsopTokenizer` token.
#[derive(Debug, PartialEq, Eq)]
enum Token {
    /// `END`.
    End,
    /// `STRING`, with `getEscapedToken()`.
    String(Vec<u16>),
    /// `NUMBER`, with its text.
    Number(Vec<u16>),
    /// Any other token, `ERROR` included.
    Other,
}

/// `JsopTokenizer` over UTF-16 units, one token ahead as Oak's is: the
/// constructor reads the first, and `read()` returns the one read before.
struct JsopTokenizer<'t> {
    /// `jsop`.
    jsop: &'t [u16],
    /// `pos`.
    pos: usize,
    /// The token read ahead.
    current: Option<Token>,
}

/// `StringIndexOutOfBoundsException` (or the format exception) inside
/// `readToken`: the token is `ERROR`.
struct Failed;

impl<'t> JsopTokenizer<'t> {
    /// `new JsopTokenizer(json)`.
    fn new(jsop: &'t [u16]) -> Self {
        let mut tokenizer = Self {
            jsop,
            pos: 0,
            current: None,
        };
        tokenizer.read();
        tokenizer
    }

    /// `read()`: the token read before, reading the next.
    fn read(&mut self) -> Token {
        let next = self.read_token().unwrap_or(Token::Other);
        self.current.replace(next).unwrap_or(Token::End)
    }

    /// `jsop.charAt(at)`.
    fn char_at(&self, at: usize) -> Result<u16, Failed> {
        self.jsop.get(at).copied().ok_or(Failed)
    }

    /// `jsop.charAt(pos++)`: `pos` moves on even when it throws.
    fn char_at_next(&mut self) -> Result<u16, Failed> {
        let at = self.pos;
        self.pos += 1;
        self.char_at(at)
    }

    /// `readToken()`.
    fn read_token(&mut self) -> Result<Token, Failed> {
        let is_digit = |unit: u16| (u16::from(b'0')..=u16::from(b'9')).contains(&unit);
        let mut ch;
        loop {
            let Some(&unit) = self.jsop.get(self.pos) else {
                return Ok(Token::End);
            };
            ch = unit;
            if ch > u16::from(b' ') {
                break;
            }
            self.pos += 1;
        }
        let start = self.pos;
        self.pos += 1;
        match ch {
            0x22 => {
                loop {
                    let unit = self.char_at_next()?;
                    if unit == 0x22 {
                        break;
                    } else if unit == u16::from(b'\\') {
                        self.pos += 1;
                    }
                }
                Ok(Token::String(self.jsop[start + 1..self.pos - 1].to_vec()))
            }
            0x7b | 0x7d | 0x5b | 0x5d | 0x2b | 0x3a | 0x2c | 0x3e | 0x5e | 0x2a | 0x3d | 0x3b => {
                Ok(Token::Other)
            }
            0x2f => {
                if self.char_at(self.pos)? != u16::from(b'*') {
                    return Ok(Token::Other);
                }
                self.pos += 1;
                loop {
                    let unit = self.char_at_next()?;
                    if unit == u16::from(b'*') && self.char_at(self.pos)? == u16::from(b'/') {
                        break;
                    }
                }
                self.pos += 2;
                Ok(Token::Other)
            }
            _ => {
                if ch == u16::from(b'-') {
                    ch = self.char_at(self.pos)?;
                    if !is_digit(ch) {
                        return Ok(Token::Other);
                    }
                }
                if is_digit(ch) {
                    self.number(start, ch)
                } else if (u16::from(b'a')..=u16::from(b'z')).contains(&ch) {
                    // An identifier, `null`, `true` or `false`.
                    while let Some(&unit) = self.jsop.get(self.pos) {
                        let word = (u16::from(b'a')..=u16::from(b'z')).contains(&unit)
                            || unit == u16::from(b'_')
                            || is_digit(unit);
                        if !word {
                            break;
                        }
                        self.pos += 1;
                    }
                    Ok(Token::Other)
                } else {
                    Err(Failed)
                }
            }
        }
    }

    /// The number branch of `readToken()`: digits, a fraction, an
    /// exponent; `ch` is the last unit read, as Java's local is.
    fn number(&mut self, start: usize, mut ch: u16) -> Result<Token, Failed> {
        let is_digit = |unit: u16| (u16::from(b'0')..=u16::from(b'9')).contains(&unit);
        let digits = |tokenizer: &mut Self, ch: &mut u16| {
            while let Some(&unit) = tokenizer.jsop.get(tokenizer.pos) {
                *ch = unit;
                if !is_digit(unit) {
                    break;
                }
                tokenizer.pos += 1;
            }
        };
        digits(self, &mut ch);
        if ch == u16::from(b'.') {
            self.pos += 1;
            digits(self, &mut ch);
        }
        if ch == u16::from(b'e') || ch == u16::from(b'E') {
            self.pos += 1;
            ch = self.char_at(self.pos)?;
            if ch == u16::from(b'+') || ch == u16::from(b'-') {
                self.pos += 1;
                ch = self.char_at(self.pos)?;
            }
            digits(self, &mut ch);
        }
        Ok(Token::Number(self.jsop[start..self.pos].to_vec()))
    }
}

#[cfg(test)]
mod tests {
    //! QI §6.3.3 and QI §8.5 #10: facets summed across a union's sides.

    use std::rc::Rc;

    use super::super::fixtures::{Scripted, columns, drain, row, string};
    use super::super::{RowColumns, RowList};
    use super::*;
    use crate::query::model::values::conversion::NO_STORE;

    /// A side whose rows carry `facets` in `[rep:facet(tags)]`.
    fn side(columns: &Rc<RowColumns>, paths: &[&str], facets: Option<&str>) -> Rows<'static> {
        let rows = paths
            .iter()
            .map(|path| row(columns, path, vec![facets.map(string)], vec![]))
            .collect();
        Box::new(RowList::new(rows))
    }

    /// The `[rep:facet(tags)]` value of every row of `rows`.
    fn facet_values(rows: &mut dyn RowStream) -> Vec<Option<String>> {
        drain(rows)
            .expect("rows")
            .iter()
            .map(|row| {
                row.values[0].as_ref().map(|value| match &value.values[0] {
                    Value::String(text) => text.clone().into_lossy(),
                    other => panic!("not a string: {other:?}"),
                })
            })
            .collect()
    }

    /// Counts are summed per label in first-seen order, then sorted by
    /// count, highest first; every row of both sides carries the result.
    #[test]
    fn facets_are_summed_and_sorted() {
        let columns = columns(&["rep:facet(tags)"]);
        let (mut left, mut right) = merge_facets(
            &columns.names,
            side(&columns, &["/l1", "/l2"], Some(r#"{"a":3,"b":1}"#)),
            side(&columns, &["/r1"], Some(r#"{"b":3,"c":1}"#)),
            NO_STORE,
        )
        .expect("merged");
        let merged = Some(r#"{"b":4,"a":3,"c":1}"#.to_owned());
        assert_eq!(facet_values(&mut *left), [merged.clone(), merged.clone()]);
        assert_eq!(facet_values(&mut *right), [merged]);
    }

    /// Labels stay escaped when read and are escaped again when written.
    #[test]
    fn labels_are_escaped_twice() {
        let columns = columns(&["rep:facet(tags)"]);
        let facets = Some(r#"{"x\"y":1,"p\\q":2}"#);
        let (mut left, _) = merge_facets(
            &columns.names,
            side(&columns, &["/l"], facets),
            side(&columns, &["/r"], facets),
            NO_STORE,
        )
        .expect("merged");
        assert_eq!(
            facet_values(&mut *left),
            [Some(r#"{"p\\\\q":4,"x\\\"y":2}"#.to_owned())]
        );
    }

    /// Without facet columns nothing is pulled; with them, an empty left
    /// side leaves the right unpulled and both unchanged.
    #[test]
    fn sides_without_facets_or_rows_pass_unchanged() {
        let plain = columns(&["title"]);
        let left = Scripted::new(vec![row(&plain, "/l", vec![None], vec![])]);
        let pulls = Rc::clone(&left.pulls);
        let (_, _) = merge_facets(
            &plain.names,
            Box::new(left),
            side(&plain, &["/r"], None),
            NO_STORE,
        )
        .expect("unchanged");
        assert_eq!(pulls.get(), 0);

        let columns = columns(&["rep:facet(tags)"]);
        let right = Scripted::new(vec![row(&columns, "/r", vec![None], vec![])]);
        let pulls = Rc::clone(&right.pulls);
        let (mut left, mut right) = merge_facets(
            &columns.names,
            side(&columns, &[], None),
            Box::new(right),
            NO_STORE,
        )
        .expect("unchanged");
        assert_eq!(pulls.get(), 0);
        assert!(left.next_row().expect("end").is_none());
        assert_eq!(facet_values(&mut *right), [None]);

        let (mut left, _) = merge_facets(
            &columns.names,
            side(&columns, &["/l"], Some(r#"{"a":1}"#)),
            side(&columns, &[], None),
            NO_STORE,
        )
        .expect("unchanged");
        assert_eq!(facet_values(&mut *left), [Some(r#"{"a":1}"#.to_owned())]);
    }

    /// The constructor's exceptions are rethrown as
    /// `RuntimeException(e)`: a `rep:facet…` name too short for its
    /// dimension, a column the right side's query lacks.
    #[test]
    fn reading_failures_are_runtime_exceptions() {
        let names = columns(&["rep:facet(tags)", "rep:facetX"]);
        let error = merge_facets(
            &names.names,
            side(&names, &["/l"], None),
            side(&names, &["/r"], None),
            NO_STORE,
        )
        .err()
        .expect("too short");
        assert_eq!(error.java_class, "java.lang.RuntimeException");
        assert_eq!(
            error.message,
            "java.lang.StringIndexOutOfBoundsException: begin 10, end 9, length 10"
        );

        let left = columns(&["rep:facet(tags)"]);
        let right = columns(&["rep:facet(other)"]);
        let error = merge_facets(
            &left.names,
            side(&left, &["/l"], Some(r#"{"a":1}"#)),
            side(&right, &["/r"], Some(r#"{"a":1}"#)),
            NO_STORE,
        )
        .err()
        .expect("missing column");
        assert_eq!(
            error.message,
            "java.lang.IllegalArgumentException: Column not found: rep:facet(tags)"
        );
    }

    /// `JsopTokenizer`'s tokens, one ahead, and progress past bad input.
    #[test]
    fn the_tokenizer_reads_as_oaks() {
        let tokens = |text: &str| {
            let units: Vec<u16> = text.encode_utf16().collect();
            let mut tokenizer = JsopTokenizer::new(&units);
            let mut tokens = Vec::new();
            loop {
                match tokenizer.read() {
                    Token::End => break tokens,
                    Token::String(text) => {
                        tokens.push(format!("s:{}", String::from_utf16_lossy(&text)));
                    }
                    Token::Number(text) => {
                        tokens.push(format!("n:{}", String::from_utf16_lossy(&text)));
                    }
                    Token::Other => tokens.push("o".to_owned()),
                }
            }
        };
        assert_eq!(
            tokens(r#" {"a\"b" : -12, "c":1.5e+3}"#),
            [
                "o",
                r#"s:a\"b"#,
                "o",
                "n:-12",
                "o",
                "s:c",
                "o",
                "n:1.5e+3",
                "o"
            ]
        );
        assert_eq!(tokens("@ null x1 \"open"), ["o", "o", "o", "o"]);
    }

    /// A count `Integer.parseInt` refuses is a `NumberFormatException`.
    #[test]
    fn a_count_that_is_not_an_int_fails() {
        let columns = columns(&["rep:facet(tags)"]);
        let error = merge_facets(
            &columns.names,
            side(&columns, &["/l"], Some(r#"{"a":1.5}"#)),
            side(&columns, &["/r"], None),
            NO_STORE,
        )
        .err()
        .expect("not an int");
        assert_eq!(
            error.message,
            "java.lang.NumberFormatException: For input string: \"1.5\""
        );
    }

    #[test]
    fn missing_column_error_preserves_unpaired_utf16_surrogates() {
        let mut units: Vec<u16> = "rep:facet(".encode_utf16().collect();
        units.push(0xD800);
        units.push(u16::from(b')'));
        let column = super::JavaText::from_units(&units);
        let other = columns(&["jcr:path"]);
        let error = merge_facets(
            std::slice::from_ref(&column),
            side(&other, &["/l"], None),
            side(&other, &["/r"], None),
            NO_STORE,
        )
        .err()
        .expect("missing column");

        let mut expected_outer: Vec<u16> =
            "java.lang.IllegalArgumentException: Column not found: rep:facet("
                .encode_utf16()
                .collect();
        expected_outer.push(0xD800);
        expected_outer.push(u16::from(b')'));
        assert_eq!(error.message.units().as_ref(), expected_outer.as_slice());

        let mut expected_inner: Vec<u16> = "Column not found: rep:facet(".encode_utf16().collect();
        expected_inner.push(0xD800);
        expected_inner.push(u16::from(b')'));
        let cause = error.cause.expect("cause");
        assert_eq!(cause.message.units().as_ref(), expected_inner.as_slice());
    }
}
