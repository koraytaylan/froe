//! The span extractor's tests.

use super::*;

fn key(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn tokens(words: &str) -> Vec<Token> {
    let mut offset = 0;
    words
        .split(' ')
        .map(|word| {
            let start = offset;
            offset += word.len() as i32 + 1;
            Token {
                term: word.to_owned(),
                term_utf16: word.encode_utf16().collect(),
                position_increment: 1,
                start_offset: start,
                end_offset: start + word.len() as i32,
                token_type: "<ALPHANUM>".to_owned(),
                payload: None,
            }
        })
        .collect()
}

fn term(text: &str) -> Term {
    Term {
        field: ":fulltext".to_owned(),
        bytes: text.as_bytes().to_vec(),
    }
}

fn spans_of(query: &SpanQuery, words: &str) -> Vec<(i32, i32)> {
    let index = MemoryIndex::new(&tokens(words));
    let mut spans = Spans::of(query, &index);
    let mut found = Vec::new();
    while spans.next() {
        found.push((spans.start(), spans.end()));
    }
    found
}

fn near(words: &[&str], slop: i32, in_order: bool) -> SpanQuery {
    SpanQuery::Near {
        clauses: words
            .iter()
            .map(|word| SpanQuery::Term(word.as_bytes().to_vec()))
            .collect(),
        slop,
        in_order,
    }
}

fn no_rewrite(
    _: &Query,
    _: &dyn crate::index::lucene::search::api::LeafReaderView,
) -> Result<Query, SearchError> {
    Err(SearchError::NotBuilt("test"))
}

// The span expectations are what Lucene 4.7.2's `SpanNearQuery` spans
// over a `MemoryIndex` (the image's `oak-lucene` bundle) return for the
// same whitespace-split texts: the `spans` rows of
// `crates/froe-cli/tests/interop/judge/HighlightVectors.java`.
#[test]
fn ordered_spans_find_the_shortest_matches() {
    let text = "a b a b c a x b";
    assert_eq!(
        spans_of(&near(&["a", "b"], 0, true), text),
        vec![(0, 2), (2, 4)]
    );
    // Slop 1 also takes "a x b".
    assert_eq!(
        spans_of(&near(&["a", "b"], 1, true), text),
        vec![(0, 2), (2, 4), (5, 8)]
    );
    assert_eq!(spans_of(&near(&["a", "z"], 3, true), text), vec![]);
    assert_eq!(
        spans_of(&near(&["a", "a"], 0, true), "a a a"),
        vec![(0, 2), (1, 3)]
    );
}

#[test]
fn unordered_spans_match_either_order_within_slop() {
    let text = "b a x a b";
    assert_eq!(
        spans_of(&near(&["a", "b"], 0, false), text),
        vec![(0, 2), (3, 5)]
    );
    assert_eq!(
        spans_of(&near(&["a", "b"], 1, false), text),
        vec![(0, 2), (3, 5)]
    );
    assert_eq!(
        spans_of(&near(&["a", "b", "c"], 2, false), "a b c a b c b a"),
        vec![(0, 3), (1, 4), (2, 5), (3, 6), (4, 8), (5, 8)]
    );
    assert_eq!(
        spans_of(&near(&["a", "b", "c"], 1, true), "c b a x a b"),
        vec![]
    );
}

#[test]
fn or_spans_merge_in_position_order() {
    let query = SpanQuery::Or(vec![
        SpanQuery::Term(b"b".to_vec()),
        SpanQuery::Term(b"a".to_vec()),
        SpanQuery::Term(b"q".to_vec()),
    ]);
    assert_eq!(spans_of(&query, "a b c a"), vec![(0, 1), (1, 2), (3, 4)]);
    assert_eq!(spans_of(&SpanQuery::Or(Vec::new()), "a"), vec![]);
}

#[test]
fn phrase_slop_adds_the_largest_gap() {
    assert_eq!(phrase_slop(0, &[0, 1, 2]), 0);
    assert_eq!(phrase_slop(0, &[0, 2]), 2);
    assert_eq!(phrase_slop(1, &[0, 3, 4, 6]), 4);
    assert_eq!(phrase_slop(2, &[]), 2);
}

#[test]
fn terms_queries_and_phrases_extract_weights_and_spans() {
    let query = Query::Boolean {
        clauses: vec![
            (
                Query::Phrase {
                    terms: vec![term("quick"), term("fox")],
                    positions: vec![0, 1],
                    slop: 0,
                    boost: 2.0,
                },
                Occur::Must,
            ),
            (
                Query::Term {
                    term: term("dog"),
                    boost: 0.5,
                },
                Occur::Should,
            ),
            (
                Query::Term {
                    term: term("cat"),
                    boost: 1.0,
                },
                Occur::MustNot,
            ),
        ],
        disable_coord: false,
        minimum_should_match: 0,
        boost: 1.0,
    };
    let tokens = tokens("the quick fox saw a quick dog and a cat fox");
    let extraction = extract(&query, &tokens, None, &mut no_rewrite).expect("extracts");
    assert_eq!(extraction.cached, Some(tokens.len()));
    let terms = extraction.terms;
    assert_eq!(terms.len(), 3);
    let quick = &terms[&key("quick")];
    assert!(quick.position_sensitive);
    assert_eq!(quick.weight, 2.0);
    assert_eq!(quick.spans, vec![(1, 2)]);
    assert_eq!(terms[&key("fox")].spans, vec![(1, 2)]);
    assert!(!terms[&key("dog")].position_sensitive);
    assert_eq!(terms[&key("dog")].weight, 0.5);
    assert!(!terms.contains_key(&key("cat")));
}

#[test]
fn a_term_query_keeps_a_phrase_term_position_insensitive() {
    let phrase = Query::Phrase {
        terms: vec![term("a"), term("b")],
        positions: vec![0, 1],
        slop: 0,
        boost: 3.0,
    };
    let a = Query::Term {
        term: term("a"),
        boost: 1.5,
    };
    let tokens = tokens("a b a");
    let boolean = |clauses: Vec<Query>| Query::Boolean {
        clauses: clauses.into_iter().map(|q| (q, Occur::Should)).collect(),
        disable_coord: false,
        minimum_should_match: 0,
        boost: 1.0,
    };
    // Term first: the phrase adds spans but keeps its weight and its
    // insensitivity.
    let terms = extract(
        &boolean(vec![a.clone(), phrase.clone()]),
        &tokens,
        None,
        &mut no_rewrite,
    )
    .expect("extracts")
    .terms;
    assert_eq!(terms[&key("a")].weight, 1.5);
    assert!(!terms[&key("a")].position_sensitive);
    assert_eq!(terms[&key("a")].spans, vec![(0, 1)]);
    // Phrase first: the term query replaces it whole.
    let terms = extract(&boolean(vec![phrase, a]), &tokens, None, &mut no_rewrite)
        .expect("extracts")
        .terms;
    assert_eq!(terms[&key("a")].weight, 1.5);
    assert!(!terms[&key("a")].position_sensitive);
    assert!(terms[&key("a")].spans.is_empty());
    assert!(terms[&key("b")].position_sensitive);
}

#[test]
fn multi_phrase_becomes_a_near_of_ors_with_gaps_in_the_slop() {
    let Some(SpanQuery::Near {
        clauses,
        slop,
        in_order,
    }) = multi_phrase_spans(
        &[vec![term("a"), term("b")], vec![term("c")], vec![term("d")]],
        &[0, 3, 0],
        0,
    )
    .expect("valid positions")
    else {
        panic!("a near query");
    };
    assert_eq!(clauses.len(), 2);
    // Positions 1 and 2 are gaps; the order stays exact (slop 0).
    assert_eq!(slop, 2);
    assert!(in_order);
    // The image's texts (`CompatVectors.java`, `multi_phrase`).
    let runtime = |positions: &[i32]| {
        let arrays = vec![vec![term("a")]; positions.len()];
        match multi_phrase_spans(&arrays, positions, 0) {
            Err(HighlightError::Runtime { class, message }) => format!("{class}: {message}"),
            _ => panic!("not a runtime exception"),
        }
    };
    assert_eq!(
        runtime(&[-1]),
        "java.lang.ArrayIndexOutOfBoundsException: Index -1 out of bounds for length 0"
    );
    assert_eq!(runtime(&[-5]), "java.lang.NegativeArraySizeException: -4");
    assert_eq!(
        runtime(&[i32::MAX]),
        "java.lang.NegativeArraySizeException: -2147483648"
    );
    assert_eq!(
        runtime(&[3, -2]),
        "java.lang.ArrayIndexOutOfBoundsException: Index -2 out of bounds for length 4"
    );
    assert!(
        multi_phrase_spans(&[], &[], 0)
            .expect("no positions")
            .is_none()
    );
}

#[test]
fn term_and_filter_queries_build_no_index() {
    let query = Query::ConstantScore {
        inner: ConstantScoreInner::MultiTermFilter(Box::new(Query::Prefix {
            prefix: term("f"),
            boost: 1.0,
        })),
        boost: 1.0,
    };
    let extraction = extract(&query, &tokens("fox"), None, &mut no_rewrite).expect("extracts");
    assert!(extraction.terms.is_empty());
    assert_eq!(extraction.cached, None);
    let all = extract(
        &Query::MatchAll { boost: 1.0 },
        &tokens("fox"),
        None,
        &mut no_rewrite,
    )
    .expect("extracts");
    assert_eq!(all.cached, Some(1));
}
