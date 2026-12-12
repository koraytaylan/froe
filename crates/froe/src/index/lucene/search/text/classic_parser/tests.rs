//! The classic query parser against the image: every vector of
//! `tests/fixtures/lucene-classic-query-parser/vectors.tsv` (Oak 1.90.0's
//! native-query parse on Lucene 4.7.2, run in the pinned image), QI §8.5
//! #15's query texts and refusal, and the nesting bound.

use std::fmt::Write as _;

use super::{ClassicParseError, ParserLimits, parse, parse_units};
use crate::index::lucene::analysis::{Analyzer, AnalyzerSettings};
use crate::index::lucene::search::api::{Occur, Query, Term};
use crate::index::lucene::search::text::query_text::{query_to_string, query_to_text};
use crate::java_number::float_to_string;
use crate::query::model::settings::Settings;

/// The vectors the oracle printed.
const VECTORS: &str =
    include_str!("../../../../../../tests/fixtures/lucene-classic-query-parser/vectors.tsv");

/// The image's limits.
const LIMITS: ParserLimits = ParserLimits {
    nesting_depth: Settings::IMAGE.native_nesting_limit,
    max_clause_count: Settings::IMAGE.boolean_clause_limit,
};

/// The analyzer of one oracle chain.
fn analyzer(chain: &str) -> Analyzer {
    let mut settings = AnalyzerSettings::default();
    match chain {
        "default" => {}
        "original" => settings.index_original_term = true,
        "limit3" => settings.maximum_field_length = Some(3),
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
        field_of(&term.field),
        esc(&String::from_utf8_lossy(&term.bytes))
    )
}

/// A field name as the oracle escapes it, exactly.
fn field_of(field: &crate::java_text::JavaText) -> String {
    esc_units(&field.units())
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
            max_expansions: 50,
            boost,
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
                field_of(field),
                bound(lower),
                bound(upper),
                boost_of(*boost)
            )
        }
        Query::Regexp { term: t, boost } => {
            let (field, text) = (field_of(&t.field), esc(&String::from_utf8_lossy(&t.bytes)));
            format!("regexp({field}|/{text}/{})", boost_of(*boost))
        }
        Query::MatchAll { boost } => format!("all{}", boost_of(*boost)),
        other => format!("?{other:?}"),
    }
}

/// What the oracle prints for one outcome.
fn outcome(result: &Result<Query, ClassicParseError>) -> String {
    match result {
        Ok(query) => format!(
            "= {}\t{}",
            esc_units(&query_to_text(query).units()),
            dump(query)
        ),
        Err(ClassicParseError::Java(exception)) => {
            format!("! {}", esc_units(&exception.to_units()))
        }
        Err(other) => format!("refused: {other}"),
    }
}

/// The vector whose field name holds an unpaired surrogate: `Term.field`
/// carries it exactly (plan 0013, the UTF-16 follow-up), so it matches as
/// every other vector does.
const SURROGATE_FIELD: (&str, &str) = ("default", "x\\ud800:a");

#[test]
fn every_oracle_vector_parses_as_the_image_parses() {
    let mut lines = VECTORS.lines();
    assert_eq!(
        lines.next(),
        Some("# locale=en_US timezone=Etc/UTC maxClauseCount=1024")
    );
    let mut failures = Vec::new();
    let mut count = 0;
    let mut surrogate_field_seen = false;
    for line in lines {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let mut fields = line.splitn(3, '\t');
        let (chain, text, expected) = (
            fields.next().expect("chain"),
            fields.next().expect("text"),
            fields.next().expect("result"),
        );
        let result = parse_units(&unesc(text), &analyzer(chain), LIMITS);
        let actual = outcome(&result);
        count += 1;
        if (chain, text) == SURROGATE_FIELD {
            surrogate_field_seen = true;
            assert_eq!(expected, "= x\\ud800:a\tterm(x\\ud800|a)");
        }
        if actual != expected {
            failures.push(format!(
                "{chain} {text}\n  want {expected}\n  got  {actual}"
            ));
        }
    }
    assert!(count > 500, "only {count} vectors");
    assert!(surrogate_field_seen, "no vector {SURROGATE_FIELD:?}");
    assert!(
        failures.is_empty(),
        "{} of {count} differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// The `luceneQuery:` text Lucene prints for a native query, or the error.
fn printed(text: &str) -> String {
    match parse(text, &analyzer("default"), LIMITS) {
        Ok(query) => query_to_string(&query),
        Err(error) => format!("error: {error}"),
    }
}

#[test]
fn query_texts_of_qi_8_5_n1() {
    // The field name's colons escaped: one term of `full:jcr:title`.
    assert_eq!(printed(r"full\:jcr\:title:fox"), "full:jcr:title:fox");
    let Ok(Query::Term { term, .. }) = parse(r"full\:jcr\:title:fox", &analyzer("default"), LIMITS)
    else {
        panic!("a term query");
    };
    assert_eq!(term.field, "full:jcr:title");
    assert_eq!(term.bytes, b"fox");
    // The default field is `""`, which `toString` leaves out.
    assert_eq!(printed("fox"), "fox");
    assert_eq!(printed("+fox -dog"), "+fox -dog");
    // A malformed one: the `ParseException`, rethrown as Oak rethrows it,
    // which `loadDocs` turns into no rows and EXPLAIN lets escape.
    assert_eq!(
        printed("fox AND"),
        "error: java.lang.RuntimeException: org.apache.lucene.queryparser.classic.\
         ParseException: Cannot parse 'fox AND': Encountered \"<EOF>\" at line 1, column 7.\n\
         Was expecting one of:\n    <NOT> ...\n    \"+\" ...\n    \"-\" ...\n    \
         <BAREOPER> ...\n    \"(\" ...\n    \"*\" ...\n    <QUOTED> ...\n    <TERM> ...\n    \
         <PREFIXTERM> ...\n    <WILDTERM> ...\n    <REGEXPTERM> ...\n    \"[\" ...\n    \
         \"{\" ...\n    <NUMBER> ...\n    <TERM> ...\n    \"*\" ...\n     | \
         org.apache.lucene.queryparser.classic.ParseException: Cannot parse 'fox AND': \
         Encountered \"<EOF>\" at line 1, column 7.\nWas expecting one of:\n    <NOT> ...\n    \
         \"+\" ...\n    \"-\" ...\n    <BAREOPER> ...\n    \"(\" ...\n    \"*\" ...\n    \
         <QUOTED> ...\n    <TERM> ...\n    <PREFIXTERM> ...\n    <WILDTERM> ...\n    \
         <REGEXPTERM> ...\n    \"[\" ...\n    \"{\" ...\n    <NUMBER> ...\n    <TERM> ...\n    \
         \"*\" ...\n     | org.apache.lucene.queryparser.classic.ParseException: Encountered \
         \"<EOF>\" at line 1, column 7.\nWas expecting one of:\n    <NOT> ...\n    \"+\" ...\n    \
         \"-\" ...\n    <BAREOPER> ...\n    \"(\" ...\n    \"*\" ...\n    <QUOTED> ...\n    \
         <TERM> ...\n    <PREFIXTERM> ...\n    <WILDTERM> ...\n    <REGEXPTERM> ...\n    \
         \"[\" ...\n    \"{\" ...\n    <NUMBER> ...\n    <TERM> ...\n    \"*\" ...\n    "
    );
    let Err(ClassicParseError::Java(exception)) = parse("(fox", &analyzer("default"), LIMITS)
    else {
        panic!("a parse failure");
    };
    assert_eq!(exception.class_name, "java.lang.RuntimeException");
    let cause = exception.cause.as_deref().expect("the ParseException");
    assert_eq!(cause.class_name, super::PARSE_EXCEPTION);
    assert!(
        cause.message.as_deref().is_some_and(
            |message| message.starts_with("Cannot parse '(fox': Encountered \"<EOF>\"")
        )
    );
}

#[test]
fn date_range_endpoints_stay_text() {
    // `en_US` parses `1/1/2000` as a date, but Oak sets no date resolution,
    // so the conversion throws and the endpoint is kept, lower-cased.
    assert_eq!(
        printed("[1/1/2000 TO 12/31/2000]"),
        "[1/1/2000 TO 12/31/2000]"
    );
    assert_eq!(printed("{A TO B]"), "{a TO b]");
    assert_eq!(printed("x:[* TO b]"), "x:[* TO b]");
}

#[test]
fn regular_expressions_are_checked_as_they_are_built() {
    assert_eq!(printed("x:/A.C/"), "x:/a.c/");
    assert_eq!(
        printed("/(a/"),
        "error: java.lang.IllegalArgumentException: expected ')' at position 2"
    );
    // `{3,2}` builds its operand before it answers the empty automaton,
    // so the unknown named automaton throws (task 1375 review, R1).
    assert_eq!(
        printed("f:/<x>{3,2}/"),
        "error: java.lang.IllegalArgumentException: 'x' not found"
    );
    assert_eq!(printed("f:/a{3,2}/"), "f:/a{3,2}/");
    let deep = format!("/{}a{}/", "(".repeat(300), ")".repeat(300));
    assert!(
        printed(&deep).starts_with("error: R-query-stack-depth: "),
        "{}",
        printed(&deep)
    );
}

#[test]
fn deep_nesting_is_refused_by_name() {
    let check = || {
        let limits = ParserLimits {
            nesting_depth: 8,
            max_clause_count: 1024,
        };
        let analyzer = analyzer("default");
        let nested = |depth: usize| format!("{}a b{}", "(".repeat(depth), ")".repeat(depth));
        let at_bound = parse(&nested(8), &analyzer, limits).expect("at the bound");
        assert_eq!(query_to_string(&at_bound), "a b");
        let error = parse(&nested(9), &analyzer, limits).expect_err("past the bound");
        assert!(matches!(error, ClassicParseError::TooDeep { limit: 8 }));
        assert!(
            error.to_string().starts_with("R-query-stack-depth"),
            "{error}"
        );
        // The image's own bound, and far past any stack.
        let image = Settings::IMAGE.native_nesting_limit;
        let text = format!("{}a{}", "+(".repeat(image), ")".repeat(image));
        assert_eq!(
            query_to_string(&parse(&text, &analyzer, LIMITS).expect("at image bound")),
            format!("{}+a{}", "+(".repeat(image - 1), ")".repeat(image - 1))
        );
        let text = format!("{}a{}", "+(".repeat(image + 1), ")".repeat(image + 1));
        let error = parse(&text, &analyzer, LIMITS).expect_err("past image bound");
        assert!(matches!(error, ClassicParseError::TooDeep { limit } if limit == image));
        let deep = "(".repeat(1_000_000);
        let error = parse(&deep, &analyzer, LIMITS).expect_err("refused");
        assert!(matches!(error, ClassicParseError::TooDeep { limit } if limit == image));
        // What Java rejects before it nests that deep is rejected as Java does.
        let error = parse(&format!("] {deep}"), &analyzer, LIMITS).expect_err("lexical");
        assert!(
            error
                .to_string()
                .contains("Lexical error at line 1, column 1."),
            "{error}"
        );
    };
    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(check)
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn the_too_many_clauses_limit_is_the_one_given() {
    let limits = ParserLimits {
        nesting_depth: 8,
        max_clause_count: 2,
    };
    let analyzer = analyzer("default");
    let two = parse("a b", &analyzer, limits).expect("two clauses");
    assert_eq!(query_to_string(&two), "a b");
    let error = parse("a b c", &analyzer, limits).expect_err("three clauses");
    assert_eq!(
        error.to_string(),
        "java.lang.RuntimeException: org.apache.lucene.queryparser.classic.ParseException: \
         Cannot parse 'a b c': too many boolean clauses | \
         org.apache.lucene.queryparser.classic.ParseException: Cannot parse 'a b c': too many \
         boolean clauses | org.apache.lucene.search.BooleanQuery$TooManyClauses: maxClauseCount \
         is set to 2"
    );
}
