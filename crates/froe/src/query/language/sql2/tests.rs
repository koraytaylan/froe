//! The parser against Oak's own: the known-answer vectors Oak 1.90.0's
//! `SQL2Parser` produced in the pinned image
//! (`tests/fixtures/query/sql2-parse-vectors.txt`, every statement of
//! `sql2.txt` among them), the error vectors of `sql2.txt` itself, and the
//! bounds of QL §13.5.

use super::parser::{
    CHAIN_DEPTH_LIMIT, FUNCTION, MAX_RESOLVED_COLUMNS, NEGATION_RUN, NESTING, NOT_DEPTH_LIMIT,
    PARENS, SQL1_PARENS, STACK_DEPTH, UNION_LIMIT,
};
use super::*;
use crate::content::property::PropertyType;
use crate::query::model::ast::{Constraint, Query, Traversal};
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::fixture::{Node, write, writer};
use crate::writer::memory_segments::MemorySegments;

/// Oak's vectors.
const VECTORS: &str = include_str!("../../../../tests/fixtures/query/sql2-parse-vectors.txt");

/// Oak's `sql2.txt` (`oak-core` test resources, 1.90.0).
const SQL2_TXT: &str = include_str!("../../../../tests/fixtures/query/sql2.txt");

/// The oracle's node types: name, mixin, named single-valued properties
/// (`Sql2ParseVectors.java` `TYPES`).
const TYPES: [(&str, bool, &[&str]); 7] = [
    ("nt:base", false, &["jcr:primaryType"]),
    ("nt:unstructured", false, &["jcr:primaryType"]),
    (
        "nt:file",
        false,
        &["jcr:primaryType", "jcr:created", "jcr:createdBy"],
    ),
    (
        "nt:folder",
        false,
        &["jcr:primaryType", "jcr:created", "jcr:createdBy"],
    ),
    ("mix:referenceable", true, &["jcr:uuid"]),
    (
        "nt:resource",
        false,
        &[
            "jcr:primaryType",
            "jcr:data",
            "jcr:encoding",
            "jcr:mimeType",
            "jcr:lastModified",
            "jcr:lastModifiedBy",
        ],
    ),
    ("test:empty", false, &[]),
];

/// The oracle's namespaces: prefix and URI (`NAMESPACES`).
const NAMESPACES: [(&str, &str); 4] = [
    ("jcr", "http://www.jcp.org/jcr/1.0"),
    ("nt", "http://www.jcp.org/jcr/nt/1.0"),
    ("mix", "http://www.jcp.org/jcr/mix/1.0"),
    ("test", "http://example.org/test"),
];

/// A repository with the oracle's types and namespaces.
fn store() -> (MemorySegments, RecordIdentifier) {
    let mut types = Node::typed("rep:NodeTypes");
    for (name, mixin, properties) in TYPES {
        types = types.child(
            name,
            Node::typed("rep:NodeType")
                .prop("jcr:nodeTypeName", PropertyType::Name, name)
                .boolean("jcr:isMixin", mixin)
                .names("rep:namedSingleValuedProperties", properties),
        );
    }
    let mut data = Node::typed("rep:Unstructured");
    for (prefix, uri) in NAMESPACES {
        data = data.string(&encode_uri(uri), prefix);
    }
    let root = Node::typed("rep:root").child(
        "jcr:system",
        Node::typed("rep:system")
            .child("jcr:nodeTypes", types)
            .child(
                "rep:namespaces",
                Node::typed("rep:Unstructured").child("rep:nsdata", data),
            ),
    );
    let mut writer = writer();
    let head = write(&mut writer, &root);
    (writer.finish().unwrap(), head)
}

/// Parses `statement` in `mode` (`sql2`, `nolit`, `xpath`, `sql1` or
/// `sql1nolit`).
pub(super) fn parse_in(mode: &str, statement: &[u16]) -> Result<Statement, QueryError> {
    let (dialect, allow_literals) = match mode {
        "sql2" => (Dialect::Sql2, true),
        "nolit" => (Dialect::Sql2, false),
        "xpath" => (Dialect::XPath, true),
        "sql1" => (Dialect::Sql1, true),
        "sql1nolit" => (Dialect::Sql1, false),
        _ => panic!("unknown mode {mode}"),
    };
    let (segments, head) = store();
    let root = NodeState::new(&segments, head);
    let options = ParseOptions {
        dialect,
        allow_literals,
    };
    parse(statement, options, &root)
}

/// A SQL-2 statement's parse.
fn sql2(statement: &str) -> Result<Statement, QueryError> {
    parse_in("sql2", &statement.encode_utf16().collect::<Vec<_>>())
}

/// `Throwable.toString()` of an error Oak raises; a refusal fails.
pub(super) fn exception_text(error: &QueryError) -> String {
    assert!(error.refusal.is_none(), "refused: {error}");
    format!("{}: {}", error.java_class, error.message.lossy())
}

/// The generator's escapes undone, as UTF-16.
fn unescape(text: &str) -> Vec<u16> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut out = Vec::with_capacity(units.len());
    let mut at = 0;
    while at < units.len() {
        let unit = units[at];
        at += 1;
        if unit != u16::from(b'\\') {
            out.push(unit);
            continue;
        }
        let next = units[at];
        at += 1;
        match u8::try_from(next).unwrap_or(0) {
            b'n' => out.push(u16::from(b'\n')),
            b't' => out.push(u16::from(b'\t')),
            b'r' => out.push(u16::from(b'\r')),
            b'u' => {
                let hex = String::from_utf16(&units[at..at + 4]).unwrap();
                out.push(u16::from_str_radix(&hex, 16).unwrap());
                at += 4;
            }
            _ => out.push(next),
        }
    }
    out
}

/// The flags `Sql2ParseVectors.describe` prints.
pub(super) fn describe(statement: &Statement, input: &str) -> String {
    let optional = |value: Option<i64>| value.map_or_else(|| "-".to_owned(), |v| v.to_string());
    match statement {
        Statement::Union(union) => format!(
            "union(all={} explain={} measure={} internal={} limit={} offset={} ordered={} {} {})",
            union.all,
            union.explain,
            union.measure,
            union.internal,
            optional(union.limit),
            optional(union.offset),
            !union.orderings.is_empty(),
            describe(&union.left, input),
            describe(&union.right, input),
        ),
        Statement::Query(query) => describe_query(query, input),
    }
}

/// [`describe`] of one query.
fn describe_query(query: &Query, input: &str) -> String {
    let optional = |value: Option<i64>| value.map_or_else(|| "-".to_owned(), |v| v.to_string());
    let options = &query.options;
    let traversal = match options.traversal {
        Traversal::Ok => "OK",
        Traversal::Warn => "WARN",
        Traversal::Fail => "FAIL",
        Traversal::Default => "DEFAULT",
    };
    format!(
        "query(distinct={} explain={} measure={} internal={} limit={} offset={} traversal={traversal} \
         index-name={} index-tag={} prefetches={} prefetch=[{}] same-statement={})",
        query.distinct,
        query.explain,
        query.measure,
        query.internal,
        optional(query.limit),
        optional(query.offset),
        options.index_name.as_deref().unwrap_or("null"),
        options.index_tag.as_deref().unwrap_or("null"),
        optional(options.prefetch_count.map(i64::from)),
        options.prefetch.join(", "),
        query.statement == input,
    )
}

/// One vector: mode, statement, Oak's text and flags.
pub(super) struct Vector {
    pub(super) mode: String,
    pub(super) statement: Vec<u16>,
    pub(super) outcome: String,
    pub(super) flags: Option<String>,
}

/// The records of the vector fixture.
fn vectors() -> Vec<Vector> {
    records(VECTORS)
}

/// The records of a vector fixture (`Sql2ParseVectors.java`'s output).
pub(super) fn records(text: &str) -> Vec<Vector> {
    let mut vectors: Vec<Vector> = Vec::new();
    for line in text.lines() {
        if let Some(outcome) = line.strip_prefix("=> ") {
            let last = vectors.last_mut().expect("a statement first");
            last.outcome = String::from_utf16_lossy(&unescape(outcome));
        } else if let Some(flags) = line.strip_prefix("== ") {
            let last = vectors.last_mut().expect("a statement first");
            last.flags = Some(String::from_utf16_lossy(&unescape(flags)));
        } else if let Some((mode, statement)) = line.split_once(' ').or(Some((line, "")))
            && ["sql2", "nolit", "xpath", "sql1", "sql1nolit"].contains(&mode)
        {
            vectors.push(Vector {
                mode: mode.to_owned(),
                statement: unescape(statement),
                outcome: String::new(),
                flags: None,
            });
        } else if !line.is_empty() && !line.starts_with('#') {
            panic!("unexpected line {line}");
        }
    }
    vectors
}

/// Every vector: Oak's statement text and flags, or Oak's exception text.
/// Lone surrogates, which froe's model `String`s cannot hold, compare as
/// U+FFFD on both sides.
#[test]
fn every_oak_vector_parses_to_oak_s_text() {
    let vectors = vectors();
    assert!(vectors.len() > 500, "{} vectors", vectors.len());
    let mut failures = Vec::new();
    for vector in &vectors {
        let input = String::from_utf16_lossy(&vector.statement);
        let (outcome, flags) = match parse_in(&vector.mode, &vector.statement) {
            Ok(statement) => (statement.to_string(), Some(describe(&statement, &input))),
            Err(error) if error.refusal.is_some() => (format!("refused: {error}"), None),
            Err(error) => (exception_text(&error), None),
        };
        if outcome != vector.outcome || flags != vector.flags {
            failures.push(format!(
                "{} {input:?}\n  oak:  {}\n  froe: {outcome}\n  oak:  {:?}\n  froe: {flags:?}",
                vector.mode, vector.outcome, vector.flags
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} vectors differ:\n{}",
        failures.len(),
        vectors.len(),
        failures
            .iter()
            .take(25)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// `sql2.txt`'s statements, read as Oak's `ContinueLineReader` reads them
/// (a line starting with a space continues the previous one), each with
/// the lines that follow it up to an empty line.
fn sql2_txt() -> Vec<(String, Vec<String>)> {
    let mut lines: Vec<String> = Vec::new();
    for line in SQL2_TXT.lines() {
        match lines.last_mut() {
            Some(last) if line.starts_with(' ') => {
                *last = format!("{}\n{line}", last.trim()).trim().to_owned();
            }
            _ => lines.push(line.to_owned()),
        }
    }
    let mut statements: Vec<(String, Vec<String>)> = Vec::new();
    let mut current: Option<(String, Vec<String>)> = None;
    for line in lines {
        if line.is_empty() {
            statements.extend(current.take());
        } else if let Some((_, expected)) = &mut current {
            expected.push(line);
        } else if line.starts_with("select") || line.starts_with("xpath") {
            current = Some((line, Vec::new()));
        }
    }
    statements.extend(current);
    statements
}

/// Every statement of `sql2.txt` is a vector above, and its two parse
/// errors are Oak's texts here too. Its other expectations are rows and
/// init errors (`Two selectors with the same name`), which the engine
/// tasks check; its one `xpath` line converts and parses.
#[test]
fn every_sql2_txt_statement_is_an_oak_vector() {
    let statements = sql2_txt();
    let selects: Vec<&(String, Vec<String>)> = statements
        .iter()
        .filter(|(statement, _)| statement.starts_with("select"))
        .collect();
    assert_eq!(selects.len(), 64);
    let vectors = vectors();
    let mut errors = 0;
    for (statement, expected) in &selects {
        let units: Vec<u16> = statement.encode_utf16().collect();
        assert!(
            vectors
                .iter()
                .any(|vector| vector.mode == "sql2" && vector.statement == units),
            "{statement} is not a vector"
        );
        let Some(first) = expected.first() else {
            continue;
        };
        if first.starts_with("java.text.ParseException: Query: ") {
            errors += 1;
            let error = sql2(statement).expect_err(statement);
            assert_eq!(&exception_text(&error), first);
        } else if first.starts_with("java.text.ParseException: ") {
            // `QueryEngineImpl` step 5's init error, past the parse.
            assert!(first.ends_with("Two selectors with the same name: p"));
            sql2(statement).expect("parses; init rejects it");
        }
    }
    assert_eq!(errors, 2);
    let xpaths: Vec<&(String, Vec<String>)> = statements
        .iter()
        .filter(|(statement, _)| statement.starts_with("xpath"))
        .collect();
    assert_eq!(xpaths.len(), 1);
    let xpath = xpaths[0].0.strip_prefix("xpath ").unwrap();
    let converted = crate::query::language::xpath::convert(xpath, &Settings::IMAGE).unwrap();
    // Its conversion is a vector of its own, checked above.
    assert!(
        vectors
            .iter()
            .any(|vector| vector.mode == "xpath" && vector.statement == converted),
        "xpath {} is not a vector",
        String::from_utf16_lossy(&converted)
    );
}

/// Asserts `statement` is refused as `R-query-stack-depth`.
fn assert_too_deep(statement: &str) {
    let error = sql2(statement).expect_err("refused");
    assert_eq!(error.refusal, Some(STACK_DEPTH), "{error}");
}

#[test]
fn deep_nesting_is_refused_by_name() {
    // Each construct nests to its own bound, measured in the image alone
    // (QL §13.5), and no further.
    let check = || {
        let nested = |depth: usize| {
            format!(
                "select * from [nt:base] where {}[x] = 1{}",
                "(".repeat(depth),
                ")".repeat(depth)
            )
        };
        let limit = NESTING.bound(PARENS);
        sql2(&nested(limit)).unwrap();
        assert_too_deep(&nested(limit + 1));
        let sql1 = |depth: usize| {
            let statement = format!(
                "select * from nt:base where {}x = 1{}",
                "(".repeat(depth),
                ")".repeat(depth)
            );
            parse_in("sql1", &statement.encode_utf16().collect::<Vec<_>>())
        };
        let limit = NESTING.bound(SQL1_PARENS);
        sql1(limit).unwrap();
        let error = sql1(limit + 1).expect_err("refused");
        assert_eq!(error.refusal, Some(STACK_DEPTH), "{error}");
        let not = |depth: usize| {
            format!(
                "select * from [nt:base] where {}[x] = 1",
                "not ".repeat(depth)
            )
        };
        assert_eq!(NESTING.bound(NEGATION_RUN), NOT_DEPTH_LIMIT);
        sql2(&not(NOT_DEPTH_LIMIT)).unwrap();
        assert_too_deep(&not(NOT_DEPTH_LIMIT + 1));
        let limit = NESTING.bound(FUNCTION);
        let lower = |depth: usize| {
            format!(
                "select * from [nt:base] where {}name(){} = 'a'",
                "lower(".repeat(depth - 1),
                ")".repeat(depth - 1)
            )
        };
        sql2(&lower(limit)).unwrap();
        assert_too_deep(&lower(limit + 1));
        let cast = |depth: usize| {
            format!(
                "select * from [nt:base] where [x] = {}'1'{}",
                "cast(".repeat(depth),
                " as long)".repeat(depth)
            )
        };
        sql2(&cast(limit)).unwrap();
        assert_too_deep(&cast(limit + 1));
        // A mixed nesting shares the stack: half the parentheses and half
        // the functions fill it.
        let mixed = |parens: usize, functions: usize| {
            format!(
                "select * from [nt:base] where {}{}name(){} = 'a'{}",
                "(".repeat(parens),
                "lower(".repeat(functions),
                ")".repeat(functions),
                ")".repeat(parens)
            )
        };
        let (parens, functions) = (NESTING.bound(PARENS) / 2, NESTING.bound(FUNCTION) / 2);
        sql2(&mixed(parens, functions - 1)).unwrap();
        assert_too_deep(&mixed(parens, functions + 1));
    };
    // The deep `NOT` tree is dropped by recursion: a thread with room.
    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(check)
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn union_chains_are_bounded() {
    let chain = |selects: usize| vec!["select * from [nt:base]"; selects].join(" union ");
    let parsed = sql2(&chain(UNION_LIMIT + 1)).unwrap();
    let mut unions = 0;
    let mut statement = &parsed;
    while let Statement::Union(union) = statement {
        unions += 1;
        assert!(matches!(union.right, Statement::Query(_)));
        statement = &union.left;
    }
    assert_eq!(unions, UNION_LIMIT);
    let refused = sql2(&chain(UNION_LIMIT + 2)).unwrap_err();
    assert_eq!(refused.refusal, Some(STACK_DEPTH));
    // The statement is still read to its end: a syntax error wins.
    let broken = sql2(&format!("{} x", chain(UNION_LIMIT + 2))).unwrap_err();
    assert_eq!(broken.java_class, PARSE_EXCEPTION);
}

/// Oak answered a 4000-term `OR` chain (QL §13.5); froe builds Oak's
/// left-deep binary tree for it and refuses longer ones.
#[test]
fn long_and_or_chains_are_answered_to_the_measured_length() {
    let chain = |terms: usize, operator: &str| {
        let terms: Vec<String> = (0..terms).map(|i| format!("[p{i}] = 1")).collect();
        format!("select * from [nt:base] where {}", terms.join(operator))
    };
    let check = move || {
        for operator in [" or ", " and "] {
            let parsed = sql2(&chain(CHAIN_DEPTH_LIMIT + 1, operator)).unwrap();
            let Statement::Query(query) = &parsed else {
                panic!("a query");
            };
            let mut depth = 0;
            let mut constraint = query.constraint.as_ref().unwrap();
            while let Constraint::Or(children) | Constraint::And(children) = constraint {
                assert_eq!(children.len(), 2);
                assert!(matches!(children[1], Constraint::Comparison { .. }));
                depth += 1;
                constraint = &children[0];
            }
            assert_eq!(depth, CHAIN_DEPTH_LIMIT);
            let refused = sql2(&chain(CHAIN_DEPTH_LIMIT + 2, operator)).unwrap_err();
            assert_eq!(refused.refusal, Some(STACK_DEPTH));
        }
        // A join chain is bounded the same way, in joins.
        let joins = |count: usize| {
            let mut statement = "select * from [nt:base] as s0".to_owned();
            for i in 1..=count {
                use std::fmt::Write as _;
                write!(
                    statement,
                    " inner join [nt:base] as s{i} on issamenode(s{}, s{i})",
                    i - 1
                )
                .expect("a String takes the text");
            }
            statement
        };
        sql2(&joins(CHAIN_DEPTH_LIMIT)).unwrap();
        let refused = sql2(&joins(CHAIN_DEPTH_LIMIT + 1)).unwrap_err();
        assert_eq!(refused.refusal, Some(STACK_DEPTH));
        let parsed =
            sql2("select * from [nt:base] where [a] = 1 or [b] = 2 and [c] = 3 or [d] = 4")
                .unwrap();
        assert_eq!(
            parsed.to_string(),
            "select [nt:base].[jcr:primaryType] as [nt:base.jcr:primaryType] from [nt:base] as [nt:base] \
             where (([nt:base].[a] = 1) or (([nt:base].[b] = 2) and ([nt:base].[c] = 3))) or ([nt:base].[d] = 4)"
        );
    };
    // The deep tree is dropped by recursion: a thread with room for it.
    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(check)
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn a_32000_item_in_list_parses() {
    let values: Vec<String> = (0..32_000).map(|i| i.to_string()).collect();
    let parsed = sql2(&format!(
        "select * from [nt:base] where [x] in({})",
        values.join(", ")
    ))
    .unwrap();
    let Statement::Query(query) = parsed else {
        panic!("a query");
    };
    let Some(Constraint::In { operand2, .. }) = query.constraint else {
        panic!("an in list");
    };
    assert_eq!(operand2.len(), 32_000);
}

/// The `XPath` converter's output at its own bounds parses within the
/// SQL-2 bounds.
#[test]
fn xpath_output_at_its_bounds_parses() {
    use crate::query::language::xpath::limits as x;
    let converted = |xpath: &str| crate::query::language::xpath::convert(xpath, &Settings::IMAGE);
    let values: Vec<String> = (0..32_000).map(|i| format!("@x = {i}")).collect();
    let (parens, not, functions) = (
        x::NESTING.bound(x::PARENS),
        x::NESTING.bound(x::NOT),
        x::NESTING.bound(x::FUNCTION),
    );
    let terms = |count: usize, separator: &str| {
        (0..count)
            .map(|i| format!("@p{i}"))
            .collect::<Vec<_>>()
            .join(separator)
    };
    let shapes = [
        format!("//*[{}@a{}]", "(".repeat(parens), ")".repeat(parens)),
        format!("//*[{}@a{}]", "not(".repeat(not), ")".repeat(not)),
        format!(
            "//*[{}@a{} = 'x']",
            "fn:lower-case(".repeat(functions - 1),
            ")".repeat(functions - 1)
        ),
        format!("//*[{}]", values.join(" or ")),
        format!("//*[{}]", terms(x::CONDITION_DEPTH_LIMIT + 1, " and ")),
        format!("//*[{}]", terms(x::CONDITION_DEPTH_LIMIT + 1, " or ")),
        format!(
            "/jcr:root/({})",
            (0..x::UNION_STATEMENTS_LIMIT)
                .map(|i| format!("a{i}"))
                .collect::<Vec<_>>()
                .join("|")
        ),
    ];
    for xpath in &shapes {
        let sql = converted(xpath).unwrap_or_else(|error| panic!("{xpath:.80}…: {error}"));
        if let Err(error) = parse_in("xpath", &sql) {
            panic!("{:.120}…: {error}", String::from_utf16_lossy(&sql));
        }
    }
}

#[test]
fn the_query_length_is_checked_first() {
    let settings = Settings {
        query_length_error_limit: 10,
        ..Settings::IMAGE
    };
    check_query_length(&[0; 10], &settings).unwrap();
    let error = check_query_length(&[0; 11], &settings).unwrap_err();
    assert_eq!(
        exception_text(&error),
        "java.text.ParseException: Query length 11 is larger than max supported query length: 10"
    );
}

struct CountingLookup<'a, 'provider> {
    inner: StoreLookup<'a, 'provider>,
    wildcard_calls: std::cell::RefCell<std::collections::HashMap<String, usize>>,
}

impl<'a, 'provider> CountingLookup<'a, 'provider> {
    fn new(root: &'a NodeState<'provider>) -> Self {
        Self {
            inner: StoreLookup {
                root,
                registry: TypeRegistry::new(root).expect("type registry"),
            },
            wildcard_calls: std::cell::RefCell::new(std::collections::HashMap::new()),
        }
    }

    fn wildcard_count(&self, node_type: &str) -> usize {
        self.wildcard_calls
            .borrow()
            .get(node_type)
            .copied()
            .unwrap_or(0)
    }

    fn total_wildcard_calls(&self) -> usize {
        self.wildcard_calls.borrow().values().sum()
    }
}

impl TypeLookup for CountingLookup<'_, '_> {
    fn oak_name(&self, name: &str) -> Result<Option<String>, QueryError> {
        self.inner.oak_name(name)
    }

    fn exists(&self, name: &str) -> Result<bool, QueryError> {
        self.inner.exists(name)
    }

    fn selector_sets(&self, name: &str) -> Result<SelectorTypeSets, QueryError> {
        self.inner.selector_sets(name)
    }

    fn wildcard_columns(&self, name: &str) -> Result<Vec<String>, QueryError> {
        *self
            .wildcard_calls
            .borrow_mut()
            .entry(name.to_owned())
            .or_insert(0) += 1;
        self.inner.wildcard_columns(name)
    }
}

fn parse_with_counting(statement: &str, lookup: &CountingLookup<'_, '_>) -> Result<Statement, QueryError> {
    let units: Vec<u16> = statement.encode_utf16().collect();
    parse_with(
        &units,
        ParseOptions {
            dialect: Dialect::Sql2,
            allow_literals: true,
        },
        lookup,
        NESTING,
    )
}

#[test]
fn wildcard_columns_are_cached_per_node_type_across_wildcards_and_unions() {
    let (segments, head) = store();
    let root = NodeState::new(&segments, head);
    let lookup = CountingLookup::new(&root);

    let statement = "select [a], *, *, [nt:base].* from [nt:base] \
                     union select f.[b], *, * from [nt:file] as f \
                     union select * from [nt:base] as b2";
    let parsed = parse_with_counting(statement, &lookup).expect("parses");
    assert_eq!(lookup.wildcard_count("nt:base"), 1);
    assert_eq!(lookup.wildcard_count("nt:file"), 1);
    assert_eq!(lookup.total_wildcard_calls(), 2);

    // Output matches the uncached IPC parse.
    let uncached = sql2(statement).expect("parses");
    assert_eq!(parsed.to_string(), uncached.to_string());
}

#[test]
fn excessive_columns_are_refused_with_r_query_heap() {
    let (segments, head) = store();
    let root = NodeState::new(&segments, head);

    // Raw column list limit in `parse_columns`.
    let at_limit_raw = format!(
        "select {} from [nt:base]",
        (0..MAX_RESOLVED_COLUMNS)
            .map(|i| format!("[c{i}]"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    sql2(&at_limit_raw).expect("4096 raw columns allowed");

    let over_limit_raw = format!(
        "select {} from [nt:base]",
        (0..=MAX_RESOLVED_COLUMNS)
            .map(|i| format!("[c{i}]"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let err = sql2(&over_limit_raw).expect_err("4097 raw columns refused");
    assert_eq!(err.refusal, Some("R-query-heap"), "{err}");

    // Repeated wildcards exceeding `MAX_RESOLVED_COLUMNS` in `resolve_columns`:
    // `nt:file` has 3 wildcard columns, so `a` + 1365 * `*` = 4096 (ok),
    // `a` + 1366 * `*` = 4099 (refused) with only 1 `wildcard_columns` lookup.
    let lookup = CountingLookup::new(&root);
    let ok_wildcards = format!(
        "select [a], {} from [nt:file]",
        vec!["*"; 1365].join(", ")
    );
    let Statement::Query(query) = parse_with_counting(&ok_wildcards, &lookup).expect("4096 cols")
    else {
        panic!("expected query");
    };
    assert_eq!(query.columns.len(), MAX_RESOLVED_COLUMNS);
    assert_eq!(lookup.wildcard_count("nt:file"), 1);

    let lookup = CountingLookup::new(&root);
    let over_wildcards = format!(
        "select [a], {} from [nt:file]",
        vec!["*"; 1366].join(", ")
    );
    let err = parse_with_counting(&over_wildcards, &lookup).expect_err("4099 cols refused");
    assert_eq!(err.refusal, Some("R-query-heap"), "{err}");
    assert_eq!(lookup.wildcard_count("nt:file"), 1);
}

#[test]
fn deep_join_chain_with_wildcard_refuses_stack_depth_without_wildcard_lookups() {
    let check = || {
        let mut statement = "select * from [nt:file] as s0".to_owned();
        for i in 1..=(CHAIN_DEPTH_LIMIT + 1) {
            use std::fmt::Write as _;
            write!(
                statement,
                " inner join [nt:file] as s{i} on issamenode(s{}, s{i})",
                i - 1
            )
            .expect("write");
        }

        let (segments, head) = store();
        let root = NodeState::new(&segments, head);
        let lookup = CountingLookup::new(&root);
        let err = parse_with_counting(&statement, &lookup).expect_err("refused");
        assert_eq!(err.refusal, Some(STACK_DEPTH), "{err}");
        assert_eq!(lookup.total_wildcard_calls(), 0);

        // Full IPC `parse()` also refuses with `R-query-stack-depth` (not `R-query-heap`).
        let ipc_err = sql2(&statement).expect_err("refused");
        assert_eq!(ipc_err.refusal, Some(STACK_DEPTH), "{ipc_err}");

        // Syntax error later in the statement still wins before `STACK_DEPTH`.
        let syntax_err = sql2(&format!("{statement} x")).expect_err("syntax error");
        assert_eq!(syntax_err.java_class, PARSE_EXCEPTION, "{syntax_err}");
    };
    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(check)
        .unwrap()
        .join()
        .unwrap();
}
