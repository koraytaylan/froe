//! `froe query`: answers a statement over the head as Oak 1.90.0 answers an
//! admin session of the pinned image (plan 0013, SCOPE § Decisions).
//!
//! The command plays the JCR caller: it opens the store read-only (no lock,
//! no repository file created), calls `setLimit`, `setOffset` and `bindValue` as given,
//! runs `froe::query::run`, and prints the result through
//! [`crate::query_output`]. Standard output carries only the columns and
//! rows; an exception goes to standard error as the caller would print it,
//! `<class>: <message>`, after any rows already printed.
//!
//! The archive scan is not reported: standard error carries the exception
//! and nothing else, so a successful query leaves it empty.
//!
//! Exit codes: 0 answered; 1 froe could not read the store or write its
//! output; 2 the command line is wrong; 3 Oak (or the JCR caller) raised an
//! exception; 4 froe refuses to answer (`R-query-…`, or `not-built` while
//! plan 0013 is incomplete).

use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;

use froe::content::PropertyType;
use froe::java_number::{BigDecimal, parse_double, parse_long_str};
use froe::query::model::values::{BinaryReference, PropertyValue, Value};
use froe::query::value_factory::ValueFactory;
use froe::query::{Language, QueryError, QueryRequest, WithDataStore};
use froe::store::Repository;

use crate::query_output::{
    OutputFormat, OutputSink, SinkFailure, ValueFailure, sanitize_exception_text,
};

/// The exit code of an exception Oak or the JCR caller raised.
pub(crate) const EXCEPTION_EXIT_CODE: u8 = 3;
/// The exit code of a refusal.
pub(crate) const REFUSAL_EXIT_CODE: u8 = 4;
/// The exit code of a command-line error, as clap's own.
const USAGE_EXIT_CODE: u8 = 2;

/// `javax.jcr.ValueFormatException`, what `ValueFactory.createValue`
/// throws for a bind value its type does not accept.
const VALUE_FORMAT_EXCEPTION: &str = "javax.jcr.ValueFormatException";
/// `java.lang.IllegalArgumentException`, what `Query.setLimit` and
/// `setOffset` throw for a negative value.
const ILLEGAL_ARGUMENT_EXCEPTION: &str = "java.lang.IllegalArgumentException";

/// What `froe query` was asked.
pub(crate) struct QueryCommandLine {
    /// The segment store directory.
    pub(crate) repository: PathBuf,
    /// The statement.
    pub(crate) statement: String,
    /// Its language.
    pub(crate) language: Language,
    /// The `-noLiterals` variant of the language.
    pub(crate) no_literals: bool,
    /// `Query.setLimit`.
    pub(crate) limit: Option<i64>,
    /// `Query.setOffset`.
    pub(crate) offset: Option<i64>,
    /// `NAME=VALUE` or `NAME=TYPE:VALUE`, in order.
    pub(crate) bindings: Vec<String>,
    /// The output format.
    pub(crate) format: OutputFormat,
    /// Optional bound on a rendered row before its line ending.
    pub(crate) max_row_bytes: Option<u64>,
    /// The `FileDataStore` directory.
    pub(crate) data_store: Option<PathBuf>,
}

/// A bind argument as given: its name, JCR type and text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BindArgument {
    /// The variable name.
    pub(crate) name: String,
    /// The type, `String` when none was given.
    pub(crate) property_type: PropertyType,
    /// The value's text.
    pub(crate) text: String,
}

/// Splits `NAME=VALUE` or `NAME=TYPE:VALUE`. TYPE is a JCR
/// `PropertyType` name, matched exactly (`String`, `Long`, `URI`, …); a
/// VALUE whose text before its first `:` is not one is a `String` value
/// as written, and `String:` makes any text a `String` value.
pub(crate) fn parse_bind_argument(argument: &str) -> Result<BindArgument, String> {
    let (name, rest) = argument
        .split_once('=')
        .ok_or_else(|| format!("--bind expects NAME=VALUE or NAME=TYPE:VALUE, got {argument:?}"))?;
    if name.is_empty() {
        return Err(format!("--bind has no variable name in {argument:?}"));
    }
    let typed = rest.split_once(':').and_then(|(prefix, text)| {
        (1..=12)
            .filter_map(PropertyType::from_tag)
            .find(|property_type| property_type.jcr_name() == prefix)
            .map(|property_type| (property_type, text))
    });
    let (property_type, text) = typed.unwrap_or((PropertyType::String, rest));
    Ok(BindArgument {
        name: name.to_owned(),
        property_type,
        text: text.to_owned(),
    })
}

/// `ValueFactory.createValue(text, type)` (`oak-store-spi`
/// `plugins/value/jcr/PartialValueFactory.createValue(String, int)`), or
/// the `ValueFormatException` text it throws.
///
/// `LONG`, `DOUBLE` and `DECIMAL` parse as `Long.parseLong`,
/// `Double.parseDouble` and `new BigDecimal(String)` do; `BOOLEAN` as
/// `Boolean.parseBoolean`; `DATE` is checked with Jackrabbit's
/// `ISO8601.parse` and kept as written; `BINARY` is the text's UTF-8
/// bytes. `STRING`, `NAME`, `PATH`, `REFERENCE`, `WEAKREFERENCE` and `URI`
/// are the session's factory's ([`ValueFactory::create_text_value`]): a
/// name or path mapped to its Oak form and checked, a reference checked
/// as a UUID, a URI parsed as `java.net.URI` parses it.
pub(crate) fn bind_value(
    factory: &ValueFactory,
    argument: &BindArgument,
) -> Result<PropertyValue, QueryError> {
    if let Some(value) = factory.create_text_value(argument.property_type, &argument.text) {
        return value;
    }
    let text = &argument.text;
    let invalid = || {
        exception(
            VALUE_FORMAT_EXCEPTION,
            format!(
                "Invalid value {text} for type {}",
                argument.property_type.jcr_name()
            ),
        )
    };
    let value = match argument.property_type {
        PropertyType::String
        | PropertyType::Name
        | PropertyType::Path
        | PropertyType::Reference
        | PropertyType::WeakReference
        | PropertyType::Uri => unreachable!("the factory creates the text types"),
        PropertyType::Binary => Value::Binary(BinaryReference::Bytes(text.as_bytes().to_vec())),
        PropertyType::Long => Value::Long(parse_long_str(text, 10).map_err(|_| invalid())?),
        PropertyType::Double => Value::Double(parse_double(text).map_err(|_| invalid())?),
        PropertyType::Decimal => Value::Decimal(BigDecimal::parse(text).map_err(|_| invalid())?),
        PropertyType::Boolean => Value::Boolean(text.eq_ignore_ascii_case("true")),
        PropertyType::Date => {
            if froe::writer::content_edit::TypedValue::from_text(PropertyType::Date, text).is_err()
            {
                return Err(exception(
                    VALUE_FORMAT_EXCEPTION,
                    format!("Invalid date {text}"),
                ));
            }
            Value::Date(text.clone())
        }
    };
    Ok(PropertyValue::single(argument.property_type, value))
}

/// An exception the JCR caller itself raises, before Oak sees the query.
/// Its phase is irrelevant: the command prints it unmapped.
fn exception(java_class: &str, message: String) -> QueryError {
    QueryError {
        java_class: java_class.to_owned(),
        message: message.into(),
        phase: froe::query::ErrorPhase::WhileIterating,
        cause: None,
        refusal: None,
        null_message: false,
    }
}

/// `Query.setLimit`/`setOffset`: a negative value is the caller's
/// `IllegalArgumentException` (`oak-jcr` `jcr/query/QueryImpl`).
fn check_window(limit: Option<i64>, offset: Option<i64>) -> Result<(), QueryError> {
    if let Some(limit) = limit.filter(|limit| *limit < 0) {
        return Err(exception(
            ILLEGAL_ARGUMENT_EXCEPTION,
            format!("Limit may not be negative, is: {limit}"),
        ));
    }
    if let Some(offset) = offset.filter(|offset| *offset < 0) {
        return Err(exception(
            ILLEGAL_ARGUMENT_EXCEPTION,
            format!("Offset may not be negative, is: {offset}"),
        ));
    }
    Ok(())
}

/// The exit code and standard-error line of a query error.
pub(crate) fn report_query_error(error: &QueryError) -> ExitCode {
    eprintln!("{}", sanitize_exception_text(&error.to_string()));
    ExitCode::from(if error.refusal.is_some() {
        REFUSAL_EXIT_CODE
    } else {
        EXCEPTION_EXIT_CODE
    })
}

/// Runs `froe query` on a thread with the stack the engine needs
/// ([`froe::query::STACK_SIZE`]): the store is opened and the rows are
/// printed there, since neither can move between threads.
pub(crate) fn run_query(command_line: QueryCommandLine) -> froe::Result<ExitCode> {
    std::thread::Builder::new()
        .name("froe-query".to_owned())
        .stack_size(froe::query::STACK_SIZE)
        .spawn(move || answer(command_line))
        .map_err(froe::Error::InputOutput)?
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

/// `froe query` on the current thread.
fn answer(command_line: QueryCommandLine) -> froe::Result<ExitCode> {
    let mut arguments = Vec::with_capacity(command_line.bindings.len());
    for binding in &command_line.bindings {
        match parse_bind_argument(binding) {
            Ok(argument) => arguments.push(argument),
            Err(message) => {
                eprintln!("froe: {}", sanitize_exception_text(&message));
                return Ok(ExitCode::from(USAGE_EXIT_CODE));
            }
        }
    }
    // Read-only, without the lock or progress.
    let repository = Repository::open_with_journal_limit(
        &command_line.repository,
        0,
        &mut froe::DiscardedProgress,
    )?;
    crate::head::warn_if_older_head(&repository);
    // The caller's order (docs/query.md, *Bind variables*): setLimit,
    // setOffset, then createValue for every binding, then `run`, which
    // raises what each bindValue, in order, and `execute` raise.
    if let Err(error) = check_window(command_line.limit, command_line.offset) {
        return Ok(report_query_error(&error));
    }
    let head = repository.head();
    let mut bindings = Vec::with_capacity(arguments.len());
    if !arguments.is_empty() {
        // The session's value factory, over the store's namespaces.
        let factory = match ValueFactory::new(&head) {
            Ok(factory) => factory,
            Err(error) => return Ok(report_query_error(&error)),
        };
        for argument in &arguments {
            match bind_value(&factory, argument) {
                Ok(value) => bindings.push((argument.name.clone(), value)),
                Err(error) => return Ok(report_query_error(&error)),
            }
        }
    }
    let request = QueryRequest {
        statement: command_line.statement,
        language: command_line.language,
        no_literals: command_line.no_literals,
        limit: command_line.limit,
        offset: command_line.offset,
        bindings,
        data_store: command_line.data_store.clone(),
    };
    // The sink reads a column's external binaries from the same data store.
    let provider = WithDataStore::new(&repository, command_line.data_store.as_deref());
    let stdout = std::io::stdout();
    let mut sink = OutputSink::new(
        command_line.format,
        std::io::BufWriter::new(stdout.lock()),
        Some(&provider),
    )
    .with_max_row_bytes(command_line.max_row_bytes);
    let outcome = froe::query::run(&repository, &head, &request, &mut sink);
    // Rows already printed reach standard output before the exception.
    let (_, failure) = sink.finish();
    match failure {
        Some(SinkFailure::Output(error)) if error.kind() == std::io::ErrorKind::BrokenPipe => {
            Ok(ExitCode::SUCCESS)
        }
        Some(SinkFailure::Output(error)) => Err(froe::Error::InputOutput(error)),
        Some(SinkFailure::Value(ValueFailure::Query(error))) => {
            let _ = std::io::stdout().flush();
            Ok(report_query_error(&error))
        }
        Some(SinkFailure::Value(ValueFailure::Store(details))) => {
            eprintln!("froe: {}", sanitize_exception_text(&details));
            Ok(ExitCode::FAILURE)
        }
        None => match outcome {
            Ok(_) => Ok(ExitCode::SUCCESS),
            Err(error) => {
                let _ = std::io::stdout().flush();
                Ok(report_query_error(&error))
            }
        },
    }
}
