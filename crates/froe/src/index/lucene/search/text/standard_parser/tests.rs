//! The standard query parser against the image: every vector of
//! `tests/fixtures/lucene-standard-query-parser/vectors.tsv` (Oak 1.90.0's
//! `tokenToQuery` configuration on Lucene 4.7.2, run in the pinned image),
//! the worked examples of QI §4.8, the query texts of QI §8.3 and the
//! nesting bound.

use std::fmt::Write as _;

use super::{ParserLimits, StandardParseError, parse, parse_units};
use crate::index::lucene::analysis::{Analyzer, AnalyzerSettings};
use crate::index::lucene::search::api::{Occur, Query, Term};
use crate::index::lucene::search::text::query_text::{query_to_string, query_to_text};
use crate::java_number::float_to_string;

/// The vectors the oracle printed.
const VECTORS: &str =
    include_str!("../../../../../../tests/fixtures/lucene-standard-query-parser/vectors.tsv");

/// The image's limits, with a nesting bound no vector reaches.
const LIMITS: ParserLimits = ParserLimits {
    nesting_depth: 64,
    max_clause_count: 1024,
};

/// The analyzer of one oracle chain.
fn analyzer(chain: &str) -> Analyzer {
    let mut settings = AnalyzerSettings::default();
    match chain {
        "default" => {}
        "original" => settings.index_original_term = true,
        "limit3" => settings.maximum_field_length = Some(3),
        "original3" => {
            settings.index_original_term = true;
            settings.maximum_field_length = Some(3);
        }
        other => panic!("unknown chain {other}"),
    }
    Analyzer::new(settings)
}

/// The oracle's `esc`: a backslash doubled, and controls, DEL and every
/// surrogate as `\uXXXX`.
fn esc_units(units: &[u16]) -> String {
    let mut out = String::new();
    for &unit in units {
        if unit == u16::from(b'\\') {
            out.push_str("\\\\");
        } else if unit < 0x20 || unit == 0x7f || (0xd800..0xe000).contains(&unit) {
            let _ = write!(out, "\\u{unit:04x}");
        } else {
            out.push(char::from_u32(u32::from(unit)).expect("not a surrogate"));
        }
    }
    out
}

/// `esc` of a string.
fn esc(text: &str) -> String {
    esc_units(&text.encode_utf16().collect::<Vec<_>>())
}

/// The inverse of `esc`, back to UTF-16 units.
fn unesc(text: &str) -> Vec<u16> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut out = Vec::new();
    let mut index = 0;
    while index < units.len() {
        if units[index] == u16::from(b'\\') {
            if units[index + 1] == u16::from(b'\\') {
                out.push(u16::from(b'\\'));
                index += 2;
            } else {
                let hex = String::from_utf16(&units[index + 2..index + 6]).expect("hex");
                out.push(u16::from_str_radix(&hex, 16).expect("hex"));
                index += 6;
            }
        } else {
            out.push(units[index]);
            index += 1;
        }
    }
    out
}

/// `Query.getBoost()` as the oracle appends it.
fn boost_of(boost: f32) -> String {
    #[expect(clippy::float_cmp, reason = "Java compares with 1.0f")]
    if boost == 1.0 {
        String::new()
    } else {
        format!("^{}", float_to_string(boost))
    }
}

/// The oracle's `term`: field and text.
fn term(term: &Term) -> String {
    format!(
        "{}|{}",
        esc_units(&term.field.units()),
        esc(&String::from_utf8_lossy(&term.bytes))
    )
}

/// The oracle's `dump`.
fn dump(query: &Query) -> String {
    match query {
        Query::Term { term: t, boost } => format!("term({}){}", term(t), boost_of(*boost)),
        Query::Boolean {
            clauses,
            disable_coord,
            minimum_should_match,
            boost,
        } => {
            let clauses: Vec<String> = clauses
                .iter()
                .map(|(clause, occur)| {
                    let name = match occur {
                        Occur::Must => "MUST",
                        Occur::Should => "SHOULD",
                        Occur::MustNot => "MUST_NOT",
                    };
                    format!("{name} {}", dump(clause))
                })
                .collect();
            let coord = if *disable_coord { "nocoord" } else { "coord" };
            format!(
                "bool[{coord},{minimum_should_match}]({}){}",
                clauses.join(", "),
                boost_of(*boost)
            )
        }
        Query::Phrase {
            terms,
            positions,
            slop,
            boost,
        } => {
            let parts: Vec<String> = terms
                .iter()
                .zip(positions)
                .map(|(t, position)| format!("{}@{position}", term(t)))
                .collect();
            format!("phrase[{slop}]({}){}", parts.join(", "), boost_of(*boost))
        }
        Query::MultiPhrase {
            term_arrays,
            positions,
            slop,
            boost,
            ..
        } => {
            let parts: Vec<String> = term_arrays
                .iter()
                .zip(positions)
                .map(|(terms, position)| {
                    let terms: Vec<String> = terms.iter().map(term).collect();
                    format!("{position}:{{{}}}", terms.join(", "))
                })
                .collect();
            format!("multi[{slop}]({}){}", parts.join(", "), boost_of(*boost))
        }
        Query::Prefix { prefix, boost } => format!("prefix({}){}", term(prefix), boost_of(*boost)),
        Query::Wildcard { term: t, boost } => format!("wildcard({}){}", term(t), boost_of(*boost)),
        Query::Fuzzy {
            term: t,
            max_edits,
            prefix_length,
            transpositions,
            boost,
            ..
        } => format!(
            "fuzzy({},{max_edits},{prefix_length},{transpositions}){}",
            term(t),
            boost_of(*boost)
        ),
        Query::TermRange {
            field,
            lower,
            upper,
            include_lower,
            include_upper,
            boost,
        } => {
            let bound = |bytes: &Option<Vec<u8>>| {
                bytes.as_ref().map_or_else(
                    || "null".to_owned(),
                    |bytes| esc(&String::from_utf8_lossy(bytes)),
                )
            };
            format!(
                "range({}|{}|{}|{include_lower}|{include_upper}){}",
                esc_units(&field.units()),
                bound(lower),
                bound(upper),
                boost_of(*boost)
            )
        }
        Query::Regexp { .. } => format!("regexp({})", esc(&query_to_string(query))),
        Query::MatchAll { boost } => format!("all{}", boost_of(*boost)),
        other => format!("?{other:?}"),
    }
}

/// What the oracle prints for one outcome.
fn outcome(result: &Result<Query, StandardParseError>) -> String {
    match result {
        Ok(query) => format!(
            "= {}\t{}",
            esc_units(&query_to_text(query).units()),
            dump(query)
        ),
        Err(StandardParseError::Java(exception)) => {
            let mut units: Vec<u16> = exception.class_name.encode_utf16().collect();
            units.extend(": ".encode_utf16());
            units.extend(
                exception
                    .message_units()
                    .unwrap_or_else(|| "null".encode_utf16().collect()),
            );
            format!("! {}", esc_units(&units))
        }
        Err(other) => format!("refused: {other}"),
    }
}

#[test]
fn every_oracle_vector_parses_as_the_image_parses() {
    let mut failures = Vec::new();
    let mut count = 0;
    for line in VECTORS.lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let mut fields = line.splitn(4, '\t');
        let (chain, field, text, expected) = (
            fields.next().expect("chain"),
            fields.next().expect("field"),
            fields.next().expect("text"),
            fields.next().expect("result"),
        );
        let result = parse_units(&unesc(text), field, &analyzer(chain), LIMITS);
        let actual = outcome(&result);
        count += 1;
        if actual != expected {
            failures.push(format!(
                "{chain} {field} {text}\n  want {expected}\n  got  {actual}"
            ));
        }
    }
    assert!(count > 380, "only {count} vectors");
    assert!(
        failures.is_empty(),
        "{} of {count} differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// The standard parser builds its terms with the field name's exact units,
/// as the classic parser does for its oracle vector `x\ud800:a`.
#[test]
fn a_lone_surrogate_field_name_is_kept_exactly() {
    let text: Vec<u16> = vec![u16::from(b'x'), 0xD800, u16::from(b':'), u16::from(b'a')];
    let query = parse_units(&text, "", &analyzer("default"), LIMITS).expect("parses");
    let Query::Term { term, .. } = &query else {
        panic!("a term: {query:?}");
    };
    assert_eq!(&*term.field.units(), &[u16::from(b'x'), 0xD800]);
    assert_eq!(term.bytes, b"a");
    assert_eq!(&*query_to_text(&query).units(), &text[..]);
}

/// The `luceneQuery:` text Lucene prints for `text` in `field`.
fn printed(field: &str, text: &str) -> String {
    match parse(text, field, &analyzer("default"), LIMITS) {
        Ok(query) => query_to_string(&query),
        Err(error) => format!("error: {error}"),
    }
}

#[test]
fn worked_examples_of_qi_4_8() {
    // 1, 2, 3, 4 and 5: the texts after `rewriteQueryText`.
    assert_eq!(
        printed(":fulltext", "hello world"),
        "+:fulltext:hello +:fulltext:world"
    );
    assert_eq!(
        printed(":fulltext", "\"hello world\""),
        ":fulltext:\"hello world\""
    );
    assert_eq!(
        printed(":fulltext", "hello OR world"),
        ":fulltext:hello :fulltext:world"
    );
    assert_eq!(
        printed(":fulltext", "-hello world"),
        "-:fulltext:hello +:fulltext:world"
    );
    assert_eq!(printed(":fulltext", "-hello"), ":fulltext:hello");
    // 6: lower-cased, not analyzed.
    assert_eq!(printed("full:title", "foo*"), "full:title:foo*");
    assert_eq!(printed("full:title", "Foo*"), "full:title:foo*");
    // 7: `a:b` rewritten `a\:b`, split by the word-delimiter filter.
    assert_eq!(printed(":fulltext", "a\\:b"), "+:fulltext:a +:fulltext:b");
    // 8.
    assert_eq!(
        printed(":fulltext", "foo^2 bar"),
        "+:fulltext:foo^2.0 +:fulltext:bar"
    );
    // 9, 10 and 11: the per-field parses Oak combines.
    assert_eq!(
        printed("full:title", "hello world"),
        "+full:title:hello +full:title:world"
    );
    assert_eq!(printed("full:title", "hello"), "full:title:hello");
    assert_eq!(printed("simtags", "hello"), "simtags:hello");
    assert_eq!(printed("full:a", "x"), "full:a:x");
    assert_eq!(printed("full:b", "-y"), "full:b:y");
}

#[test]
fn query_texts_of_qi_8_3() {
    let cases = [
        // 1–3.
        ("hello world", "+:fulltext:hello +:fulltext:world"),
        ("\"hello world\"", ":fulltext:\"hello world\""),
        ("hello OR world", ":fulltext:hello :fulltext:world"),
        // 4: flattened, `a` required and `b`, `c` optional.
        ("a b OR c", "+:fulltext:a :fulltext:b :fulltext:c"),
        // 5: `AND` rewritten to a word.
        ("a and b", "+:fulltext:a +:fulltext:and +:fulltext:b"),
        // 6.
        ("-hello", ":fulltext:hello"),
        ("hello", ":fulltext:hello"),
        ("-hello world", "-:fulltext:hello +:fulltext:world"),
        ("a OR b", ":fulltext:a :fulltext:b"),
        // 7.
        ("Foo*", ":fulltext:foo*"),
        ("*oo", ":fulltext:*oo"),
        ("f?o", ":fulltext:f?o"),
        ("foo~", ":fulltext:foo~2"),
        // 8.
        ("a\\:b", "+:fulltext:a +:fulltext:b"),
        ("foo-bar", "+:fulltext:foo +:fulltext:bar"),
        ("x\\/y", "+:fulltext:x +:fulltext:y"),
        ("x\\=y", "+:fulltext:x +:fulltext:y"),
        // 9 and 10.
        ("foo^2 bar", "+:fulltext:foo^2.0 +:fulltext:bar"),
        ("\"a b\"~2", ":fulltext:\"a b\"~2"),
        // 11.
        (
            "a OR",
            "error: java.lang.RuntimeException: INVALID_SYNTAX_CANNOT_PARSE: Syntax Error, \
             cannot parse a OR:   | org.apache.lucene.queryparser.flexible.standard.parser.\
             ParseException: Syntax Error, cannot parse a OR:  ",
        ),
        // 12: nothing left, an empty `BooleanQuery`.
        ("...", ""),
        // 13.
        ("[a TO c]", ":fulltext:[a TO c]"),
        ("x<5", "x:[* TO 5}"),
        // 14, with Oak's own analyzer.
        ("androID", ":fulltext:android"),
    ];
    for (text, expected) in cases {
        assert_eq!(printed(":fulltext", text), expected, "{text}");
    }
}

#[test]
fn deep_nesting_is_refused_by_name() {
    let limits = ParserLimits {
        nesting_depth: 8,
        max_clause_count: 1024,
    };
    let analyzer = analyzer("default");
    let nested = |depth: usize| format!("{}a{}", "(".repeat(depth), ")".repeat(depth));
    let at_bound = parse(&nested(8), ":fulltext", &analyzer, limits).expect("at the bound");
    assert_eq!(query_to_string(&at_bound), ":fulltext:a");
    let error = parse(&nested(9), ":fulltext", &analyzer, limits).expect_err("past the bound");
    assert!(matches!(error, StandardParseError::TooDeep { limit: 8 }));
    assert!(
        error.to_string().starts_with("R-query-stack-depth"),
        "{error}"
    );
    // Far past any stack, refused before the recursion gets there.
    let deep = "(".repeat(1_000_000);
    let error = parse(&deep, ":fulltext", &analyzer, limits).expect_err("refused");
    assert!(matches!(error, StandardParseError::TooDeep { limit: 8 }));
    // What Java rejects before it nests that deep is rejected as Java does.
    let error = parse(&format!("] {deep}"), ":fulltext", &analyzer, limits).expect_err("lexical");
    assert!(
        error
            .to_string()
            .contains("Lexical error at line 1, column 1."),
        "{error}"
    );
}

#[test]
fn the_too_many_clauses_limit_is_the_one_given() {
    let limits = ParserLimits {
        nesting_depth: 8,
        max_clause_count: 2,
    };
    let analyzer = analyzer("default");
    let two = parse("a b", ":fulltext", &analyzer, limits).expect("two clauses");
    assert_eq!(query_to_string(&two), "+:fulltext:a +:fulltext:b");
    let error = parse("a b c", ":fulltext", &analyzer, limits).expect_err("three clauses");
    assert_eq!(
        error.to_string(),
        "java.lang.RuntimeException: TOO_MANY_BOOLEAN_CLAUSES: Too many boolean clauses, the \
         maximum supported is 2: +:fulltext:a +:fulltext:b +:fulltext:c | \
         org.apache.lucene.queryparser.flexible.core.QueryNodeException: Too many boolean \
         clauses, the maximum supported is 2: +:fulltext:a +:fulltext:b +:fulltext:c | \
         org.apache.lucene.search.BooleanQuery$TooManyClauses: maxClauseCount is set to 2"
    );
}

// `StandardSyntaxParser.parse` wraps a `TokenMgrError` in
// `new QueryNodeParseException(tme)`, which keeps it as the cause: the
// chain's third link (task 1375 review, P1).
#[test]
fn a_lexical_error_keeps_the_token_manager_s_error() {
    let analyzer = analyzer("default");
    let error = parse("a]", ":fulltext", &analyzer, LIMITS).expect_err("a lexical error");
    assert_eq!(
        error.to_string(),
        "java.lang.RuntimeException: INVALID_SYNTAX_CANNOT_PARSE: Syntax Error, cannot parse a]: \
         Lexical error at line 1, column 3.  Encountered: <EOF> after : \"\"  | \
         org.apache.lucene.queryparser.flexible.core.QueryNodeParseException: Syntax Error, \
         cannot parse a]: Lexical error at line 1, column 3.  Encountered: <EOF> after : \"\"  \
         | org.apache.lucene.queryparser.flexible.standard.parser.TokenMgrError: Lexical error \
         at line 1, column 3.  Encountered: <EOF> after : \"\""
    );
}

#[test]
fn thousands_are_grouped_as_message_format_groups_them() {
    assert_eq!(super::builders::grouped(2), "2");
    assert_eq!(super::builders::grouped(1024), "1,024");
    assert_eq!(super::builders::grouped(1_234_567), "1,234,567");
}
