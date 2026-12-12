//! `froe query`: what Oak 1.90.0 answers an admin session of the pinned
//! `apache/sling:14` image for a JCR-SQL2, SQL (JCR 1.0) or `XPath`
//! statement over the same store — rows, row order, columns, values,
//! `EXPLAIN` and `MEASURE` text and, when Oak refuses, the exception the
//! JCR caller sees.
//!
//! Specifications: `docs/analysis/query-languages.md` (QL),
//! `docs/analysis/query-engine.md` (QE) and
//! `docs/analysis/query-indexes.md` (QI); plan
//! `docs/plans/0013-oak-exact-query/`. Read-only: nothing here takes the
//! repository lock or writes a file.
//!
//! The tree:
//!
//! * [`model`] — settings, values, the syntax tree, filters and the
//!   engine–index contract;
//! * `language` — tokenizers, grammars, the `XPath` conversion and the
//!   full-text grammar (QL §3–§8);
//! * `engine` — normalisation, plan selection, evaluation and results
//!   (QE, QL §10–§12);
//! * `indexes` — traversal, the property family and Lucene (QI).
//!
//! [`run`] opens what Oak's caller has — the repository root, the
//! node-type registry, the image's settings and the `--data-store`
//! directory — offers the query indexes in Oak's provider order
//! (`indexes::offered_indexes`, QE §1.1) and runs the statement through
//! the engine's driver.

use std::fmt;
use std::path::PathBuf;

use crate::content::{NodeState, SegmentProvider};
use crate::java_text::JavaText;

pub mod blob_store;
pub(crate) mod engine;
pub(crate) mod indexes;
pub(crate) mod language;
pub mod model;
pub mod value_factory;

use model::values::PropertyValue;

/// The query language a statement is written in (QL §1.1).
///
/// `JCR-JQOM` is not offered: it is the JCR object model rendered to
/// SQL-2 text before Oak parses it, so a statement in it is an
/// [`Language::Sql2`] statement. The `-noLiterals` variants are
/// [`QueryRequest::no_literals`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    /// `JCR-SQL2`.
    Sql2,
    /// `sql`, the JCR 1.0 dialect (QL §6).
    Sql,
    /// `xpath`, converted to SQL-2 first (QL §7).
    XPath,
}

/// One statement to answer, with what the JCR caller sets on the query.
#[derive(Debug, Clone, PartialEq)]
pub struct QueryRequest {
    /// The statement text.
    pub statement: String,
    /// Its language.
    pub language: Language,
    /// The `-noLiterals` suffix: number and text literals are refused
    /// (QL §1.1, §3.6).
    pub no_literals: bool,
    /// `Query.setLimit`, when the caller set it (QL §1.2 step 6).
    pub limit: Option<i64>,
    /// `Query.setOffset`, when the caller set it (QL §1.2 step 6).
    pub offset: Option<i64>,
    /// `Query.bindValue` calls, in the caller's order.
    pub bindings: Vec<(String, PropertyValue)>,
    /// A `FileDataStore` directory holding binaries the store references by
    /// identifier.
    pub data_store: Option<PathBuf>,
}

/// The columns of a result, as `QueryResult` reports them (QL §12.2,
/// §12.9).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct QueryColumns {
    /// `getColumnNames()`.
    pub column_names: Vec<String>,
    /// `getSelectorNames()`.
    pub selector_names: Vec<String>,
    /// `getColumnSelectorNames()`: the selector of each column.
    pub column_selector_names: Vec<String>,
}

/// One result row (QL §12.9).
#[derive(Debug, Clone, PartialEq)]
pub struct QueryRow {
    /// `Row.getPath()`, when the result has a single column selector.
    pub path: Option<String>,
    /// One value per column; `None` is a null.
    pub values: Vec<Option<PropertyValue>>,
}

/// Where [`run`] delivers a result: the columns once, then each row as
/// Oak produces it, so rows before an exception Oak raises while
/// iterating are delivered before the error (QL §13.1).
pub trait RowSink {
    /// Receives the result's columns, before any row.
    fn columns(&mut self, columns: &QueryColumns) -> std::io::Result<()>;
    /// Receives one row.
    fn row(&mut self, row: &QueryRow) -> std::io::Result<()>;
    /// Receives one row with `values`, which reads any column of it by
    /// name as `Row.getValue` does — a column the statement does not
    /// select too (QL §12.2). The default hands the row to [`Self::row`].
    fn row_with_values(&mut self, row: &QueryRow, values: &dyn RowValues) -> std::io::Result<()> {
        let _ = values;
        self.row(row)
    }
}

/// `Row.getValue(columnName)` of the row a [`RowSink`] receives.
pub trait RowValues {
    /// The value of the column `column`: a selected column's value; for
    /// `jcr:path` not selected, the row's path; for a `rep:excerpt…`
    /// column not selected, Oak's excerpt fallback (QL §12.2).
    ///
    /// # Errors
    ///
    /// What `Row.getValue` lets escape: `RepositoryException` wrapping the
    /// `IllegalArgumentException` of an unknown column or of a row of
    /// several selectors, or what reading the store raises.
    fn value(&self, column: &str) -> Result<Option<PropertyValue>, QueryError>;
}

/// What a completed [`run`] reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct QueryOutcome {
    /// The rows delivered to the sink.
    pub rows: u64,
}

/// The stack [`run`] needs: its parsers bound a statement's nesting below
/// what the image's JVM answers (QL §13.5), and the engine then recurses
/// over trees that deep — the union of up to 4000 queries an `OR` becomes,
/// a 500-level full-text expression. Run [`run`] on a thread with at least
/// this much stack (`froe query` does); its inputs borrow the store and
/// the caller's output, so [`run`] cannot move itself to such a thread.
///
/// Measured in a debug build: the 3999-operator `OR` chain overflows 16
/// MiB and answers in 32 MiB; this keeps four times that. Only the pages
/// a query touches are committed.
pub const STACK_SIZE: usize = 128 * 1024 * 1024;

/// Answers `request` over the content tree below `super_root` (the head's
/// super-root, whose `root` child is the repository root), delivering the
/// columns and rows to `sink`, as the JCR caller's `createQuery`, its
/// `bindValue` calls in order, `execute` and the iteration of the rows do
/// (QL §1.2).
///
/// A sink method that fails stops the run at once; the caller reports its
/// own failure in place of the error returned then.
///
/// # Errors
///
/// A [`QueryError`] carrying the exception Oak raises for the same
/// statement and store, in its phase, or a refusal.
pub fn run(
    provider: &dyn SegmentProvider,
    super_root: &NodeState<'_>,
    request: &QueryRequest,
    sink: &mut dyn RowSink,
) -> Result<QueryOutcome, QueryError> {
    let root = super_root
        .child_node("root")
        .map_err(|error| indexes::property::unreadable(&error))?
        .ok_or_else(|| {
            QueryError::refused(
                indexes::property::STORE_UNREADABLE_RULE,
                "the head has no repository root",
            )
        })?;
    let registry = indexes::type_registry::TypeRegistry::new(&root)
        .map_err(|error| indexes::property::unreadable(&error))?;
    let provider = WithDataStore::new(provider, request.data_store.as_deref());
    let provider: &dyn SegmentProvider = &provider;
    let cx = model::index_api::QueryContext {
        provider,
        root,
        settings: &model::settings::Settings::IMAGE,
        node_types: &registry,
        data_store: request.data_store.as_deref(),
    };
    let binaries = engine::evaluate::StoreBinaries { provider };
    let offered = indexes::OfferedIndexes::new(&binaries);
    let offered = offered.as_list();
    let request = bound_by_the_caller(request);
    if !request.bindings.is_empty() {
        // `QueryImpl.bindValue`: the first call parses the statement.
        engine::driver::check_bind_names(&cx, &offered, &request)?;
    }
    engine::driver::execute(&cx, &offered, &request, sink)
}

/// A store's provider with the `FileDataStore` its external binaries are
/// read from ([`SegmentProvider::data_store`]): the blob store Oak's
/// `FileStore` is built with, which the value conversions' binaries
/// (`engine::evaluate::StoreBinaries`) and a caller printing a result's
/// binaries ([`blob_store`]) read through.
pub struct WithDataStore<'a> {
    provider: &'a dyn SegmentProvider,
    data_store: Option<&'a std::path::Path>,
}

impl<'a> WithDataStore<'a> {
    /// `provider` with the `FileDataStore` directory `data_store`.
    #[must_use]
    pub fn new(provider: &'a dyn SegmentProvider, data_store: Option<&'a std::path::Path>) -> Self {
        Self {
            provider,
            data_store,
        }
    }
}

impl SegmentProvider for WithDataStore<'_> {
    fn segment(
        &self,
        segment_identifier: crate::segment::identifier::SegmentIdentifier,
    ) -> crate::Result<crate::segment::view::SegmentView<'_>> {
        self.provider.segment(segment_identifier)
    }

    fn string(
        &self,
        record_identifier: crate::segment::record::RecordIdentifier,
    ) -> crate::Result<std::sync::Arc<str>> {
        self.provider.string(record_identifier)
    }

    fn template(
        &self,
        record_identifier: crate::segment::record::RecordIdentifier,
    ) -> crate::Result<std::sync::Arc<crate::content::template::Template>> {
        self.provider.template(record_identifier)
    }

    fn data_store(&self) -> Option<&std::path::Path> {
        self.data_store
    }
}

/// `request` with each bound binary as the JCR caller's `ValueFactory`
/// makes it: written to the session's segment store
/// ([`BinaryReference::Created`](model::values::BinaryReference::Created)).
fn bound_by_the_caller(request: &QueryRequest) -> std::borrow::Cow<'_, QueryRequest> {
    use model::values::{BinaryReference, Value};
    let made_here = |value: &Value| matches!(value, Value::Binary(BinaryReference::Bytes(_)));
    if !request
        .bindings
        .iter()
        .any(|(_, value)| value.values.iter().any(made_here))
    {
        return std::borrow::Cow::Borrowed(request);
    }
    let mut owned = request.clone();
    for (_, value) in &mut owned.bindings {
        for value in &mut value.values {
            if let Value::Binary(BinaryReference::Bytes(bytes)) = value {
                *value = Value::Binary(BinaryReference::Created(std::mem::take(bytes)));
            }
        }
    }
    std::borrow::Cow::Owned(owned)
}

/// When Oak raised an exception, relative to the rows (QL §1.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorPhase {
    /// While parsing, preparing or executing (QL §1.2 steps 1–8): before
    /// any row, and mapped by the JCR layer.
    BeforeRows,
    /// While iterating the rows: after the rows before it, and reaching
    /// the caller unchanged.
    WhileIterating,
}

/// `java.text.ParseException`.
const PARSE_EXCEPTION: &str = "java.text.ParseException";
/// `java.lang.IllegalArgumentException`.
const ILLEGAL_ARGUMENT_EXCEPTION: &str = "java.lang.IllegalArgumentException";
/// `java.lang.NumberFormatException`, a subclass of
/// `IllegalArgumentException`.
const NUMBER_FORMAT_EXCEPTION: &str = "java.lang.NumberFormatException";
/// `javax.jcr.query.InvalidQueryException`.
const INVALID_QUERY_EXCEPTION: &str = "javax.jcr.query.InvalidQueryException";
/// `javax.jcr.RepositoryException`.
const REPOSITORY_EXCEPTION: &str = "javax.jcr.RepositoryException";

/// The refusal code of [`QueryError::not_built`].
const NOT_BUILT: &str = "not-built";

/// The `IllegalArgumentException` family QL §1.3 names: the class itself
/// and `NumberFormatException`.
fn is_illegal_argument(java_class: &str) -> bool {
    java_class == ILLEGAL_ARGUMENT_EXCEPTION || java_class == NUMBER_FORMAT_EXCEPTION
}

/// An exception Oak raises for a statement, or froe's refusal to answer.
///
/// `java_class` and `message` are the exception **Oak** throws; the
/// [`Display`](fmt::Display) form is what the JCR caller sees once the JCR
/// layer has mapped it (QL §1.3), as `<class>: <message>`. A refusal has
/// an empty `java_class` and displays as `<refusal>: <message>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryError {
    /// The fully qualified Java class of the exception Oak throws.
    pub java_class: String,
    /// Its message (`getMessage()`), a Java string that may hold an
    /// unpaired surrogate; empty when [`null_message`] is set.
    ///
    /// [`null_message`]: QueryError::null_message
    pub message: JavaText,
    /// `getMessage()` is Java's `null`: `toString()` is then the class
    /// name alone.
    pub null_message: bool,
    /// When Oak throws it.
    pub phase: ErrorPhase,
    /// Its cause, when Oak chains one.
    pub cause: Option<Box<QueryError>>,
    /// A refusal: `R-query-…`, or `not-built` while the plan that answers
    /// the request has not landed. `None` for an Oak exception.
    pub refusal: Option<&'static str>,
}

impl QueryError {
    /// The exception `java_class` with `message`, thrown before any row.
    #[must_use]
    #[allow(
        dead_code,
        reason = "the constructor the parsers and the engine raise Oak's exceptions with"
    )]
    pub(crate) fn new(java_class: impl Into<String>, message: impl Into<JavaText>) -> Self {
        Self {
            java_class: java_class.into(),
            message: message.into(),
            phase: ErrorPhase::BeforeRows,
            cause: None,
            refusal: None,
            null_message: false,
        }
    }

    /// The exception `java_class` with `message`, where `None` is Java's
    /// `null` message, thrown before any row.
    #[must_use]
    pub(crate) fn java(java_class: impl Into<String>, message: Option<JavaText>) -> Self {
        let null_message = message.is_none();
        let mut error = Self::new(java_class, message.unwrap_or_default());
        error.null_message = null_message;
        error
    }

    /// The refusal `rule` (`R-query-…`), raised before any row.
    #[must_use]
    #[allow(
        dead_code,
        reason = "raised by the parsers' nesting bound and the data-store reader"
    )]
    pub(crate) fn refused(rule: &'static str, message: impl Into<JavaText>) -> Self {
        Self {
            java_class: String::new(),
            message: message.into(),
            phase: ErrorPhase::BeforeRows,
            cause: None,
            refusal: Some(rule),
            null_message: false,
        }
    }

    /// The refusal of a request whose answer needs `task` of plan 0013,
    /// which has not landed.
    #[must_use]
    pub(crate) fn not_built(task: &'static str) -> Self {
        Self {
            java_class: String::new(),
            message: format!(
                "froe query cannot answer yet: task {task} of plan 0013 has not landed"
            )
            .into(),
            phase: ErrorPhase::BeforeRows,
            cause: None,
            refusal: Some(NOT_BUILT),
            null_message: false,
        }
    }

    /// The same exception with `cause` chained.
    #[must_use]
    #[allow(
        dead_code,
        reason = "Oak chains causes when init wraps an exception (QL §1.2 step 5)"
    )]
    pub(crate) fn caused_by(mut self, cause: QueryError) -> Self {
        self.cause = Some(Box::new(cause));
        self
    }

    /// The same exception, thrown while iterating the rows.
    #[must_use]
    #[allow(
        dead_code,
        reason = "raised by the read and memory limits and row evaluation"
    )]
    pub(crate) fn while_iterating(mut self) -> Self {
        self.phase = ErrorPhase::WhileIterating;
        self
    }

    /// `error` as `Row.getValue`/`Row.getPath` let it escape: an
    /// `IllegalArgumentException` (or subclass) becomes
    /// `RepositoryException(e)`, anything else is unchanged; either way
    /// raised while iterating (QL §1.3, §12.9).
    #[must_use]
    pub(crate) fn from_row_access(error: QueryError) -> Self {
        if error.refusal.is_none() && is_illegal_argument(&error.java_class) {
            Self {
                java_class: REPOSITORY_EXCEPTION.to_owned(),
                message: error.java_text(),
                phase: ErrorPhase::WhileIterating,
                cause: Some(Box::new(error)),
                refusal: None,
                null_message: false,
            }
        } else {
            error.while_iterating()
        }
    }

    /// The class the JCR caller sees, or `None` for a refusal (QL §1.3):
    /// `InvalidQueryException` for a `ParseException` or an
    /// `IllegalArgumentException` (or `NumberFormatException`) thrown
    /// before the rows, otherwise the class Oak throws.
    #[must_use]
    pub fn jcr_class(&self) -> Option<&str> {
        if self.refusal.is_some() {
            None
        } else if self.is_mapped_to_invalid_query() {
            Some(INVALID_QUERY_EXCEPTION)
        } else {
            Some(&self.java_class)
        }
    }

    /// The message the JCR caller sees (QL §1.3): for an exception the
    /// JCR layer wraps in `InvalidQueryException(e)`, `e.toString()`
    /// (`<class>: <message>`, or the class alone for a `null` message);
    /// otherwise Oak's own message, `None` for Java's `null`.
    #[must_use]
    pub fn jcr_message(&self) -> Option<JavaText> {
        if self.is_mapped_to_invalid_query() {
            Some(self.java_text())
        } else if self.null_message {
            None
        } else {
            Some(self.message.clone())
        }
    }

    /// `Throwable.toString()` of Oak's exception: `<class>: <message>`,
    /// or the class alone when the message is `null`.
    fn java_text(&self) -> JavaText {
        if self.null_message {
            JavaText::from(&self.java_class)
        } else {
            let mut units: Vec<u16> = format!("{}: ", self.java_class).encode_utf16().collect();
            units.extend_from_slice(&self.message.units());
            JavaText::from_units(&units)
        }
    }

    /// Whether `QueryManagerImpl.executeQuery` wraps this exception in
    /// `InvalidQueryException` (QL §1.3).
    fn is_mapped_to_invalid_query(&self) -> bool {
        self.refusal.is_none()
            && self.phase == ErrorPhase::BeforeRows
            && (self.java_class == PARSE_EXCEPTION || is_illegal_argument(&self.java_class))
    }
}

impl fmt::Display for QueryError {
    /// The JCR caller's text, `Throwable.toString()` of what it catches:
    /// `<class>: <message>` (QL §1.3), the class alone for a `null`
    /// message; or `<refusal>: <message>` for a refusal. It is the text a
    /// Java caller prints: each unpaired surrogate as `?`
    /// ([`JavaText::printed`]).
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.refusal, self.jcr_class(), self.jcr_message()) {
            (Some(rule), _, _) => write!(formatter, "{rule}: {}", self.message.printed()),
            (None, class, Some(message)) => {
                write!(
                    formatter,
                    "{}: {}",
                    class.unwrap_or_default(),
                    message.printed()
                )
            }
            (None, class, None) => formatter.write_str(class.unwrap_or_default()),
        }
    }
}

impl std::error::Error for QueryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.cause
            .as_deref()
            .map(|cause| cause as &(dyn std::error::Error + 'static))
    }
}

#[cfg(test)]
mod tests {
    use super::{ErrorPhase, QueryError};

    // QL §1.3: a `ParseException` thrown while executing reaches the
    // caller as `InvalidQueryException(e)`, whose message is
    // `e.toString()`. The text is QL §5.1's syntax-error shape.
    #[test]
    fn a_parse_exception_before_the_rows_is_an_invalid_query_exception() {
        let error = QueryError::new(
            "java.text.ParseException",
            "Query: select * fro(*); expected: FROM",
        );
        assert_eq!(
            error.to_string(),
            "javax.jcr.query.InvalidQueryException: java.text.ParseException: \
             Query: select * fro(*); expected: FROM"
        );
        assert_eq!(
            error.jcr_class(),
            Some("javax.jcr.query.InvalidQueryException")
        );
    }

    // QL §1.3: `IllegalArgumentException` is wrapped the same way, with
    // its own class name in the message (QL §13.2's traversal text).
    #[test]
    fn an_illegal_argument_exception_before_the_rows_is_an_invalid_query_exception() {
        let error = QueryError::new(
            "java.lang.IllegalArgumentException",
            "Traversal query (query without index): SELECT * FROM [nt:base] \
             OPTION(TRAVERSAL FAIL); called by (<function not configured>); consider creating an index",
        );
        assert_eq!(
            error.to_string(),
            "javax.jcr.query.InvalidQueryException: java.lang.IllegalArgumentException: \
             Traversal query (query without index): SELECT * FROM [nt:base] \
             OPTION(TRAVERSAL FAIL); called by (<function not configured>); consider creating an index"
        );
    }

    // QL §1.3 "incl. `NumberFormatException`"; QL §14 case 11.
    #[test]
    fn a_number_format_exception_before_the_rows_is_an_invalid_query_exception() {
        let error = QueryError::new("java.lang.NumberFormatException", "For input string: \"x\"");
        assert_eq!(
            error.to_string(),
            "javax.jcr.query.InvalidQueryException: java.lang.NumberFormatException: \
             For input string: \"x\""
        );
    }

    // QL §1.3: anything else propagates unchanged.
    #[test]
    fn other_exceptions_before_the_rows_propagate_unchanged() {
        for (class, message) in [
            ("java.lang.UnsupportedOperationException", "unsupported"),
            ("java.lang.IllegalStateException", "illegal state"),
            (
                "java.lang.StringIndexOutOfBoundsException",
                "index 3, length 2",
            ),
        ] {
            let error = QueryError::new(class, message);
            assert_eq!(error.to_string(), format!("{class}: {message}"));
            assert_eq!(error.jcr_class(), Some(class));
            assert_eq!(
                error
                    .jcr_message()
                    .as_ref()
                    .map(crate::java_text::JavaText::lossy),
                Some(message)
            );
        }
    }

    // QL §1.3 and §13.1: exceptions thrown while iterating propagate
    // unchanged, a `ParseException` or `IllegalArgumentException` included.
    #[test]
    fn exceptions_while_iterating_propagate_unchanged() {
        let read_limit = QueryError::new(
            "org.apache.jackrabbit.oak.query.RuntimeNodeTraversalException",
            "The query read or traversed more than 100000 nodes. To avoid affecting \
             other tasks, processing was stopped.",
        )
        .while_iterating();
        assert_eq!(
            read_limit.to_string(),
            "org.apache.jackrabbit.oak.query.RuntimeNodeTraversalException: The query \
             read or traversed more than 100000 nodes. To avoid affecting other tasks, \
             processing was stopped."
        );
        for class in [
            "java.text.ParseException",
            "java.lang.IllegalArgumentException",
            "java.lang.NumberFormatException",
        ] {
            let error = QueryError::new(class, "m").while_iterating();
            assert_eq!(error.phase, ErrorPhase::WhileIterating);
            assert_eq!(error.to_string(), format!("{class}: m"));
        }
    }

    // QL §1.3, §12.9: `Row.getPath`/`getValue` wrap an
    // `IllegalArgumentException` as `RepositoryException(e)`.
    #[test]
    fn an_illegal_argument_from_a_row_is_a_repository_exception() {
        let error = QueryError::from_row_access(QueryError::new(
            "java.lang.IllegalArgumentException",
            "More than one selector",
        ));
        assert_eq!(
            error.to_string(),
            "javax.jcr.RepositoryException: java.lang.IllegalArgumentException: \
             More than one selector"
        );
        assert_eq!(error.phase, ErrorPhase::WhileIterating);
        assert_eq!(
            error
                .cause
                .as_deref()
                .map(|cause| cause.java_class.as_str()),
            Some("java.lang.IllegalArgumentException")
        );
        let other = QueryError::from_row_access(QueryError::new(
            "java.lang.UnsupportedOperationException",
            "m",
        ));
        assert_eq!(
            other.to_string(),
            "java.lang.UnsupportedOperationException: m"
        );
        assert_eq!(other.phase, ErrorPhase::WhileIterating);
    }

    // QL §1.2 step 5: the cause is kept on the error and as its source,
    // and does not change the caller's text.
    #[test]
    fn a_cause_is_chained_without_changing_the_text() {
        let cause = QueryError::new("java.lang.IllegalArgumentException", "inner");
        let error = QueryError::new("java.text.ParseException", "q: inner").caused_by(cause);
        assert_eq!(
            error.to_string(),
            "javax.jcr.query.InvalidQueryException: java.text.ParseException: q: inner"
        );
        assert_eq!(
            error.cause.as_deref().map(|cause| cause.message.lossy()),
            Some("inner")
        );
        assert!(std::error::Error::source(&error).is_some());
    }

    // Refusals name their rule and have no Java class.
    #[test]
    fn refusals_display_their_rule() {
        let error = QueryError::refused("R-query-stack-depth", "nested deeper than 1000");
        assert_eq!(
            error.to_string(),
            "R-query-stack-depth: nested deeper than 1000"
        );
        assert_eq!(error.jcr_class(), None);
        let not_built = QueryError::not_built("wire-the-query-api");
        assert_eq!(not_built.refusal, Some("not-built"));
        assert_eq!(
            not_built.to_string(),
            "not-built: froe query cannot answer yet: task wire-the-query-api of plan \
             0013 has not landed"
        );
    }
}
