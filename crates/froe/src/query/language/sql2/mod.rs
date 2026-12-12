//! JCR-SQL2: the tokenizer, the grammar that builds the statement's syntax
//! tree, the static and dynamic operands, and the syntax-error messages
//! the JCR caller sees; and SQL (JCR 1.0), which the same parser reads in
//! its SQL mode.
//!
//! QL §3–§5 (with §1.2 for the parse step) specify SQL-2; QL §6 specifies
//! SQL (JCR 1.0). Task 1322 `parse-sql2` of plan 0013 fills this module;
//! task 1323 `parse-sql1` fills its `sql1` child.
//!
//! The port is `oak-core` `query/SQL2Parser.java` (Apache Jackrabbit Oak
//! 1.90.0, read at the tag): `lexer` is its tokenizer and error text,
//! `parser` its statement, source and constraint grammar, `operands` its
//! operands and constraint functions. Oak's parser carries the SQL-1
//! branches inline (`supportSQL1`), and so does this one
//! ([`Dialect::Sql1`]).
//!
//! **Node types.** The parser reads the registry where Oak's does
//! (`NodeStateNodeTypeInfoProvider`, through the query `TypeRegistry`)
//! and maps a `{uri}local` type name as the session's `GlobalNameMapper`
//! does (`rep:nsdata`). A failed read is `R-query-store-unreadable`.
//!
//! **Bounds** (QL §13.5, `R-query-stack-depth`): parentheses, nested
//! functions and `CAST`/`TIMESTAMP` each take one level of
//! `Settings::nesting_depth_limit`; the parse runs on a thread whose stack
//! fits that many levels. `AND`/`OR` chains, `NOT` runs and joins are
//! built in loops and bounded in depth by `parser::CHAIN_DEPTH_LIMIT`,
//! `UNION` chains by `parser::UNION_LIMIT`; past those the statement is
//! still parsed to its end, so a syntax error wins, and then refused.

#![allow(
    dead_code,
    reason = "the parser is called by run-the-engine (1338) and its SQL mode by parse-sql1 (1323)"
)]

mod lexer;
mod operands;
mod parser;
pub(crate) mod sql1;

use std::sync::mpsc;

use crate::content::NodeState;
use crate::content::node::PropertyValues;
use crate::query::QueryError;
use crate::query::indexes::property::unreadable;
use crate::query::indexes::type_registry::{SelectorTypeSets, TypeRegistry, selector_type_sets};
use crate::query::model::ast::{Ordering, QueryOptions, Statement, Union};
use crate::query::language::nesting::Nesting;
use crate::query::model::settings::Settings;

use lexer::Lexer;
pub(crate) use lexer::PARSE_EXCEPTION;
#[cfg(test)]
pub(crate) use parser::{NEGATION_RUN, NESTING, PARENS};

/// The language the parser reads (QL §1.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dialect {
    /// `JCR-SQL2`.
    Sql2,
    /// `sql` (JCR 1.0): `setSupportSQL1(true)` (QL §6).
    Sql1,
    /// The SQL-2 text the `XPath` converter produced:
    /// `setIncludeSelectorNameInWildcardColumns(false)` (QL §4.3).
    XPath,
}

/// The parser's settings for one statement.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ParseOptions {
    /// The language.
    pub(crate) dialect: Dialect,
    /// `false` for a `-noLiterals` language: `setAllowTextLiterals(false)`
    /// and `setAllowNumberLiterals(false)` (QL §3.6).
    pub(crate) allow_literals: bool,
}

/// The base of the parse thread's stack.
const STACK_BASE: usize = 4 * 1024 * 1024;

/// The parse thread's stack per nesting level: one level is at most four
/// frames of the recursive descent.
const STACK_PER_LEVEL: usize = 128 * 1024;

/// `QueryEngineImpl.parseQuery`'s length check (QL §1.2 step 1): past
/// `query_length_error_limit` UTF-16 units, a `ParseException` (the warning
/// limit only logs). It runs before the validator and the parse.
pub(crate) fn check_query_length(statement: &[u16], settings: &Settings) -> Result<(), QueryError> {
    let length = statement.len();
    if length > settings.query_length_error_limit {
        return Err(QueryError::new(
            PARSE_EXCEPTION,
            format!(
                "Query length {length} is larger than max supported query length: {}",
                settings.query_length_error_limit
            ),
        ));
    }
    Ok(())
}

/// `new SQL2Parser(…).parse(statement, false)` (QL §1.2 step 3): the
/// statement's syntax tree, reading node types and namespaces from `root`.
/// Errors are Oak's (`ParseException`, an `IllegalArgumentException` or a
/// `NumberFormatException` from a conversion) or froe's refusals.
pub(crate) fn parse(
    statement: &[u16],
    options: ParseOptions,
    root: &NodeState<'_>,
) -> Result<Statement, QueryError> {
    let store = StoreLookup {
        root,
        registry: TypeRegistry::new(root).map_err(|error| unreadable(&error))?,
    };
    let nesting = parser::NESTING;
    let stack = STACK_BASE.saturating_add(nesting.deepest().saturating_mul(STACK_PER_LEVEL));
    let (request_sender, requests) = mpsc::channel::<Request>();
    let (answer_sender, answers) = mpsc::channel::<Result<Answer, QueryError>>();
    let remote = ChannelLookup {
        requests: request_sender,
        answers,
    };
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name("froe-sql2".to_owned())
            .stack_size(stack)
            .spawn_scoped(scope, move || {
                parse_with(statement, options, &remote, nesting)
            });
        let Ok(worker) = worker else {
            return parse_with(statement, options, &store, nesting);
        };
        // The store is not shared across threads: the caller answers the
        // parser's lookups until the parser is done.
        while let Ok(request) = requests.recv() {
            if answer_sender.send(store.answer(request)).is_err() {
                break;
            }
        }
        worker
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

/// The parse itself, on the current thread.
fn parse_with(
    statement: &[u16],
    options: ParseOptions,
    lookup: &dyn TypeLookup,
    nesting: Nesting<4>,
) -> Result<Statement, QueryError> {
    let lexer = Lexer::new(
        statement,
        options.dialect == Dialect::Sql1,
        options.allow_literals,
    )?;
    parser::Parser::new(lexer, lookup, options.dialect, nesting).parse()
}

/// What the parser reads from the repository.
pub(crate) trait TypeLookup {
    /// `namePathMapper.getOakName(name)`: `None` where Oak throws
    /// `RepositoryException("Invalid jcr name " + name)`.
    fn oak_name(&self, name: &str) -> Result<Option<String>, QueryError>;
    /// `getNodeTypeInfo(name).exists()`.
    fn exists(&self, name: &str) -> Result<bool, QueryError>;
    /// The `SelectorImpl` constructor's sets.
    fn selector_sets(&self, name: &str) -> Result<SelectorTypeSets, QueryError>;
    /// `getWildcardColumns()`: the named single-valued properties.
    fn wildcard_columns(&self, name: &str) -> Result<Vec<String>, QueryError>;
}

/// A lookup from the parse thread to the caller's.
enum Request {
    OakName(String),
    Exists(String),
    SelectorSets(String),
    WildcardColumns(String),
}

/// The answer to a [`Request`].
enum Answer {
    OakName(Option<String>),
    Exists(bool),
    SelectorSets(Box<SelectorTypeSets>),
    WildcardColumns(Vec<String>),
}

/// The lookups of a store: the registry and the namespace data.
struct StoreLookup<'a, 'provider> {
    root: &'a NodeState<'provider>,
    registry: TypeRegistry<'provider>,
}

impl StoreLookup<'_, '_> {
    /// Answers one request.
    fn answer(&self, request: Request) -> Result<Answer, QueryError> {
        Ok(match request {
            Request::OakName(name) => Answer::OakName(self.oak_name(&name)?),
            Request::Exists(name) => Answer::Exists(self.exists(&name)?),
            Request::SelectorSets(name) => {
                Answer::SelectorSets(Box::new(self.selector_sets(&name)?))
            }
            Request::WildcardColumns(name) => {
                Answer::WildcardColumns(self.wildcard_columns(&name)?)
            }
        })
    }

    /// `rep:nsdata`'s prefix for `uri` (`getOakPrefixOrNull`): the string
    /// of the property named `escapeIllegalJcrChars(uri)`, or `None`.
    fn prefix(&self, uri: &str) -> Result<Option<String>, QueryError> {
        let read = || -> crate::error::Result<Option<String>> {
            let mut node = self.root.child_node("jcr:system")?;
            for name in ["rep:namespaces", "rep:nsdata"] {
                node = match node {
                    Some(node) => node.child_node(name)?,
                    None => None,
                };
            }
            let Some(node) = node else {
                return Ok(None);
            };
            Ok(match node.property(&encode_uri(uri))? {
                Some(property) => match property.values {
                    PropertyValues::Single(value) => value.as_text(),
                    PropertyValues::Multiple(_) => None,
                },
                None => None,
            })
        };
        read().map_err(|error| unreadable(&error))
    }
}

impl TypeLookup for StoreLookup<'_, '_> {
    /// `GlobalNameMapper.getOakNameOrNull`: a `{uri}local` name maps
    /// through its namespace (`{}local` → `local`, `{internal}local` →
    /// `rep:local`, a URI with `:` → its registered prefix or `None`);
    /// every other name is itself.
    fn oak_name(&self, name: &str) -> Result<Option<String>, QueryError> {
        let Some(rest) = name.strip_prefix('{') else {
            return Ok(Some(name.to_owned()));
        };
        let Some(brace) = rest.find('}') else {
            return Ok(Some(name.to_owned()));
        };
        let (uri, local) = (&rest[..brace], &rest[brace + 1..]);
        if uri.is_empty() {
            return Ok(Some(local.to_owned()));
        }
        if uri == "internal" {
            return Ok(Some(format!("rep:{local}")));
        }
        if uri.contains(':') {
            return Ok(self.prefix(uri)?.map(|prefix| format!("{prefix}:{local}")));
        }
        Ok(Some(name.to_owned()))
    }

    fn exists(&self, name: &str) -> Result<bool, QueryError> {
        self.registry
            .node_type_info(name)
            .map(|node_type| node_type.exists())
            .map_err(|error| unreadable(&error))
    }

    fn selector_sets(&self, name: &str) -> Result<SelectorTypeSets, QueryError> {
        let node_type = self
            .registry
            .node_type_info(name)
            .map_err(|error| unreadable(&error))?;
        selector_type_sets(&node_type)
            .map_err(|error| unreadable(&error))?
            .ok_or_else(|| {
                unreadable(&format!(
                    "the node type {name} has no single NAME jcr:nodeTypeName"
                ))
            })
    }

    fn wildcard_columns(&self, name: &str) -> Result<Vec<String>, QueryError> {
        self.registry
            .node_type_info(name)
            .and_then(|node_type| node_type.named_single_valued_properties())
            .map_err(|error| unreadable(&error))
    }
}

/// The parse thread's side of the lookups.
struct ChannelLookup {
    requests: mpsc::Sender<Request>,
    answers: mpsc::Receiver<Result<Answer, QueryError>>,
}

impl ChannelLookup {
    /// Sends `request` and waits for its answer.
    fn ask(&self, request: Request) -> Result<Answer, QueryError> {
        let lost = || QueryError::refused(STORE_UNREADABLE, "the store reader stopped");
        self.requests.send(request).map_err(|_| lost())?;
        self.answers.recv().map_err(|_| lost())?
    }
}

/// The refusal of a failed store read.
const STORE_UNREADABLE: &str = "R-query-store-unreadable";

impl TypeLookup for ChannelLookup {
    fn oak_name(&self, name: &str) -> Result<Option<String>, QueryError> {
        match self.ask(Request::OakName(name.to_owned()))? {
            Answer::OakName(answer) => Ok(answer),
            _ => unreachable!("each request has its own answer"),
        }
    }

    fn exists(&self, name: &str) -> Result<bool, QueryError> {
        match self.ask(Request::Exists(name.to_owned()))? {
            Answer::Exists(answer) => Ok(answer),
            _ => unreachable!("each request has its own answer"),
        }
    }

    fn selector_sets(&self, name: &str) -> Result<SelectorTypeSets, QueryError> {
        match self.ask(Request::SelectorSets(name.to_owned()))? {
            Answer::SelectorSets(answer) => Ok(*answer),
            _ => unreachable!("each request has its own answer"),
        }
    }

    fn wildcard_columns(&self, name: &str) -> Result<Vec<String>, QueryError> {
        match self.ask(Request::WildcardColumns(name.to_owned()))? {
            Answer::WildcardColumns(answer) => Ok(answer),
            _ => unreachable!("each request has its own answer"),
        }
    }
}

/// `Namespaces.encodeUri(uri)`: `Text.escapeIllegalJcrChars`
/// (`jackrabbit-jcr-commons` 2.22.3) over UTF-16 units, upper-case hex: `%
/// / : [ ] * |`, tab, CR and LF always; `.` in a text shorter than three
/// units; a space first or last.
fn encode_uri(uri: &str) -> String {
    use std::fmt::Write as _;
    let length = uri.encode_utf16().count();
    let mut encoded = String::with_capacity(uri.len() * 2);
    let mut position = 0;
    for character in uri.chars() {
        let escape = "%/:[]*|\t\r\n".contains(character)
            || (character == '.' && length < 3)
            || (character == ' ' && (position == 0 || position + 1 == length));
        if escape {
            let _ = write!(encoded, "%{:02X}", u32::from(character));
        } else {
            encoded.push(character);
        }
        position += character.len_utf16();
    }
    encoded
}

// The `Query` setters `SQL2Parser.parse` calls (`QueryImpl`,
// `UnionQueryImpl`).

/// `q.setOrderings(orderings)`: a union keeps them and gives each side a
/// copy.
fn set_orderings(statement: &mut Statement, orderings: Option<&[Ordering]>) {
    match statement {
        Statement::Query(query) => {
            query.orderings = orderings.map(<[_]>::to_vec).unwrap_or_default();
        }
        Statement::Union(union) => {
            set_orderings(&mut union.left, orderings);
            set_orderings(&mut union.right, orderings);
            if let Some(orderings) = orderings {
                union.orderings = orderings.to_vec();
            }
        }
    }
}

/// `q.setMeasure(measure)`: a union passes it on.
fn set_measure(statement: &mut Statement, measure: bool) {
    match statement {
        Statement::Query(query) => query.measure = measure,
        Statement::Union(union) => {
            set_measure(&mut union.left, measure);
            set_measure(&mut union.right, measure);
            union.measure = measure;
        }
    }
}

/// `q.setQueryOptions(options)`: a union passes them on.
fn set_options(statement: &mut Statement, options: &QueryOptions) {
    match statement {
        Statement::Query(query) => query.options = options.clone(),
        Statement::Union(union) => {
            set_options(&mut union.left, options);
            set_options(&mut union.right, options);
        }
    }
}

/// `q.setLimit(limit)`: a union also limits each side to
/// `saturatedAdd(limit, offset)` (`applyLimitOffset`).
pub(crate) fn set_limit(statement: &mut Statement, limit: i64) {
    match statement {
        Statement::Query(query) => query.limit = Some(limit),
        Statement::Union(union) => {
            union.limit = Some(limit);
            apply_limit_offset(union);
        }
    }
}

/// `q.setOffset(offset)`: a union limits each side as `setLimit` does.
pub(crate) fn set_offset(statement: &mut Statement, offset: i64) {
    match statement {
        Statement::Query(query) => query.offset = Some(offset),
        Statement::Union(union) => {
            union.offset = Some(offset);
            apply_limit_offset(union);
        }
    }
}

/// `UnionQueryImpl.applyLimitOffset()`.
fn apply_limit_offset(union: &mut Union) {
    let limit = union
        .limit
        .unwrap_or(i64::MAX)
        .saturating_add(union.offset.unwrap_or(0));
    set_limit(&mut union.left, limit);
    set_limit(&mut union.right, limit);
}

#[cfg(test)]
mod tests;
