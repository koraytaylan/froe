//! What Lucene 4.7.2's query-side callers make of an analyzer that throws,
//! at each stage of its stream, and of one whose first token has position
//! increment 0: the vectors of
//! `tests/fixtures/lucene-query-analyzer-failures/vectors.tsv` (Oak
//! 1.90.0's calls, run in the pinned image), replayed through both parsers
//! here and through the spellcheck and suggest re-checks in their modules.

use std::fmt::Write as _;

use super::{classic_parser, standard_parser};
use crate::index::lucene::analysis::custom::tests::scripted::scripted_analyzer;
use crate::index::lucene::analysis::custom::{
    AnalyzerNode, PropertyValue, StreamStage, create_instance,
};
use crate::index::lucene::analysis::{Analyzer, AnalyzerSettings};
use crate::index::lucene::search::api::{Occur, Query, Term};
use crate::index::lucene::search::text::query_text::query_to_string;
use crate::java_number::float_to_string;
use crate::query::model::settings::Settings;

/// The vectors the oracle printed.
const VECTORS: &str =
    include_str!("../../../../../tests/fixtures/lucene-query-analyzer-failures/vectors.tsv");

/// One vector: the analyzer, the text and what Java answered.
pub(crate) struct Vector {
    /// The oracle's analyzer spec.
    pub(crate) spec: &'static str,
    /// The text, unescaped (no vector's text needs escaping).
    pub(crate) text: &'static str,
    /// `= <toString>\t<dump>`, `= null`, or `! <exception chain>`.
    pub(crate) expected: &'static str,
}

/// The vectors of one caller (`classic`, `standard`, `phrase`, `suggest`).
pub(crate) fn vectors(caller: &str) -> Vec<Vector> {
    let mut found = Vec::new();
    let mut ended = false;
    for line in VECTORS.lines() {
        if line == "# end" {
            ended = true;
            continue;
        }
        let fields: Vec<&str> = line.splitn(4, '\t').collect();
        let [spec, line_caller, text, expected] = fields[..] else {
            panic!("a malformed vector: {line}");
        };
        assert!(!text.contains('\\'), "an escaped text: {line}");
        if line_caller == caller {
            found.push(Vector {
                spec,
                text,
                expected,
            });
        }
    }
    assert!(ended, "the vectors are cut short");
    found
}

/// The oracle's analyzer `spec` as froe builds it: the definition's
/// analyzer under the cap of 10000 (`LimitTokenCountAnalyzer`), routing
/// `:suggest` through it as `suggestAnalyzed` does.
pub(crate) fn analyzer(spec: &str) -> Analyzer {
    let settings = AnalyzerSettings {
        suggest_analyzed: true,
        ..AnalyzerSettings::default()
    };
    Analyzer::new(settings).with_custom_default(custom(spec))
}

fn custom(spec: &str) -> crate::index::lucene::analysis::custom::CustomAnalyzer {
    if spec == "syn-ngram" {
        return create_instance(&synonym_ngram()).expect("the chain builds");
    }
    let fields: Vec<&str> = spec.split(':').collect();
    match fields[..] {
        ["incs", increments] => scripted_analyzer(
            None,
            false,
            increments
                .split(',')
                .map(|value| value.parse().expect("an increment"))
                .collect(),
        ),
        ["fail", stage, kind, count] => {
            let stage = match stage {
                "none" => None,
                "open" => Some(StreamStage::Open),
                "reset" => Some(StreamStage::Reset),
                "increment" => Some(StreamStage::IncrementToken),
                "end" => Some(StreamStage::End),
                "close" => Some(StreamStage::Close),
                other => panic!("unknown stage {other}"),
            };
            let count: usize = count.parse().expect("a count");
            scripted_analyzer(stage, kind == "io", vec![1; count])
        }
        _ => panic!("unknown analyzer {spec}"),
    }
}

/// A string property.
fn string(name: &str, value: &str) -> (String, PropertyValue) {
    (name.to_owned(), PropertyValue::String(value.to_owned()))
}

/// The `syn-ngram` definition: the `Standard` tokenizer, `Synonym` over
/// `syn.txt` ("a, bb"), `NGram` of 2 to 2.
fn synonym_ngram() -> AnalyzerNode {
    let file = AnalyzerNode {
        properties: Vec::new(),
        children: vec![(
            "jcr:content".to_owned(),
            AnalyzerNode {
                properties: vec![(
                    "jcr:data".to_owned(),
                    PropertyValue::Binary(b"a, bb\n".to_vec()),
                )],
                children: Vec::new(),
            },
        )],
    };
    let synonym = AnalyzerNode {
        properties: vec![string("synonyms", "syn.txt")],
        children: vec![("syn.txt".to_owned(), file)],
    };
    let ngram = AnalyzerNode {
        properties: vec![string("minGramSize", "2"), string("maxGramSize", "2")],
        children: Vec::new(),
    };
    AnalyzerNode {
        properties: Vec::new(),
        children: vec![
            (
                "tokenizer".to_owned(),
                AnalyzerNode {
                    properties: vec![string("name", "Standard")],
                    children: Vec::new(),
                },
            ),
            (
                "filters".to_owned(),
                AnalyzerNode {
                    properties: Vec::new(),
                    children: vec![("Synonym".to_owned(), synonym), ("NGram".to_owned(), ngram)],
                },
            ),
        ],
    }
}

/// The oracle's `esc` of UTF-16 units.
pub(crate) fn esc_units(units: &[u16]) -> String {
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

/// `Query.getBoost()` as the oracle appends it.
fn boost_of(boost: f32) -> String {
    #[expect(clippy::float_cmp, reason = "Java compares with 1.0f")]
    if boost == 1.0 {
        String::new()
    } else {
        format!("^{}", float_to_string(boost))
    }
}

/// The oracle's `term`.
fn term(term: &Term) -> String {
    format!(
        "{}|{}",
        esc(term.field.lossy()),
        esc(&String::from_utf8_lossy(&term.bytes))
    )
}

/// The oracle's `dump` of the classes these vectors build.
pub(crate) fn dump(query: &Query) -> String {
    match query {
        Query::Null => "null".to_owned(),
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
        other => format!("?{other:?}"),
    }
}

/// What the oracle prints for a query.
pub(crate) fn printed(query: &Query) -> String {
    format!("= {}\t{}", esc(&query_to_string(query)), dump(query))
}

/// Every vector of `caller` through `answer`, the mismatches listed.
pub(crate) fn replay(caller: &str, answer: impl Fn(&Analyzer, &str) -> String) {
    let vectors = vectors(caller);
    assert!(
        vectors.len() > 20,
        "only {} {caller} vectors",
        vectors.len()
    );
    let failures: Vec<String> = vectors
        .iter()
        .filter_map(|vector| {
            let actual = answer(&analyzer(vector.spec), vector.text);
            (actual != vector.expected).then(|| {
                format!(
                    "{} {}\n  want {}\n  got  {actual}",
                    vector.spec, vector.text, vector.expected
                )
            })
        })
        .collect();
    assert!(
        failures.is_empty(),
        "{} of {} {caller} vectors differ:\n{}",
        failures.len(),
        vectors.len(),
        failures.join("\n")
    );
}

#[test]
fn the_classic_parser_answers_every_analyzer_failure_as_the_image() {
    let limits = classic_parser::ParserLimits {
        nesting_depth: Settings::IMAGE.native_nesting_limit,
        max_clause_count: Settings::IMAGE.boolean_clause_limit,
    };
    replay("classic", |analyzer, text| {
        match classic_parser::parse(text, analyzer, limits) {
            Ok(query) => printed(&query),
            Err(classic_parser::ClassicParseError::Java(exception)) => {
                format!("! {}", esc_units(&exception.to_units()))
            }
            Err(other) => format!("refused: {other}"),
        }
    });
}

#[test]
fn the_standard_parser_answers_every_analyzer_failure_as_the_image() {
    let limits = standard_parser::ParserLimits {
        nesting_depth: Settings::IMAGE.native_nesting_limit,
        max_clause_count: Settings::IMAGE.boolean_clause_limit,
    };
    replay("standard", |analyzer, text| {
        match standard_parser::parse(text, ":fulltext", analyzer, limits) {
            Ok(query) => printed(&query),
            Err(standard_parser::StandardParseError::Java(exception)) => {
                format!("! {}", esc_units(&exception.to_units()))
            }
            Err(other) => format!("refused: {other}"),
        }
    });
}

/// The real chain nearest a first token at increment 0: the synonym's
/// `bb` follows `a` at increment 0, and the `CodepointCountFilter` under
/// `NGramTokenFilter` drops `a` and carries its increment to `bb`.
#[test]
fn the_real_chain_streams_as_the_image() {
    let vectors = vectors("tokens");
    assert_eq!(vectors.len(), 4);
    for vector in vectors {
        let stream = analyzer(vector.spec).tokens(":fulltext", vector.text);
        assert_eq!(stream.failure, None);
        let mut printed = String::from("~");
        for token in &stream.tokens {
            let _ = write!(printed, " {}/{}", token.term, token.position_increment);
        }
        assert_eq!(printed, vector.expected, "{}", vector.text);
    }
}

/// The `null` clause a first token at increment 0 leaves: printed `null`,
/// and a search of it throws `NullPointerException` at the rewrite, which
/// `loadDocs` swallows (no row).
#[test]
fn a_null_clause_prints_null_and_fails_the_rewrite() {
    let limits = classic_parser::ParserLimits {
        nesting_depth: Settings::IMAGE.native_nesting_limit,
        max_clause_count: Settings::IMAGE.boolean_clause_limit,
    };
    let query =
        classic_parser::parse("x", &analyzer("incs:0,1,1"), limits).expect("the query parses");
    assert_eq!(query_to_string(&query), "(null t0) t1 t2");
    let rewritten = super::query_text::rewrite(query, &mut super::query_text::keep_multi_term);
    assert!(
        matches!(
            rewritten,
            Err(crate::index::lucene::search::api::SearchError::NullPointer(
                _
            ))
        ),
        "{rewritten:?}"
    );
}

/// What no vector shows: an `IOException` out of `Analyzer.tokenStream`.
/// Java cannot raise one there under Oak's `LimitTokenCountAnalyzer`
/// (`initReader` and `createComponents` declare none, and the wrapper
/// reaches the tokenizer's final `setReader`, which throws none), and no
/// factory of the port does; it would sit in the same `try` as `reset()`,
/// and is answered as one. A refusal at `close()` is swallowed with
/// everything else `closeWhileHandlingException` meets.
#[test]
fn an_open_failure_is_answered_as_a_reset_one_and_close_is_swallowed() {
    use crate::index::lucene::analysis::QueryAnalysisFailure;
    use crate::index::lucene::analysis::custom::AnalysisError;
    let open = Analyzer::new(AnalyzerSettings::default()).with_custom_default(scripted_analyzer(
        Some(StreamStage::Open),
        true,
        vec![1, 1],
    ));
    let stream = open.tokens_units("x", &[u16::from(b'x')]);
    assert_eq!(stream.failure_stage, StreamStage::Open);
    let failure = stream.query_tokens().expect_err("it throws");
    assert_eq!(
        failure
            .clone()
            .query_builder_exception()
            .map(|e| e.to_string()),
        Ok(
            "java.lang.RuntimeException: Error analyzing query text | java.io.IOException: boom"
                .to_owned()
        )
    );
    assert_eq!(
        failure.flexible_parser_exception().map(|e| e.to_string()),
        Ok(
            "java.lang.RuntimeException: java.io.IOException: boom | java.io.IOException: boom"
                .to_owned()
        )
    );
    let mut closing = analyzer("fail:none:io:2").tokens_units("x", &[u16::from(b'x')]);
    closing.failure = Some(AnalysisError::Unsupported("undecidable".to_owned()));
    closing.failure_stage = StreamStage::Close;
    assert_eq!(closing.query_tokens().map(<[_]>::len), Ok(2));
    closing.failure_stage = StreamStage::IncrementToken;
    assert_eq!(
        closing.query_tokens(),
        Err(QueryAnalysisFailure::Refused(AnalysisError::Unsupported(
            "undecidable".to_owned()
        )))
    );
}
