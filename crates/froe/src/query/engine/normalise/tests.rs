//! Normalisation against Oak's: the known-answer vectors Oak 1.90.0
//! produced in the pinned image (`tests/fixtures/query/
//! sql2-normalise-vectors.txt`, generator `Sql2NormaliseVectors.java`),
//! `SQL2OptimiseQueryTest`'s expectations, the statement column of
//! `sql2_explain.txt`, and the long chains of QL §13.5.

use std::fmt::Write as _;

use super::union_conversion::MEMBER_LIMIT;
use super::*;
use crate::content::NodeState;
use crate::content::property::PropertyType;
use crate::hashing::utf16_string_hash;
use crate::query::language::sql2::{Dialect, ParseOptions, parse};
use crate::query::model::ast::work;
use crate::query::model::settings::Settings;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::fixture::{Node, write, writer};
use crate::writer::memory_segments::MemorySegments;

/// The vectors.
const VECTORS: &str = include_str!("../../../../tests/fixtures/query/sql2-normalise-vectors.txt");

/// Oak's `sql2_explain.txt` (`oak-core` test resources, 1.90.0).
const SQL2_EXPLAIN: &str = include_str!("../../../../tests/fixtures/query/sql2_explain.txt");

/// The oracle's node types (`Sql2ParseVectors.java` `TYPES`): name,
/// mixin, named single-valued properties.
const TYPES: [(&str, bool, &[&str]); 6] = [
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
    ("test:empty", false, &[]),
];

/// The oracle's namespaces, prefix and URI (`NAMESPACES`).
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
        // `Namespaces.encodeUri` of these URIs.
        let encoded = uri
            .replace('%', "%25")
            .replace(':', "%3A")
            .replace('/', "%2F");
        data = data.string(&encoded, prefix);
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

/// The parsed, un-initialised statement.
fn sql2(statement: &str) -> Result<Statement, QueryError> {
    let (segments, head) = store();
    let root = NodeState::new(&segments, head);
    let options = ParseOptions {
        dialect: Dialect::Sql2,
        allow_literals: true,
    };
    let units: Vec<u16> = statement.encode_utf16().collect();
    parse(&units, options, &root)
}

/// The parsed query of a statement without `UNION`.
fn query(statement: &str) -> Query {
    match sql2(statement).expect(statement) {
        Statement::Query(query) => query,
        Statement::Union(_) => panic!("a union: {statement}"),
    }
}

/// `getOakPath` over the oracle's namespaces and `t` = `urn:t`:
/// `{uri}local` mapped to its prefix, every other name itself.
struct Names;

impl OakNames for Names {
    fn oak_path(&self, path: &JavaText) -> Result<JavaText, QueryError> {
        match path.as_str() {
            Some(text) => Names::oak_path_str(text).map(JavaText::from),
            None => Ok(path.clone()),
        }
    }
}

impl Names {
    fn oak_path_str(path: &str) -> Result<String, QueryError> {
        let invalid =
            |message: &str| QueryError::new(ILLEGAL_ARGUMENT, format!("{message}: {path}"));
        let Some(rest) = path.strip_prefix('{') else {
            return Ok(path.to_owned());
        };
        let (uri, local) = rest
            .split_once('}')
            .ok_or_else(|| invalid("Invalid path"))?;
        NAMESPACES
            .iter()
            .chain(&[("t", "urn:t")])
            .find(|(_, known)| *known == uri)
            .map(|(prefix, _)| format!("{prefix}:{local}"))
            .ok_or_else(|| invalid("Invalid path or namespace prefix"))
    }
}

/// `Throwable.toString()` of an exception Oak raises; a refusal fails.
fn exception_text(error: &QueryError) -> String {
    assert!(error.refusal.is_none(), "refused: {error}");
    format!("{}: {}", error.java_class, error.message.lossy())
}

/// The generator's escapes undone.
fn unescape(text: &str) -> String {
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
    String::from_utf16(&out).unwrap()
}

/// The queries of a union tree, left to right.
fn members(statement: &Statement) -> Vec<&Query> {
    let mut found = Vec::new();
    let mut pending = vec![statement];
    while let Some(next) = pending.pop() {
        match next {
            Statement::Query(query) => found.push(query),
            Statement::Union(union) => {
                pending.push(&union.right);
                pending.push(&union.left);
            }
        }
    }
    found
}

/// `String.valueOf(list)`.
fn list_text(items: &[String]) -> String {
    format!("[{}]", items.join(", "))
}

/// A text as the generator prints it: past 1000 UTF-16 units, `~`, its
/// length and its `hashCode()`.
fn summary(text: String) -> String {
    let length = text.encode_utf16().count();
    if length > 1000 {
        format!("~{length} {}", utf16_string_hash(&text))
    } else {
        text
    }
}

/// What froe gives for one vector statement, in the generator's lines.
fn lines_for(statement: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let parsed = match sql2(statement) {
        Ok(parsed) => parsed,
        Err(error) => {
            lines.push(format!("=> {}", summary(exception_text(&error))));
            return lines;
        }
    };
    let mut alternative_statement = None;
    match &parsed {
        Statement::Query(query) => match alternative(query, &Settings::IMAGE) {
            Ok(None) => lines.push("alt same".to_owned()),
            Ok(Some(union)) => {
                lines.push(format!("alt {}", summary(union.to_string())));
                let members = members(&union);
                if members.len() > 32 {
                    let statements: Vec<&str> = members
                        .iter()
                        .map(|member| member.statement.as_str().expect("no lone surrogate"))
                        .collect();
                    let hash = utf16_string_hash(&statements.join("\n"));
                    lines.push(format!("members {} {hash}", members.len()));
                } else {
                    for member in members {
                        lines.push(format!(
                            "member {}",
                            summary(member.statement.lossy().to_owned())
                        ));
                    }
                }
                alternative_statement = Some(union);
            }
            Err(error) => lines.push(format!("alt! {}", summary(exception_text(&error)))),
        },
        Statement::Union(_) => lines.push("alt same".to_owned()),
    }
    let mut original = parsed;
    match init(&mut original) {
        Ok(done) => {
            lines.push(format!("init {}", summary(original.to_string())));
            let binds = match done.as_slice() {
                [one] => one.bind_variable_names.clone(),
                _ => panic!("a union's binds"),
            };
            lines.push(format!("binds {}", summary(list_text(&binds))));
        }
        Err(error) => lines.push(format!("init! {}", summary(exception_text(&error)))),
    }
    if let Some(mut union) = alternative_statement {
        match init(&mut union) {
            Ok(_) => lines.push(format!("alt-init {}", summary(union.to_string()))),
            Err(error) => lines.push(format!("alt-init! {}", summary(exception_text(&error)))),
        }
    }
    lines
}

/// The vectors: each statement and Oak's lines for it.
fn vectors() -> Vec<(String, Vec<String>)> {
    let mut records = Vec::new();
    let mut current: Option<(String, Vec<String>)> = None;
    for line in VECTORS.lines() {
        if let Some(statement) = line.strip_prefix("sql2 ") {
            records.extend(current.take());
            current = Some((unescape(statement), Vec::new()));
        } else if line.is_empty() || line.starts_with('#') {
            records.extend(current.take());
        } else if let Some((_, lines)) = &mut current {
            lines.push(unescape(line));
        }
    }
    records.extend(current);
    records
}

/// Every vector: the alternative, its members' statements, the
/// initialised (simplified) query and its bind variables, and the
/// initialised alternative, or Oak's exception at each step.
#[test]
fn every_vector_normalises_as_oak() {
    let vectors = vectors();
    assert!(vectors.len() > 500, "{} vectors", vectors.len());
    let mut failures = Vec::new();
    for (statement, expected) in &vectors {
        let actual = lines_for(statement);
        if &actual != expected {
            failures.push(format!(
                "{statement:?}\n  oak:  {expected:?}\n  froe: {actual:?}"
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} differ:\n{}",
        failures.len(),
        vectors.len(),
        failures
            .iter()
            .take(10)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// `SQL2OptimiseQueryTest.optimiseAndOrAnd`: the alternative's text with
/// the test's replacements.
#[test]
fn optimise_and_or_and() {
    let cases = [
        (
            "select * from [nt:unstructured] as [c] where isdescendantnode('/tmp') \
             and ([a]=1 or [b]=2) and ([c]=3 or [d]=4)",
            "(isdescendantnode(c, /tmp)) and (d = 4) and (b = 2), \
             (isdescendantnode(c, /tmp)) and (d = 4) and (a = 1), \
             (isdescendantnode(c, /tmp)) and (c = 3) and (b = 2), \
             (isdescendantnode(c, /tmp)) and (c = 3) and (a = 1)",
        ),
        (
            "select * from [nt:unstructured] as [c] where ([a]=1 or [b]=2) and ([x]=3 or [y]=4)",
            "(y = 4) and (b = 2), (y = 4) and (a = 1), (x = 3) and (b = 2), (x = 3) and (a = 1)",
        ),
        (
            "select * from [nt:unstructured] as [c] \
             where ([a]=1 or [b]=2 or ([c]=3 and [d]=4)) and ([x]=5 or [y]=6)",
            "(y = 6) and ((c = 3) and (d = 4)), (y = 6) and (b = 2), (y = 6) and (a = 1), \
             (x = 5) and ((c = 3) and (d = 4)), (x = 5) and (b = 2), (x = 5) and (a = 1)",
        ),
    ];
    for (statement, expected) in cases {
        let union = alternative(&query(statement), &Settings::IMAGE)
            .unwrap()
            .expect("an alternative");
        let optimised = union
            .to_string()
            .replace(['[', ']'], "")
            .replace("select c.jcr:primaryType as c.jcr:primaryType ", "")
            .replace("from nt:unstructured as c where ", "")
            .replace("c.", "")
            .replace(" union ", ", ");
        assert_eq!(optimised, expected, "{statement}");
    }
}

/// `SQL2OptimiseQueryTest.optimise`: each statement has an alternative,
/// and the first is a union.
#[test]
fn optimise_finds_alternatives() {
    for statement in [
        "SELECT * FROM [nt:unstructured] AS c WHERE (c.[p1]='a' OR c.[p2]='b') ",
        "SELECT * FROM [nt:unstructured] AS c WHERE (c.[p1]='a' OR c.[p2]='b') \
         AND ISDESCENDANTNODE(c, '/test') ",
        "SELECT * FROM [nt:unstructured] AS c WHERE (c.[p1]='a' OR c.[p2]='b' OR c.[p3]='c') \
         AND ISDESCENDANTNODE(c, '/test') ",
    ] {
        let union = alternative(&query(statement), &Settings::IMAGE).unwrap();
        assert!(matches!(union, Some(Statement::Union(_))), "{statement}");
    }
}

/// `SQL2OptimiseQueryTest.optimizeKeepsQueryOptions`.
#[test]
fn optimise_keeps_query_options() {
    let statement =
        "select * from [nt:unstructured] as [c] where [a]=1 or [b]=2 option(index tag x)";
    let union = alternative(&query(statement), &Settings::IMAGE)
        .unwrap()
        .expect("an alternative");
    let members = members(&union);
    assert_eq!(members.len(), 2);
    for member in members {
        assert_eq!(member.options.index_tag.as_deref(), Some("x"));
    }
}

/// `SQL2OptimiseQueryTest.limitUnionSize`: the alternative's text is
/// 60825 characters long.
#[test]
fn limit_union_size() {
    let mut statement = String::from(
        "SELECT * FROM [nt:base]\n\
         WHERE (CONTAINS(*, '1') AND ([jcr:uuid] LIKE '2' OR [jcr:uuid] LIKE '3'))\n  \
         AND ((CONTAINS(*, '4') AND ([jcr:uuid] LIKE '5' OR [jcr:uuid] LIKE '6'))\n",
    );
    for key in ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "e"] {
        let close = if key == "e" { ")" } else { "" };
        let _ = writeln!(
            statement,
            "       OR (CONTAINS(*, '{key}a') AND ([jcr:uuid] LIKE '{key}b' OR [jcr:uuid] LIKE '{key}c')){close}"
        );
    }
    statement.push_str(
        "  AND ((CONTAINS(*, '10') AND ([jcr:uuid] LIKE '11' OR [jcr:uuid] LIKE '12'))\n       \
         OR (CONTAINS(*, '13') AND ([jcr:uuid] LIKE '14' OR [jcr:uuid] LIKE '15')))",
    );
    let union = alternative(&query(&statement), &Settings::IMAGE)
        .unwrap()
        .expect("an alternative");
    assert_eq!(union.to_string().encode_utf16().count(), 60825);
}

/// `getStatement().replaceFirst("(?i)\\bexplain\\s+", "")`: the
/// `statement` column of `EXPLAIN` (QL §12.5).
fn explained(statement: &str) -> String {
    let lower = statement.to_ascii_lowercase();
    let mut from = 0;
    while let Some(found) = lower[from..].find("explain") {
        let at = from + found;
        let word_start = at == 0 || !is_word(lower.as_bytes()[at - 1]);
        let rest = &statement[at + "explain".len()..];
        let spaces = rest.len()
            - rest
                .trim_start_matches([' ', '\t', '\n', '\r', '\x0B', '\x0C'])
                .len();
        if word_start && spaces > 0 {
            return format!("{}{}", &statement[..at], &rest[spaces..]);
        }
        from = at + 1;
    }
    statement.to_owned()
}

/// `\w` in Java's default regex mode.
fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// Every `explain` statement of `sql2_explain.txt`: no alternative (none
/// holds an `OR`), so its `statement` column is its own text without
/// `explain`; and it initialises.
#[test]
fn sql2_explain_statement_columns() {
    let mut explains = 0;
    for line in SQL2_EXPLAIN.lines() {
        if !line.starts_with("explain ") {
            continue;
        }
        explains += 1;
        let mut statement = sql2(line).expect(line);
        let Statement::Query(parsed) = &statement else {
            panic!("a union: {line}");
        };
        assert!(parsed.explain, "{line}");
        assert!(
            alternative(parsed, &Settings::IMAGE).unwrap().is_none(),
            "{line}"
        );
        assert_eq!(
            explained(parsed.statement.lossy()),
            &line["explain ".len()..]
        );
        init(&mut statement).expect(line);
    }
    assert_eq!(explains, 13);
}

/// Runs `work` and fails when it takes more than `limit` operations
/// ([`work`]: constraints printed, hashed or compared). The count is
/// deterministic, so the bound holds whatever the host's load, and a
/// super-linear regression exceeds it by orders of magnitude. Each limit
/// is twice the count measured when it was set.
fn bounded<T>(limit: u64, work: impl FnOnce() -> T) -> T {
    work::take();
    let result = work();
    let operations = work::take();
    assert!(
        operations <= limit,
        "took {operations} operations, over {limit}"
    );
    result
}

/// The 3999-operator `OR` chain over distinct properties (the image
/// answered it, slowly: QL §13.5) gives a 4000-member alternative and
/// simplifies to one flat `OR`, without Oak's super-linear cost.
#[test]
fn the_longest_or_chain_converts_and_simplifies() {
    let terms: Vec<String> = (0..4000).map(|i| format!("[p{i}] = {i}")).collect();
    let statement = format!("select * from [nt:base] where {}", terms.join(" or "));
    let parsed = query(&statement);
    let union = bounded(24_000, || {
        alternative(&parsed, &Settings::IMAGE)
            .unwrap()
            .expect("an alternative")
    });
    let members = members(&union);
    assert_eq!(members.len(), MEMBER_LIMIT);
    let mut statements: Vec<&str> = members
        .iter()
        .map(|member| member.statement.as_str().expect("no lone surrogate"))
        .collect();
    statements.sort_unstable();
    statements.dedup();
    assert_eq!(statements.len(), 4000);
    let mut initialised = Statement::Query(parsed);
    bounded(32_000, || init(&mut initialised).unwrap());
    let Statement::Query(parsed) = initialised else {
        unreachable!()
    };
    match parsed.constraint {
        Some(Constraint::Or(children)) => assert_eq!(children.len(), 4000),
        other => panic!("{other:?}"),
    }
}

/// The 3999-operator chain over one property folds into one `IN` of
/// 4000 values; the `AND` chain has no alternative and flattens.
#[test]
fn the_longest_chains_fold() {
    let terms: Vec<String> = (0..4000).map(|i| format!("[a] = {i}")).collect();
    let mut statement = Statement::Query(query(&format!(
        "select * from [nt:base] where {}",
        terms.join(" or ")
    )));
    bounded(16_000, || init(&mut statement).unwrap());
    let Statement::Query(folded) = &statement else {
        unreachable!()
    };
    match &folded.constraint {
        Some(Constraint::In { operand2, .. }) => assert_eq!(operand2.len(), 4000),
        other => panic!("{other:?}"),
    }
    let terms: Vec<String> = (0..4000).map(|i| format!("[p{i}] = {i}")).collect();
    let parsed = query(&format!(
        "select * from [nt:base] where {}",
        terms.join(" and ")
    ));
    bounded(16_000, || {
        assert!(alternative(&parsed, &Settings::IMAGE).unwrap().is_none());
    });
    let mut statement = Statement::Query(parsed);
    bounded(16_000, || init(&mut statement).unwrap());
    let Statement::Query(flat) = &statement else {
        unreachable!()
    };
    match &flat.constraint {
        Some(Constraint::And(children)) => assert_eq!(children.len(), 4000),
        other => panic!("{other:?}"),
    }
}

/// A long `AND` chain ending in an `OR` converts to two members, each the
/// whole chain; a long `NOT` run over an `OR` chain simplifies.
#[test]
fn long_mixed_chains_finish() {
    let terms: Vec<String> = (0..3996).map(|i| format!("[p{i}] = {i}")).collect();
    let parsed = query(&format!(
        "select * from [nt:base] where {} and ([x] = 1 or [y] = 2)",
        terms.join(" and ")
    ));
    let union = bounded(48_000, || {
        alternative(&parsed, &Settings::IMAGE)
            .unwrap()
            .expect("an alternative")
    });
    assert_eq!(members(&union).len(), 2);
    let terms: Vec<String> = (0..1000).map(|i| format!("[p{i}] = {i}")).collect();
    let mut statement = Statement::Query(query(&format!(
        "select * from [nt:base] where {}({})",
        "not ".repeat(1001),
        terms.join(" or ")
    )));
    bounded(23_000_000, || init(&mut statement).unwrap());
    let Statement::Query(negated) = &statement else {
        unreachable!()
    };
    match &negated.constraint {
        Some(Constraint::And(children)) => {
            assert_eq!(children.len(), 1000);
            assert!(matches!(children[0], Constraint::Not(_)));
        }
        other => panic!("{other:?}"),
    }
}

/// An alternative past [`MEMBER_LIMIT`] members is refused; the same
/// product under an `AND` throws `TOO_MANY_UNION`, so there is none.
#[test]
fn an_oversized_alternative_is_refused() {
    let left: Vec<String> = (0..600).map(|i| format!("[a{i}] = 1")).collect();
    let right: Vec<String> = (0..400).map(|i| format!("[b{i}] = 1")).collect();
    let statement = format!(
        "select * from [nt:base] where ({}) and ({})",
        left.join(" or "),
        right.join(" or ")
    );
    let error = alternative(&query(&statement), &Settings::IMAGE).unwrap_err();
    assert_eq!(error.refusal, Some(STACK_DEPTH));
    assert!(error.message.lossy().contains("more than 4000 queries"));
    let statement = format!("{statement} and [z] = 0");
    assert!(
        alternative(&query(&statement), &Settings::IMAGE)
            .unwrap()
            .is_none()
    );
    // Two products of 3600 within the limit, past it once an `OR` joins
    // them.
    let product = |a: &str, b: &str| {
        let left: Vec<String> = (0..60).map(|i| format!("[{a}{i}] = 1")).collect();
        let right: Vec<String> = (0..60).map(|i| format!("[{b}{i}] = 1")).collect();
        format!("(({}) and ({}))", left.join(" or "), right.join(" or "))
    };
    let statement = format!(
        "select * from [nt:base] where {} or {}",
        product("a", "b"),
        product("c", "d")
    );
    let error = alternative(&query(&statement), &Settings::IMAGE).unwrap_err();
    assert_eq!(error.refusal, Some(STACK_DEPTH));
    assert!(error.message.lossy().contains("more than 4000 queries"));
}

/// Equal children of the `OR`s are expanded once: Oak's 2^40 calls end in
/// one `AND`, which is no union.
#[test]
fn repeated_or_children_expand_once() {
    let groups: Vec<String> = (0..40)
        .map(|i| format!("([a{i}] = 1 or [a{i}] = 1)"))
        .collect();
    let parsed = query(&format!(
        "select * from [nt:base] where {}",
        groups.join(" and ")
    ));
    bounded(3_100, || {
        assert!(alternative(&parsed, &Settings::IMAGE).unwrap().is_none());
    });
}

/// `init` registers selectors in visit order and rejects a repeated name
/// (`sql2.txt`'s init errors).
#[test]
fn init_rejects_two_selectors_of_one_name() {
    let mut statement =
        sql2("select * from [nt:base] as p inner join [nt:base] as p on ischildnode(p, p)")
            .unwrap();
    let error = init(&mut statement).unwrap_err();
    assert_eq!(
        exception_text(&error),
        "java.lang.IllegalArgumentException: Two selectors with the same name: p"
    );
    let mut statement = sql2(
        "select * from [nt:base] as a inner join [nt:base] as b on a.x = b.y \
         where a.[{urn:t}title] = $t and b.[{urn:u}x] = $s \
         order by b.[jcr:score]",
    )
    .unwrap();
    let done = init(&mut statement).unwrap();
    assert_eq!(done[0].selector_names, ["a", "b"]);
    assert_eq!(done[0].bind_variable_names, ["s", "t"]);
    // The names stay as written (`PropertyValueImpl.toString` quotes the
    // raw `propertyName`); they are normalised where they are used, and
    // only there does `{urn:u}x` throw.
    let Statement::Query(query) = &statement else {
        unreachable!()
    };
    assert!(
        query
            .constraint
            .as_ref()
            .unwrap()
            .to_string()
            .starts_with("([a].[{urn:t}title] = $t)")
    );
    assert_eq!(
        normalize_property_name(&crate::java_text::JavaText::from("{urn:t}title"), &Names).unwrap(),
        "t:title"
    );
    assert_eq!(
        normalize_property_name(&crate::java_text::JavaText::from("{urn:u}x"), &Names)
            .unwrap_err()
            .message,
        "Invalid path or namespace prefix: {urn:u}x"
    );
}

/// `normalizePropertyName` over relative paths and `*`.
#[test]
fn property_names_normalise_element_by_element() {
    let normal =
        |name: &str| normalize_property_name(&crate::java_text::JavaText::from(name), &Names);
    assert_eq!(normal("*").unwrap(), "*");
    assert_eq!(normal("a/b").unwrap(), "a/b");
    assert_eq!(normal("{urn:t}c/*/{urn:t}x").unwrap(), "t:c/*/t:x");
    // A URI holding `/` is cut there, as `PathUtils.getParentPath` cuts it.
    assert_eq!(
        normal("*/{http://example.org/test}x").unwrap_err().message,
        "Invalid path: {http:"
    );
    assert_eq!(normal("*/*").unwrap(), "*/*");
    assert_eq!(normal("a/").unwrap(), "a");
}

/// Review finding F1 (task 1375): a child whose simplified form collapsed
/// into the opposite connective is unwound, as `OrImpl.simplify` and
/// `AndImpl.simplify` test the simplified constraint (`simple instanceof
/// OrImpl`/`AndImpl`). Oak's texts are the image's
/// (`sql2-normalise-vectors.txt`, "review findings").
#[test]
fn a_child_collapsed_into_the_opposite_connective_is_unwound() {
    for (statement, expected) in [
        (
            "SELECT * FROM [nt:base] WHERE [a]=1 OR (([a]=2 OR [c]=3) AND ([a]=2 OR [c]=3))",
            "([nt:base].[a] in(1, 2)) or ([nt:base].[c] = 3)",
        ),
        (
            "SELECT * FROM [nt:base] WHERE [x]=1 AND (([b]=1 AND [c]=1) OR ([b]=1 AND [c]=1))",
            "([nt:base].[x] = 1) and ([nt:base].[b] = 1) and ([nt:base].[c] = 1)",
        ),
    ] {
        let lines = lines_for(statement);
        let init = lines
            .iter()
            .find_map(|line| line.strip_prefix("init "))
            .unwrap_or_else(|| panic!("{lines:?}"));
        assert!(init.ends_with(&format!(" where {expected}")), "{init}");
    }
}
