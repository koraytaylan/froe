//! Replays `lucene-search-vectors.txt`, which `SearchVectors.java` printed
//! from the pinned image's own `IndexSearcher`: a three-segment index with
//! deletions and doc values, and for a corpus of queries every page of
//! `search` and `searchAfter`, unsorted and sorted, with Lucene's total
//! hits, documents, score bits and sort values. Also replays the `search`
//! rows of `lucene-scoring-vectors.tsv` through the searcher, in rank
//! order.

use std::collections::BTreeMap;

use super::{FieldDoc, IndexSearcher, ScoreDoc, SortField, SortType, SortValue, TopDocs};
use crate::index::lucene::search::api::{
    ConstantScoreInner, NumericBounds, Occur, Query, SearchError, Term,
};
use crate::index::lucene::search::reader::segment::MemoryDirectory;
use crate::index::lucene::search::reader::view::IndexReaderView;
use crate::index::lucene::search::scoring::basic::tests::{
    fixture, scoring_directory, search_queries,
};
use crate::index::lucene::search::scoring::multi_term::DEFAULT_MAX_CLAUSE_COUNT;
use crate::index::lucene::search::text::query_text::query_to_string;

pub(super) fn term(field: &str, text: &str) -> Term {
    Term {
        field: field.to_owned(),
        bytes: text.as_bytes().to_vec(),
    }
}

pub(super) fn text(word: &str, boost: f32) -> Query {
    Query::Term {
        term: term(":fulltext", word),
        boost,
    }
}

pub(super) fn phrase(slop: i32, words: &[&str]) -> Query {
    Query::Phrase {
        terms: words.iter().map(|word| term(":fulltext", word)).collect(),
        positions: (0..words.len() as i32).collect(),
        slop,
        boost: 1.0,
    }
}

fn multi_phrase(arrays: &[&[&str]]) -> Query {
    Query::MultiPhrase {
        field: Some(":fulltext".to_owned()),
        term_arrays: arrays
            .iter()
            .map(|words| words.iter().map(|word| term(":fulltext", word)).collect())
            .collect(),
        positions: (0..arrays.len() as i32).collect(),
        slop: 0,
        boost: 1.0,
    }
}

/// A clause: a word is a `:fulltext` term query.
pub(super) enum Clause {
    Word(&'static str),
    Query(Query),
}

pub(super) fn boolean(
    disable_coord: bool,
    msm: i32,
    boost: f32,
    clauses: Vec<(Occur, Clause)>,
) -> Query {
    Query::Boolean {
        clauses: clauses
            .into_iter()
            .map(|(occur, clause)| {
                let query = match clause {
                    Clause::Word(word) => text(word, 1.0),
                    Clause::Query(query) => query,
                };
                (query, occur)
            })
            .collect(),
        disable_coord,
        minimum_should_match: msm,
        boost,
    }
}

pub(super) fn prefix(text: &str) -> Query {
    Query::Prefix {
        prefix: term(":fulltext", text),
        boost: 1.0,
    }
}

/// `SearchVectors.queries()`, in its order.
#[expect(clippy::too_many_lines, reason = "the corpus, one query per entry")]
pub(super) fn queries() -> Vec<Query> {
    use Clause::{Query as Q, Word as W};
    use Occur::{Must, MustNot, Should};
    vec![
        text("quick", 1.0),
        text("fox", 2.5),
        Query::Term {
            term: term("full:title", "dog"),
            boost: 1.0,
        },
        text("absent", 1.0),
        phrase(0, &["quick", "fox"]),
        phrase(2, &["the", "dog"]),
        phrase(0, &["lazy"]),
        multi_phrase(&[&["the", "a"], &["dog"]]),
        multi_phrase(&[&["quack", "quirk"]]),
        Query::MatchAll { boost: 1.0 },
        boolean(
            false,
            0,
            1.0,
            vec![
                (Should, Q(Query::MatchAll { boost: 1.0 })),
                (MustNot, W("fox")),
            ],
        ),
        boolean(false, 0, 1.0, vec![(Must, W("quick")), (Must, W("fox"))]),
        boolean(
            false,
            0,
            1.0,
            vec![(Should, W("quick")), (Should, W("fox")), (Should, W("dog"))],
        ),
        boolean(
            true,
            0,
            1.0,
            vec![
                (Should, W("quick")),
                (Should, W("lazy")),
                (Should, W("sun")),
            ],
        ),
        boolean(
            false,
            0,
            1.0,
            vec![(Must, W("the")), (Should, W("brown")), (Should, W("lazy"))],
        ),
        boolean(
            false,
            0,
            1.0,
            vec![(Should, W("fox")), (MustNot, W("quick"))],
        ),
        boolean(
            false,
            2,
            1.0,
            vec![
                (Should, W("quick")),
                (Should, W("fox")),
                (Should, W("dog")),
                (Should, W("red")),
            ],
        ),
        boolean(
            false,
            0,
            1.9,
            vec![
                (Must, W("the")),
                (
                    Must,
                    Q(boolean(
                        false,
                        0,
                        0.7,
                        vec![(Should, W("quick")), (Should, W("brown"))],
                    )),
                ),
                (Should, W("dog")),
            ],
        ),
        boolean(false, 0, 3.0, vec![(Should, W("dog"))]),
        boolean(
            false,
            0,
            1.0,
            vec![(Should, W("filler")), (Should, W("quick"))],
        ),
        boolean(
            false,
            0,
            1.0,
            vec![(Should, Q(text("quick", -2.0))), (Should, W("dog"))],
        ),
        prefix("qu"),
        prefix("zeb"),
        boolean(
            false,
            0,
            1.0,
            vec![(Must, Q(prefix("zeb"))), (Must, W("the"))],
        ),
        Query::Wildcard {
            term: term(":fulltext", "?u*k"),
            boost: 1.0,
        },
        Query::Regexp {
            term: term(":fulltext", "(qu|d)[a-z]+"),
            boost: 1.0,
        },
        Query::Fuzzy {
            term: term(":fulltext", "quick"),
            max_edits: 2,
            prefix_length: 0,
            max_expansions: 50,
            transpositions: true,
            boost: 1.0,
        },
        Query::TermRange {
            field: ":fulltext".to_owned(),
            lower: Some(b"dog".to_vec()),
            upper: Some(b"lazy".to_vec()),
            include_lower: true,
            include_upper: false,
            boost: 1.0,
        },
        Query::NumericRange {
            field: "num".to_owned(),
            precision_step: 4,
            bounds: NumericBounds::Long {
                min: Some(-20_000_000),
                max: Some(20_000_000),
            },
            min_inclusive: true,
            max_inclusive: true,
            boost: 1.0,
        },
        boolean(
            false,
            0,
            1.0,
            vec![
                (
                    Should,
                    Q(Query::NumericRange {
                        field: "inum".to_owned(),
                        precision_step: 4,
                        bounds: NumericBounds::Int {
                            min: Some(2),
                            max: Some(5),
                        },
                        min_inclusive: false,
                        max_inclusive: true,
                        boost: 1.0,
                    }),
                ),
                (
                    Should,
                    Q(Query::NumericRange {
                        field: "dnum".to_owned(),
                        precision_step: 4,
                        bounds: NumericBounds::Double {
                            min: Some(-1.0),
                            max: None,
                        },
                        min_inclusive: true,
                        max_inclusive: false,
                        boost: 1.0,
                    }),
                ),
                (Should, W("quick")),
            ],
        ),
        Query::ConstantScore {
            inner: ConstantScoreInner::Query(Box::new(text("dog", 1.0))),
            boost: 3.0,
        },
        Query::ConstantScore {
            inner: ConstantScoreInner::Query(Box::new(boolean(
                false,
                0,
                1.0,
                vec![(Should, W("lazy")), (Should, W("red"))],
            ))),
            boost: 0.5,
        },
        boolean(
            false,
            0,
            1.0,
            vec![
                (Should, Q(text("quick", f32::INFINITY))),
                (Should, W("dog")),
            ],
        ),
        boolean(
            false,
            0,
            1.0,
            vec![(Must, Q(text("brown", f32::MAX))), (Should, W("fox"))],
        ),
    ]
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

pub(super) fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).expect("hex"))
        .collect()
}

fn render_value(value: &SortValue) -> String {
    match value {
        SortValue::String(None) => "null".to_owned(),
        SortValue::String(Some(bytes)) => hex(bytes),
        SortValue::Long(value) => value.to_string(),
        SortValue::Double(value) => format!("{:016x}", value.to_bits()),
    }
}

/// A hit's score as its bits, every NaN as `NaN`: which NaN an operation
/// yields is the processor's (amd64 makes `0xffc00000`, aarch64
/// `0x7fc00000`), and Oak prints any NaN as `NaN`.
fn render_score(score: f32) -> String {
    if score.is_nan() {
        "NaN".to_owned()
    } else {
        format!("{:08x}", score.to_bits())
    }
}

/// `expected` with every NaN score written as [`render_score`] writes it.
fn normalize_nan(expected: &str) -> String {
    let Some((total, hits)) = expected.split_once('\t') else {
        return expected.to_owned();
    };
    if hits == "-" {
        return expected.to_owned();
    }
    let hits: Vec<String> = hits
        .split(',')
        .map(|hit| {
            let (doc, rest) = hit.split_once('=').expect("doc=score");
            let (bits, values) = rest.split_at(8);
            let score = f32::from_bits(u32::from_str_radix(bits, 16).expect("score bits"));
            format!("{doc}={}{values}", render_score(score))
        })
        .collect();
    format!("{total}\t{}", hits.join(","))
}

fn render_hit(doc: i32, score: f32, fields: Option<&[SortValue]>) -> String {
    let mut out = format!("{doc}={}", render_score(score));
    if let Some(fields) = fields {
        let values: Vec<String> = fields.iter().map(render_value).collect();
        out.push('/');
        out.push_str(&values.join("|"));
    }
    out
}

fn render<T>(result: Result<TopDocs<T>, SearchError>, hit: impl Fn(&T) -> String) -> String {
    match result {
        Ok(top) => {
            let hits: Vec<String> = top.score_docs.iter().map(hit).collect();
            let hits = if hits.is_empty() {
                "-".to_owned()
            } else {
                hits.join(",")
            };
            format!("{}\t{hits}", top.total_hits)
        }
        Err(SearchError::TypeMismatch(message)) => format!("!IllegalStateException: {message}"),
        Err(SearchError::Corrupt(message)) if message.starts_with("searcher misuse: ") => {
            format!("!{}", &message["searcher misuse: ".len()..])
        }
        Err(error) => format!("!froe: {error}"),
    }
}

fn parse_sort(description: &str) -> Vec<SortField> {
    description
        .split(", ")
        .map(|field| {
            let parts: Vec<&str> = field.split(' ').collect();
            let sort_type = match parts[1] {
                "STRING" => SortType::String,
                "LONG" => SortType::Long,
                "DOUBLE" => SortType::Double,
                other => panic!("sort type {other}"),
            };
            SortField {
                field: parts[0].to_owned(),
                sort_type,
                reverse: parts[2] == "desc",
            }
        })
        .collect()
}

fn parse_score_doc(text: &str) -> ScoreDoc {
    let (doc, score) = text.split_once('=').expect("doc=score");
    ScoreDoc {
        doc: doc.parse().expect("a doc"),
        score: f32::from_bits(u32::from_str_radix(score, 16).expect("score bits")),
    }
}

fn parse_field_doc(text: &str, sort: &[SortField]) -> FieldDoc {
    let (hit, values) = text.split_once('/').expect("sort values");
    let ScoreDoc { doc, score } = parse_score_doc(hit);
    let fields = values
        .split('|')
        .zip(sort)
        .map(|(value, field)| match field.sort_type {
            SortType::String if value == "null" => SortValue::String(None),
            SortType::String => SortValue::String(Some(unhex(value))),
            SortType::Long => SortValue::Long(value.parse().expect("a long")),
            SortType::Double => SortValue::Double(f64::from_bits(
                u64::from_str_radix(value, 16).expect("double bits"),
            )),
        })
        .collect();
    FieldDoc { doc, score, fields }
}

#[test]
fn every_page_matches_lucene() {
    let vectors = fixture("lucene-search-vectors.txt");
    let mut directory = MemoryDirectory::default();
    for line in vectors.lines().filter(|line| line.starts_with("index\t")) {
        let mut fields = line.split('\t').skip(1);
        let name = fields.next().expect("a name");
        let bytes = unhex(fields.next().expect("bytes"));
        directory.files.insert(name.to_owned(), bytes);
    }
    let reader = IndexReaderView::open(&directory)
        .expect("the index opens")
        .expect("a commit");
    let searcher = IndexSearcher::new(&reader, DEFAULT_MAX_CLAUSE_COUNT);
    let queries = queries();
    let mut sorts: BTreeMap<String, Vec<SortField>> = BTreeMap::new();
    let mut pages = 0;
    for line in vectors.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields[0] {
            "sort" => {
                sorts.insert(fields[1].to_owned(), parse_sort(fields[2]));
            }
            "query" => {
                let query = &queries[fields[1].parse::<usize>().expect("a query id")];
                assert_eq!(query_to_string(query), fields[2], "query {}", fields[1]);
            }
            "page" => {
                pages += 1;
                let query = &queries[fields[1].parse::<usize>().expect("a query id")];
                let n: i32 = fields[3].parse().expect("n");
                let after = fields[4];
                let expected = normalize_nan(&fields[5..].join("\t"));
                let actual = if fields[2] == "-" {
                    let after = (after != "-").then(|| parse_score_doc(after));
                    render(searcher.search(query, after.as_ref(), n), |hit| {
                        render_hit(hit.doc, hit.score, None)
                    })
                } else {
                    let sort = &sorts[fields[2]];
                    let after = (after != "-").then(|| parse_field_doc(after, sort));
                    render(
                        searcher.search_sorted(query, after.as_ref(), n, sort),
                        |hit| render_hit(hit.doc, hit.score, Some(&hit.fields)),
                    )
                };
                assert_eq!(actual, expected, "{line}");
            }
            _ => {}
        }
    }
    assert!(pages > 400, "{pages} pages");
}

#[test]
fn the_scoring_index_ranks_as_lucene() {
    let directory = scoring_directory();
    let reader = IndexReaderView::open(&directory)
        .expect("the index opens")
        .expect("a commit");
    let searcher = IndexSearcher::new(&reader, DEFAULT_MAX_CLAUSE_COUNT);
    let rows: Vec<String> = fixture("lucene-scoring-vectors.tsv")
        .lines()
        .filter_map(|line| line.strip_prefix("search\t"))
        .map(|row| row.split('\t').nth(1).expect("hits").to_owned())
        .collect();
    let queries = search_queries();
    assert_eq!(rows.len(), queries.len());
    for (expected, query) in rows.iter().zip(&queries) {
        let top = searcher.search(query, None, 100).expect("a search");
        let actual: Vec<String> = top
            .score_docs
            .iter()
            .map(|hit| render_hit(hit.doc, hit.score, None))
            .collect();
        let expected = if expected == "-" { "" } else { expected };
        assert_eq!(actual.join(","), expected, "{}", query_to_string(query));
    }
}

#[test]
fn leaves_are_found_by_global_document() {
    let directory = scoring_directory();
    let reader = IndexReaderView::open(&directory)
        .expect("the index opens")
        .expect("a commit");
    let searcher = IndexSearcher::new(&reader, DEFAULT_MAX_CLAUSE_COUNT);
    let found = |doc| {
        searcher
            .leaf_of(doc)
            .map(|(leaf, local)| (leaf.ord(), local))
    };
    assert_eq!(found(0), Some((0, 0)));
    assert_eq!(found(6), Some((0, 6)));
    assert_eq!(found(7), Some((1, 0)));
    assert_eq!(found(13), Some((1, 6)));
    assert_eq!(found(14), None);
    assert_eq!(found(-1), None);
}
