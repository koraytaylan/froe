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
//! The integration tests include this module to render synthetic results.

use std::fmt::Write as _;
use std::io::{self, Read, Seek, Write};

use froe::content::SegmentProvider;
use froe::content::value::{BinaryValue, read_binary_stream};
use froe::java_charset::decode_utf8_chunk;
use froe::java_number::double_to_string;
use froe::query::model::values::{BinaryReference, PropertyValue, Value};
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
    /// The row buffer or standard output failed, or a row exceeded its limit.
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
    max_row_bytes: Option<u64>,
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
            max_row_bytes: None,
        }
    }

    pub(crate) fn with_max_row_bytes(mut self, limit: Option<u64>) -> Self {
        self.max_row_bytes = limit;
        self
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
        let json = self.format == OutputFormat::Json;
        let mut line = String::new();
        if json {
            line.push_str("{\"columns\":[");
        }
        for (position, name) in columns.column_names.iter().enumerate() {
            if position > 0 {
                line.push(if json { ',' } else { '\t' });
            }
            if json {
                line.push('"');
            }
            push_escaped(&mut line, self.format, &name.printed());
            if json {
                line.push('"');
            }
        }
        if json {
            line.push_str("]}");
        }
        self.write_line(&line)
    }

    fn row(&mut self, row: &QueryRow) -> io::Result<()> {
        if self.failure.is_some() {
            return Err(io::Error::other("the output already failed"));
        }
        let mut buffer = RowBuffer::new(self.max_row_bytes);
        buffer
            .render(self.format, row, self.provider)
            .and_then(|()| buffer.publish(&mut self.output))
            .map_err(|failure| self.fail(failure))
    }
}

/// Stage only the current row. A read error in its last block or field must
/// leave no prefix on stdout. The anonymous temporary file also disappears
/// when a closed pipe terminates the process before destructors run.
struct RowBuffer {
    spool: tempfile::SpooledTempFile,
    size: u64,
    limit: Option<u64>,
}

impl RowBuffer {
    fn new(limit: Option<u64>) -> Self {
        Self {
            spool: tempfile::spooled_tempfile(64 * 1024),
            size: 0,
            limit,
        }
    }

    fn append(&mut self, text: &str) -> Result<(), SinkFailure> {
        if let Some(limit) = self.limit
            && text.len() as u64 > limit - self.size
        {
            return Err(SinkFailure::Output(io::Error::other(format!(
                "query result row exceeds --max-row-bytes {limit}"
            ))));
        }
        self.spool
            .write_all(text.as_bytes())
            .map_err(SinkFailure::Output)?;
        self.size += text.len() as u64;
        Ok(())
    }

    fn publish(mut self, output: &mut impl Write) -> Result<(), SinkFailure> {
        self.spool.rewind().map_err(SinkFailure::Output)?;
        io::copy(&mut self.spool, output).map_err(SinkFailure::Output)?;
        output.write_all(b"\n").map_err(SinkFailure::Output)
    }

    fn render(
        &mut self,
        format: OutputFormat,
        row: &QueryRow,
        provider: Option<&dyn SegmentProvider>,
    ) -> Result<(), SinkFailure> {
        let json = format == OutputFormat::Json;
        if json {
            self.append("{\"values\":[")?;
        }
        for (position, value) in row.values.iter().enumerate() {
            if position > 0 {
                self.append(if json { "," } else { "\t" })?;
            }
            match value {
                None => self.append(if json { "null" } else { "\\N" })?,
                Some(value) if json => self.json_value(value, provider)?,
                Some(value) => self.jcr_string(format, value, provider)?,
            }
        }
        if json {
            self.append("]}")?;
        }
        Ok(())
    }

    /// A single binary is base64. Arrays are the one joined STRING JCR
    /// returns, even if the array holds a single binary.
    fn json_value(
        &mut self,
        value: &PropertyValue,
        provider: Option<&dyn SegmentProvider>,
    ) -> Result<(), SinkFailure> {
        let single = match value.values.as_slice() {
            [item] if !value.is_array => Some(item),
            _ => None,
        };
        let name = if single.is_some() {
            value.property_type.jcr_name()
        } else {
            "String"
        };
        self.append("{\"type\":\"")?;
        self.append(name)?;
        self.append("\",\"value\":")?;
        match single {
            Some(Value::Long(number)) => self.append(&number.to_string())?,
            Some(Value::Double(number)) if number.is_finite() => {
                self.append(&double_to_string(*number))?;
            }
            Some(Value::Boolean(truth)) => self.append(if *truth { "true" } else { "false" })?,
            Some(Value::Binary(binary)) => {
                self.append("{\"base64\":\"")?;
                self.binary(binary, provider, Encoding::Base64)?;
                self.append("\"}")?;
            }
            _ => {
                self.append("\"")?;
                self.jcr_string(OutputFormat::Json, value, provider)?;
                self.append("\"")?;
            }
        }
        self.append("}")
    }

    /// `RowImpl.mvpToString` joins the elements after each `getString()`.
    fn jcr_string(
        &mut self,
        format: OutputFormat,
        value: &PropertyValue,
        provider: Option<&dyn SegmentProvider>,
    ) -> Result<(), SinkFailure> {
        for (position, item) in value.values.iter().enumerate() {
            if position > 0 {
                self.append(" ")?;
            }
            match item {
                Value::Binary(binary) => self.binary(binary, provider, Encoding::String(format))?,
                Value::String(text) => self.escaped(format, &text.printed())?,
                Value::Date(text) | Value::StoredDecimal(text) => self.escaped(format, text)?,
                Value::Long(number) => self.append(&number.to_string())?,
                Value::Double(number) => self.append(&double_to_string(*number))?,
                Value::Decimal(decimal) => self.append(&decimal.to_string())?,
                Value::Boolean(truth) => self.append(if *truth { "true" } else { "false" })?,
            }
        }
        Ok(())
    }

    fn escaped(&mut self, format: OutputFormat, mut text: &str) -> Result<(), SinkFailure> {
        let mut escaped = String::new();
        while !text.is_empty() {
            let mut end = text.len().min(8192);
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            escaped.clear();
            push_escaped(&mut escaped, format, &text[..end]);
            self.append(&escaped)?;
            text = &text[end..];
        }
        Ok(())
    }

    fn binary(
        &mut self,
        binary: &BinaryReference,
        provider: Option<&dyn SegmentProvider>,
        encoding: Encoding,
    ) -> Result<(), SinkFailure> {
        match binary {
            BinaryReference::Bytes(bytes) | BinaryReference::Created(bytes) => {
                let mut source = bytes.as_slice();
                self.encode(encoding, |buffer| {
                    source
                        .read(buffer)
                        .map_err(|error| SinkFailure::store(&error))
                })
            }
            BinaryReference::Stored(BinaryValue::External { blob_identifier })
            | BinaryReference::StoredExternal {
                blob_identifier, ..
            } => {
                // SegmentReader.readString never follows an external record.
                if let Encoding::String(_) = encoding {
                    return Err(SinkFailure::query(blob_store::read_string_error(
                        blob_identifier,
                    )));
                }
                self.external(blob_identifier, provider, encoding)
            }
            BinaryReference::Stored(BinaryValue::Inline {
                record_identifier, ..
            }) => {
                let provider = provider.ok_or_else(|| {
                    SinkFailure::store("a stored binary with no store to read it from")
                })?;
                match read_binary_stream(provider, *record_identifier) {
                    Ok(mut stream) => self.encode(encoding, |buffer| {
                        stream
                            .read_chunk(buffer)
                            .map_err(|error| SinkFailure::store(&error))
                    }),
                    Err(froe::Error::ExternalBinaryContentUnavailable { blob_identifier }) => {
                        self.external(&blob_identifier, Some(provider), encoding)
                    }
                    Err(error) => Err(SinkFailure::store(&error)),
                }
            }
        }
    }

    fn external(
        &mut self,
        identifier: &str,
        provider: Option<&dyn SegmentProvider>,
        encoding: Encoding,
    ) -> Result<(), SinkFailure> {
        let directory = provider.and_then(SegmentProvider::data_store);
        let mut stream =
            blob_store::open_content(directory, identifier).map_err(SinkFailure::query)?;
        self.encode(encoding, |buffer| {
            stream.read_chunk(buffer).map_err(SinkFailure::query)
        })
    }

    /// Carry the incomplete UTF-8 sequence or base64 triple across short
    /// reads. Only EOF replaces a truncated sequence or pads a triple.
    fn encode(
        &mut self,
        encoding: Encoding,
        mut read: impl FnMut(&mut [u8]) -> Result<usize, SinkFailure>,
    ) -> Result<(), SinkFailure> {
        let mut buffer = [0u8; 8192];
        let mut pending = 0;
        let mut base64 = String::new();
        loop {
            let count = read(&mut buffer[pending..])?;
            let end = pending + count;
            let consumed = match encoding {
                Encoding::String(format) => {
                    let (text, consumed) = decode_utf8_chunk(&buffer[..end], count == 0);
                    self.escaped(format, &text)?;
                    consumed
                }
                Encoding::Base64 => {
                    let consumed = if count == 0 { end } else { end - end % 3 };
                    base64.clear();
                    push_base64(&mut base64, &buffer[..consumed]);
                    self.append(&base64)?;
                    consumed
                }
            };
            if count == 0 {
                return Ok(());
            }
            buffer.copy_within(consumed..end, 0);
            pending = end - consumed;
        }
    }
}

#[derive(Clone, Copy)]
enum Encoding {
    String(OutputFormat),
    Base64,
}

impl SinkFailure {
    fn store(error: &(impl ToString + ?Sized)) -> Self {
        Self::Value(ValueFailure::Store(error.to_string()))
    }

    fn query(error: QueryError) -> Self {
        Self::Value(ValueFailure::Query(error))
    }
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

/// Escape field contents, leaving the quotes around a JSON string to
/// the caller so a streamed array can share one pair of quotes.
fn push_escaped(buffer: &mut String, format: OutputFormat, text: &str) {
    for character in text.chars() {
        match character {
            '"' if format == OutputFormat::Json => buffer.push_str("\\\""),
            '\\' => buffer.push_str("\\\\"),
            '\n' => buffer.push_str("\\n"),
            '\r' => buffer.push_str("\\r"),
            '\t' => buffer.push_str("\\t"),
            other if needs_unicode_escape(other) => {
                let code = u32::from(other);
                match format {
                    OutputFormat::Text => {
                        let _ = write!(buffer, "\\u{code:04X}");
                    }
                    OutputFormat::Json => {
                        let _ = write!(buffer, "\\u{code:04x}");
                    }
                }
            }
            other => buffer.push(other),
        }
    }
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
