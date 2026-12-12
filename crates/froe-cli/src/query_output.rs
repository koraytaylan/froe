//! The text and JSON sinks of `froe query` (SCOPE § Decisions, the
//! command-line shape): the column names, then one line per row, on
//! standard output and nothing else there.
//!
//! What a row prints is what a JCR caller printing `getColumnNames()` and
//! then each row's `Row.getValues()` sees (QL §12.9, `oak-jcr`
//! `jcr/query/RowImpl.getValues`): a multi-valued value is joined with a
//! space into one `STRING` (`RowImpl.mvpToString`), and every other value
//! keeps its type. The text format prints each value as `Value.getString()`
//! returns it (`oak-store-spi` `plugins/value/jcr/ValueImpl.getString` over
//! `plugins/value/Conversions`); the JSON format prints it typed.
//!
//! The sinks print the columns and the values exactly as `froe::query::run`
//! delivers them, and never assume one value per column: for `EXPLAIN`
//! Oak's `getColumnNames()` names the explained query's columns while a
//! row's values are the plan and the statement (observed in the pinned
//! image, plan 0013 task 1315), and the sink reproduces that as given.
//!
//! This file depends only on `froe` and `std`, so the command's integration
//! tests include it directly to render synthetic results.

use std::fmt::Write as _;
use std::io::{self, Write};

use froe::content::SegmentProvider;
use froe::content::value::{BinaryValue, read_binary_content};
use froe::java_charset::Charset;
use froe::java_number::double_to_string;
use froe::query::model::values::{BinaryReference, PropertyType, PropertyValue, Value};
use froe::query::{QueryColumns, QueryError, QueryRow, RowSink, blob_store};

/// How a result is printed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OutputFormat {
    /// Tab-separated text: `\\`, `\t`, `\n` and `\r` escaped, any other
    /// control or bidirectional formatting character as `\uXXXX`, a null
    /// as `\N`.
    Text,
    /// One JSON object per line: `{"columns":[…]}`, then
    /// `{"values":[…]}` per row, each value `{"type":…,"value":…}` or
    /// `null`.
    Json,
}

/// Why a sink stopped `run`: the sink's own failure, which the command
/// reports in place of whatever `run` returned after it.
#[derive(Debug)]
pub(crate) enum SinkFailure {
    /// Standard output could not be written.
    Output(io::Error),
    /// A value could not be read for printing.
    Value(ValueFailure),
}

/// A value the sink could not render.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ValueFailure {
    /// What reading the value raises for the JCR caller, or froe's
    /// refusal to read it: a `BINARY` value held outside the segment store
    /// read as a string (`IllegalStateException`, which `Value.getString()`
    /// and a multi-valued `Row.getValues()` throw), or its content with no
    /// `FileDataStore` holding it (`R-query-external-blob`).
    Query(QueryError),
    /// The store could not be read.
    Store(String),
}

impl std::fmt::Display for ValueFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Query(error) => write!(formatter, "{error}"),
            Self::Store(details) => formatter.write_str(details),
        }
    }
}

/// The sink `froe query` hands to `froe::query::run`.
///
/// A write that fails is kept in [`Self::failure`] and returned to `run`
/// as an error, so `run` stops; the command then reports the kept failure
/// and ignores what `run` made of it. This is how a broken standard output
/// travels back through `run`, whose error type has no I/O variant.
pub(crate) struct OutputSink<'provider, W: Write> {
    format: OutputFormat,
    output: W,
    provider: Option<&'provider dyn SegmentProvider>,
    failure: Option<SinkFailure>,
}

impl<'provider, W: Write> OutputSink<'provider, W> {
    /// A sink writing `format` to `output`, reading stored binaries
    /// through `provider` (with none, a stored binary is a store failure).
    pub(crate) fn new(
        format: OutputFormat,
        output: W,
        provider: Option<&'provider dyn SegmentProvider>,
    ) -> Self {
        Self {
            format,
            output,
            provider,
            failure: None,
        }
    }

    /// Flushes what was printed and returns the output and any failure;
    /// a failed flush is the failure when there was none before it.
    pub(crate) fn finish(mut self) -> (W, Option<SinkFailure>) {
        if self.failure.is_none()
            && let Err(error) = self.output.flush()
        {
            self.failure = Some(SinkFailure::Output(error));
        }
        (self.output, self.failure)
    }

    fn fail(&mut self, failure: SinkFailure) -> io::Error {
        let error = io::Error::other(match &failure {
            SinkFailure::Output(error) => error.to_string(),
            SinkFailure::Value(failure) => failure.to_string(),
        });
        self.failure.get_or_insert(failure);
        error
    }

    fn write_line(&mut self, line: &str) -> io::Result<()> {
        if self.failure.is_some() {
            return Err(io::Error::other("the output already failed"));
        }
        match self
            .output
            .write_all(line.as_bytes())
            .and_then(|()| self.output.write_all(b"\n"))
        {
            Ok(()) => Ok(()),
            Err(error) => Err(self.fail(SinkFailure::Output(error))),
        }
    }
}

impl<W: Write> RowSink for OutputSink<'_, W> {
    fn columns(&mut self, columns: &QueryColumns) -> io::Result<()> {
        let line = match self.format {
            OutputFormat::Text => columns
                .column_names
                .iter()
                .map(|name| escape_text(&name.printed()))
                .collect::<Vec<_>>()
                .join("\t"),
            OutputFormat::Json => {
                let mut line = String::from("{\"columns\":[");
                for (position, name) in columns.column_names.iter().enumerate() {
                    if position > 0 {
                        line.push(',');
                    }
                    push_json_string(&mut line, &name.printed());
                }
                line.push_str("]}");
                line
            }
        };
        self.write_line(&line)
    }

    fn row(&mut self, row: &QueryRow) -> io::Result<()> {
        let line = match render_row(self.format, row, self.provider) {
            Ok(line) => line,
            Err(failure) => return Err(self.fail(SinkFailure::Value(failure))),
        };
        self.write_line(&line)
    }
}

/// One row in `format`, without its line end.
pub(crate) fn render_row(
    format: OutputFormat,
    row: &QueryRow,
    provider: Option<&dyn SegmentProvider>,
) -> Result<String, ValueFailure> {
    let mut line = String::new();
    match format {
        OutputFormat::Text => {
            for (position, value) in row.values.iter().enumerate() {
                if position > 0 {
                    line.push('\t');
                }
                match value {
                    None => line.push_str("\\N"),
                    Some(value) => line.push_str(&escape_text(&jcr_string(value, provider)?)),
                }
            }
        }
        OutputFormat::Json => {
            line.push_str("{\"values\":[");
            for (position, value) in row.values.iter().enumerate() {
                if position > 0 {
                    line.push(',');
                }
                match value {
                    None => line.push_str("null"),
                    Some(value) => push_json_value(&mut line, value, provider)?,
                }
            }
            line.push_str("]}");
        }
    }
    Ok(line)
}

/// `Row.getValues()[i].getString()`: an array joined with a space
/// (`RowImpl.mvpToString` over `getValue(Type.STRINGS)`), a single value
/// as `ValueImpl.getString` returns it. Names and paths are returned as
/// Oak holds them, which is their JCR form in an admin session without
/// namespace remappings (SCOPE § Decisions).
pub(crate) fn jcr_string(
    value: &PropertyValue,
    provider: Option<&dyn SegmentProvider>,
) -> Result<String, ValueFailure> {
    let mut text = String::new();
    for (position, item) in value.values.iter().enumerate() {
        if position > 0 {
            text.push(' ');
        }
        text.push_str(&value_string(item, provider)?);
    }
    Ok(text)
}

/// `Conversions.convert(…).toString()` of one value.
fn value_string(
    value: &Value,
    provider: Option<&dyn SegmentProvider>,
) -> Result<String, ValueFailure> {
    Ok(match value {
        // What a Java caller prints: an unpaired surrogate as `?`, as the
        // image's UTF-8 encoder writes it (`JavaText::printed`).
        Value::String(text) => text.printed().into_owned(),
        // A stored DECIMAL that is not `BigDecimal.toString()`'s text is
        // read as its text; only a number read parses it.
        Value::Date(text) | Value::StoredDecimal(text) => text.clone(),
        Value::Long(number) => number.to_string(),
        Value::Double(number) => double_to_string(*number),
        Value::Decimal(decimal) => decimal.to_string(),
        Value::Boolean(truth) => truth.to_string(),
        // `SegmentReader.readString` over the binary's record, which never
        // reads a blob store (`froe::query::blob_store`).
        Value::Binary(
            BinaryReference::Stored(BinaryValue::External { blob_identifier })
            | BinaryReference::StoredExternal {
                blob_identifier, ..
            },
        ) => {
            return Err(ValueFailure::Query(blob_store::read_string_error(
                blob_identifier,
            )));
        }
        // `new String(in.readAllBytes(), StandardCharsets.UTF_8)`.
        Value::Binary(binary) => {
            let bytes = binary_bytes(binary, provider)?;
            let utf8 = Charset::for_name("UTF-8").expect("the JVM always has UTF-8");
            String::from_utf16_lossy(&utf8.decode_complete(&bytes))
        }
    })
}

/// The bytes of a `BINARY` value (`Binary.getStream()`): an external one
/// read from the `FileDataStore` the provider names
/// ([`SegmentProvider::data_store`]).
fn binary_bytes(
    binary: &BinaryReference,
    provider: Option<&dyn SegmentProvider>,
) -> Result<Vec<u8>, ValueFailure> {
    let data_store = provider.and_then(SegmentProvider::data_store);
    let external = |blob_identifier: &str| {
        blob_store::content(data_store, blob_identifier).map_err(ValueFailure::Query)
    };
    match binary {
        BinaryReference::Bytes(bytes) | BinaryReference::Created(bytes) => Ok(bytes.clone()),
        BinaryReference::Stored(BinaryValue::External { blob_identifier })
        | BinaryReference::StoredExternal {
            blob_identifier, ..
        } => external(blob_identifier),
        BinaryReference::Stored(BinaryValue::Inline {
            record_identifier, ..
        }) => {
            let provider = provider.ok_or_else(|| {
                ValueFailure::Store("a stored binary with no store to read it from".to_owned())
            })?;
            match read_binary_content(provider, *record_identifier) {
                Ok(content) => Ok(content),
                Err(froe::Error::ExternalBinaryContentUnavailable { blob_identifier }) => {
                    external(&blob_identifier)
                }
                Err(other) => Err(ValueFailure::Store(other.to_string())),
            }
        }
    }
}

/// One value as JSON: `{"type":"<JCR type name>","value":…}`. Longs,
/// finite doubles and booleans are JSON numbers and booleans (a double in
/// `Double.toString` form), a non-finite double and every text-carried
/// type a string, a binary `{"base64":…}` as `froe get` prints inline
/// content; an array is the joined `STRING` JCR returns for it.
fn push_json_value(
    line: &mut String,
    value: &PropertyValue,
    provider: Option<&dyn SegmentProvider>,
) -> Result<(), ValueFailure> {
    let single = match value.values.as_slice() {
        [single] if !value.is_array => Some(single),
        _ => None,
    };
    let Some(single) = single else {
        line.push_str("{\"type\":\"String\",\"value\":");
        push_json_string(line, &jcr_string(value, provider)?);
        line.push('}');
        return Ok(());
    };
    line.push_str("{\"type\":");
    push_json_string(line, type_name(value.property_type));
    line.push_str(",\"value\":");
    match single {
        Value::Long(number) => line.push_str(&number.to_string()),
        Value::Double(number) if number.is_finite() => line.push_str(&double_to_string(*number)),
        Value::Boolean(truth) => line.push_str(if *truth { "true" } else { "false" }),
        Value::Binary(binary) => {
            line.push_str("{\"base64\":\"");
            push_base64(line, &binary_bytes(binary, provider)?);
            line.push_str("\"}");
        }
        other => push_json_string(line, &value_string(other, provider)?),
    }
    line.push('}');
    Ok(())
}

/// `PropertyType.nameFromValue`.
fn type_name(property_type: PropertyType) -> &'static str {
    property_type.jcr_name()
}

/// Whether a character is escaped as `\uXXXX`: a control character, or a
/// Unicode bidirectional formatting character that could reorder what a
/// terminal shows (the set `output::sanitize_terminal_text` escapes).
fn needs_unicode_escape(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
        )
}

/// One text field: `\\`, `\t`, `\n`, `\r`, and `\uXXXX` for any other
/// control or bidirectional formatting character, so a field never spans
/// a separator or a line and never drives a terminal. Every escaped
/// character is in the Basic Multilingual Plane, so four digits suffice.
pub(crate) fn escape_text(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '\\' => escaped.push_str("\\\\"),
            '\t' => escaped.push_str("\\t"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            other if needs_unicode_escape(other) => {
                let _ = write!(escaped, "\\u{:04X}", u32::from(other));
            }
            other => escaped.push(other),
        }
    }
    escaped
}

/// An exception's text for standard error: line breaks and tabs kept, so
/// the text is the JCR caller's `toString()`, and every other control or
/// bidirectional formatting character escaped as `\uXXXX`.
pub(crate) fn sanitize_exception_text(text: &str) -> String {
    let mut sanitized = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '\n' | '\t' => sanitized.push(character),
            other if needs_unicode_escape(other) => {
                let _ = write!(sanitized, "\\u{:04X}", u32::from(other));
            }
            other => sanitized.push(other),
        }
    }
    sanitized
}

/// A JSON string literal; controls and bidirectional formatting
/// characters escaped as `\uXXXX`.
fn push_json_string(buffer: &mut String, text: &str) {
    buffer.push('"');
    for character in text.chars() {
        match character {
            '"' => buffer.push_str("\\\""),
            '\\' => buffer.push_str("\\\\"),
            '\n' => buffer.push_str("\\n"),
            '\r' => buffer.push_str("\\r"),
            '\t' => buffer.push_str("\\t"),
            other if needs_unicode_escape(other) => {
                let _ = write!(buffer, "\\u{:04x}", u32::from(other));
            }
            other => buffer.push(other),
        }
    }
    buffer.push('"');
}

/// RFC 4648 base64 with padding.
fn push_base64(buffer: &mut String, bytes: &[u8]) {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    for chunk in bytes.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);
        let indexes = [
            first >> 2,
            ((first & 0b11) << 4) | (second >> 4),
            ((second & 0b1111) << 2) | (third >> 6),
            third & 0b11_1111,
        ];
        for (position, index) in indexes.iter().enumerate() {
            if position <= chunk.len() {
                buffer.push(char::from(ALPHABET[usize::from(*index)]));
            } else {
                buffer.push('=');
            }
        }
    }
}
