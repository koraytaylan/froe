//! Replays the `search` rows of `lucene-scoring-vectors.tsv`, which
//! `ScoringVectors.java` printed from Lucene's own `IndexSearcher` inside
//! the pinned image, over the two-segment index of
//! `lucene-scoring-index.txt` (document 3 deleted): every document each
//! query matches, with its score's bits. The queries are built as that
//! class builds them, and each one's `toString()` must be the row's.
//!
//! The term, phrase (exact and sloppy), match-all, constant-score and
//! conjunction rows are this module's; the Boolean rows run through
//! `scoring::boolean` over these weights, in the order `IndexSearcher`
//! asks (`!scoresDocsOutOfOrder()`), and are checked per document here
//! (their collection order and ties are the searcher's, task 1348).

use std::collections::BTreeMap;

use super::{
    ConstantInner, ConstantWeight, LeafFilter, MatchAllWeight, PhraseWeight, TermWeight,
    explanation_to_string, multi_term_doc_id_set,
};
use crate::index::lucene::codec::field_infos::FieldInfo;
use crate::index::lucene::search::api::{
    BinaryValues, ConstantScoreInner, DocIdSetIterator, Explanation, LeafReaderView, NO_MORE_DOCS,
    NumericValues, Occur, Postings, PostingsFlags, Query, SearchError, SeekStatus, SortedSetValues,
    SortedValues, Term, TermsEnum, Weight,
};
use crate::index::lucene::search::reader::segment::MemoryDirectory;
use crate::index::lucene::search::reader::view::IndexReaderView;
use crate::index::lucene::search::scoring::boolean::BooleanWeight;
use crate::index::lucene::search::scoring::similarity::normalization::normalization_norm;
use crate::index::lucene::search::text::query_text::query_to_string;
use crate::index::lucene::segment_reader::StoredDocument;

pub(in crate::index::lucene::search::scoring) fn fixture(name: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read_to_string(&path).expect("a fixture")
}

/// The scoring index, file by file.
pub(in crate::index::lucene::search::scoring) fn scoring_directory() -> MemoryDirectory {
    let mut directory = MemoryDirectory::default();
    for line in fixture("lucene-scoring-index.txt").lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let (name, hex) = line.split_once('\t').expect("name and bytes");
        let bytes = (0..hex.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).expect("hex"))
            .collect();
        directory.files.insert(name.to_owned(), bytes);
    }
    directory
}

fn term(field: &str, text: &str) -> Term {
    Term {
        field: field.into(),
        bytes: text.as_bytes().to_vec(),
    }
}

fn term_query(field: &str, text: &str, boost: f32) -> Query {
    Query::Term {
        term: term(field, text),
        boost,
    }
}

fn phrase(slop: i32, words: &[&str]) -> Query {
    Query::Phrase {
        terms: words.iter().map(|word| term(":fulltext", word)).collect(),
        positions: (0..words.len() as i32).collect(),
        slop,
        boost: 1.0,
    }
}

fn boolean(disable_coord: bool, clauses: &[(Occur, &str)]) -> Query {
    Query::Boolean {
        clauses: clauses
            .iter()
            .map(|(occur, word)| (term_query(":fulltext", word, 1.0), *occur))
            .collect(),
        disable_coord,
        minimum_should_match: 0,
        boost: 1.0,
    }
}

/// `ScoringVectors.search()`'s queries, in its order.
pub(in crate::index::lucene::search::scoring) fn search_queries() -> Vec<Query> {
    use Occur::{Must, MustNot, Should};
    let mut nested = boolean(false, &[(Must, "the"), (Should, "dog")]);
    let Query::Boolean {
        clauses,
        boost: nested_boost,
        ..
    } = &mut nested
    else {
        unreachable!()
    };
    let mut inner = boolean(false, &[(Should, "quick"), (Should, "brown")]);
    if let Query::Boolean { boost, .. } = &mut inner {
        *boost = 0.7;
    }
    clauses.push((inner, Must));
    *nested_boost = 1.9;
    vec![
        term_query(":fulltext", "quick", 1.0),
        term_query(":fulltext", "fox", 2.5),
        term_query("full:title", "dog", 1.0),
        term_query(":fulltext", "absent", 1.0),
        phrase(0, &["quick", "fox"]),
        phrase(0, &["brown", "dog"]),
        phrase(2, &["quick", "fox"]),
        phrase(3, &["fox", "quick"]),
        phrase(0, &["the", "quick", "brown"]),
        Query::MatchAll { boost: 1.0 },
        Query::ConstantScore {
            inner: ConstantScoreInner::Query(Box::new(term_query(":fulltext", "dog", 1.0))),
            boost: 3.0,
        },
        boolean(false, &[(Must, "quick"), (Must, "fox")]),
        boolean(
            false,
            &[(Should, "quick"), (Should, "fox"), (Should, "dog")],
        ),
        boolean(true, &[(Should, "quick"), (Should, "fox"), (Should, "dog")]),
        boolean(
            false,
            &[(Must, "quick"), (Should, "brown"), (Should, "lazy")],
        ),
        boolean(false, &[(Must, "fox"), (MustNot, "quick")]),
        boolean(false, &[(Should, "fox"), (MustNot, "quick")]),
        nested,
        Query::Boolean {
            clauses: vec![
                (Query::MatchAll { boost: 1.0 }, Should),
                (term_query(":fulltext", "fox", 1.0), MustNot),
            ],
            disable_coord: false,
            minimum_should_match: 0,
            boost: 1.0,
        },
        Query::Boolean {
            clauses: vec![
                (phrase(0, &["quick", "fox"]), Should),
                (term_query("full:title", "brown", 1.0), Should),
                (term_query(":fulltext", "lazy", 1.0), Should),
            ],
            disable_coord: false,
            minimum_should_match: 2,
            boost: 1.0,
        },
    ]
}

/// `query.createWeight(searcher)` for the classes the rows use.
fn create_weight<'r>(reader: &'r IndexReaderView<'_>, query: &Query) -> Box<dyn Weight + 'r> {
    let text = query_to_string(query);
    match query {
        Query::Term { term, boost } => {
            Box::new(TermWeight::new(reader, term, *boost, text).expect("a term weight"))
        }
        Query::Phrase {
            terms,
            positions,
            slop,
            boost,
        } => Box::new(
            PhraseWeight::phrase(reader, terms, positions, *slop, *boost, text)
                .expect("a phrase weight"),
        ),
        Query::MultiPhrase {
            field,
            term_arrays,
            positions,
            slop,
            boost,
        } => Box::new(
            PhraseWeight::multi_phrase(
                reader,
                field.as_ref().expect("a field"),
                term_arrays,
                positions,
                *slop,
                *boost,
                text,
            )
            .expect("a multi-phrase weight"),
        ),
        Query::MatchAll { boost } => Box::new(MatchAllWeight::new(*boost)),
        Query::ConstantScore {
            inner: ConstantScoreInner::Query(inner),
            boost,
        } => Box::new(ConstantWeight::new(
            ConstantInner::Query(create_weight(reader, inner)),
            *boost,
            text,
        )),
        Query::Boolean {
            clauses,
            disable_coord,
            minimum_should_match,
            boost,
        } => Box::new(
            BooleanWeight::new(
                clauses,
                *disable_coord,
                *minimum_should_match,
                *boost,
                &mut |clause| Ok(create_weight(reader, clause)),
            )
            .expect("a Boolean weight"),
        ),
        other => panic!("no weight for {other:?} in these tests"),
    }
}

/// `createNormalizedWeight`.
fn normalized<'r>(reader: &'r IndexReaderView<'_>, query: &Query) -> Box<dyn Weight + 'r> {
    let mut weight = create_weight(reader, query);
    let norm = normalization_norm(weight.value_for_normalization());
    weight.normalize(norm, 1.0);
    weight
}

/// Every document the weight scores, global id to score, each leaf's
/// scorer asked as `IndexSearcher.search` asks it.
fn scores(reader: &IndexReaderView<'_>, weight: &dyn Weight) -> BTreeMap<i32, f32> {
    let in_order = !weight.scores_out_of_order();
    let mut found = BTreeMap::new();
    for leaf in reader.leaves() {
        let Some(mut scorer) = weight.scorer(&leaf, in_order, true).expect("a scorer") else {
            continue;
        };
        loop {
            let doc = scorer.next_doc().expect("next_doc");
            if doc == NO_MORE_DOCS {
                break;
            }
            let score = scorer.score().expect("a score");
            assert!(
                found.insert(leaf.doc_base() + doc, score).is_none(),
                "document {doc} twice"
            );
        }
    }
    found
}

fn expected_scores(ranked: &str) -> BTreeMap<i32, f32> {
    if ranked == "-" {
        return BTreeMap::new();
    }
    ranked
        .split(',')
        .map(|hit| {
            let (doc, bits) = hit.split_once('=').expect("doc=score");
            let bits = u32::from_str_radix(bits, 16).expect("score bits");
            (doc.parse().expect("doc"), f32::from_bits(bits))
        })
        .collect()
}

fn render(scores: &BTreeMap<i32, f32>) -> String {
    scores
        .iter()
        .map(|(doc, score)| format!("{doc}={:08x}", score.to_bits()))
        .collect::<Vec<_>>()
        .join(",")
}

#[test]
fn every_search_row_scores_bit_for_bit() {
    let directory = scoring_directory();
    let reader = IndexReaderView::open(&directory)
        .expect("the index opens")
        .expect("a commit");
    let rows: Vec<(String, String)> = fixture("lucene-scoring-vectors.tsv")
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            (fields.next() == Some("search")).then(|| {
                (
                    fields.next().expect("query").to_owned(),
                    fields.next().expect("hits").to_owned(),
                )
            })
        })
        .collect();
    let queries = search_queries();
    assert_eq!(rows.len(), queries.len());
    for ((text, ranked), query) in rows.iter().zip(&queries) {
        let printed = query_to_string(query);
        let coord_disabled = matches!(
            query,
            Query::Boolean {
                disable_coord: true,
                ..
            }
        );
        let printed = if coord_disabled {
            format!("coord-disabled {printed}")
        } else {
            printed
        };
        assert_eq!(&printed, text);
        let weight = normalized(&reader, query);
        let actual = scores(&reader, weight.as_ref());
        assert_eq!(
            render(&actual),
            render(&expected_scores(ranked)),
            "query {text}"
        );
        // `explain` reaches the same value for every leaf query.
        if !matches!(query, Query::Boolean { .. }) {
            for leaf in reader.leaves() {
                for doc in 0..leaf.max_doc() {
                    let explained = weight.explain(&leaf, doc).expect("explain");
                    let global = leaf.doc_base() + doc;
                    match actual.get(&global) {
                        Some(score) => assert_eq!(
                            explained.value.to_bits(),
                            score.to_bits(),
                            "{text} explains {global}"
                        ),
                        None if leaf.is_live(doc) => {
                            assert_eq!(explained.matched, Some(false), "{text} at {global}");
                        }
                        None => {}
                    }
                }
            }
        }
    }
}

#[test]
fn a_term_explanation_is_lucenes_tree() {
    let directory = scoring_directory();
    let reader = IndexReaderView::open(&directory)
        .expect("opens")
        .expect("a commit");
    let weight = normalized(&reader, &term_query(":fulltext", "fox", 2.5));
    let leaf = reader.leaf(0).expect("a leaf");
    let explained = weight.explain(&leaf, 1).expect("explain");
    // Document 1 is "quick quick quick fox": one occurrence, four terms
    // (norm 0.5), fox in 8 of the 14 documents. A lone term query's
    // query weight normalizes to exactly 1, so `explainScore` answers the
    // field weight alone. The value is the vector's (`3f388dfa`).
    assert_eq!(explained.value.to_bits(), 0x3f38_8dfa);
    assert_eq!(
        explanation_to_string(&explained),
        "0.7209164 = (MATCH) weight(:fulltext:fox^2.5 in 1) [DefaultSimilarity], result of:\n\
         \x20 0.7209164 = fieldWeight in 1, product of:\n\
         \x20   1.0 = tf(freq=1.0), with freq of:\n\
         \x20     1.0 = termFreq=1.0\n\
         \x20   1.4418328 = idf(docFreq=8, maxDocs=14)\n\
         \x20   0.5 = fieldNorm(doc=1)\n"
    );
    let missing = weight.explain(&leaf, 2).expect("explain");
    assert_eq!(
        explanation_to_string(&missing),
        "0.0 = (NON-MATCH) no matching term\n"
    );
}

/// A fake term's documents, each with its positions.
type FakeDocuments = Vec<(i32, Vec<i32>)>;

/// A fake term as written: its text, and each document with positions.
type FakeTerm<'a> = (&'a str, &'a [(i32, &'a [i32])]);

/// A one-field leaf whose terms come from [`TermsEnum`] fakes, so
/// [`LeafReaderView::term_postings`] runs its default.
struct FakeLeaf {
    /// `(term, [(doc, positions)])`.
    terms: Vec<(String, FakeDocuments)>,
    positions: bool,
    max_doc: i32,
}

impl FakeLeaf {
    /// `terms` as `(text, [(doc, positions)])`.
    fn new(terms: &[FakeTerm<'_>]) -> Self {
        Self {
            terms: terms
                .iter()
                .map(|(text, documents)| {
                    let documents = documents
                        .iter()
                        .map(|(doc, positions)| (*doc, positions.to_vec()))
                        .collect();
                    ((*text).to_owned(), documents)
                })
                .collect(),
            positions: true,
            max_doc: 8,
        }
    }

    /// The whitespace-tokenized `texts`, one document each.
    fn of_texts(texts: &[&str]) -> Self {
        let mut terms: Vec<(String, FakeDocuments)> = Vec::new();
        for (doc, text) in texts.iter().enumerate() {
            for (position, word) in text.split(' ').enumerate() {
                let at = if let Some(at) = terms.iter().position(|(known, _)| known == word) {
                    at
                } else {
                    terms.push((word.to_owned(), Vec::new()));
                    terms.len() - 1
                };
                let documents = &mut terms[at].1;
                if documents.last().map(|entry| entry.0) != Some(doc as i32) {
                    documents.push((doc as i32, Vec::new()));
                }
                documents
                    .last_mut()
                    .expect("a document")
                    .1
                    .push(position as i32);
            }
        }
        Self {
            terms,
            positions: true,
            max_doc: texts.len() as i32,
        }
    }
}

struct FakeTerms<'a> {
    leaf: &'a FakeLeaf,
    at: Option<usize>,
}

impl TermsEnum for FakeTerms<'_> {
    fn seek_exact(&mut self, term: &[u8]) -> Result<bool, SearchError> {
        self.at = self
            .leaf
            .terms
            .iter()
            .position(|(text, _)| text.as_bytes() == term);
        Ok(self.at.is_some())
    }
    fn seek_ceil(&mut self, _term: &[u8]) -> Result<SeekStatus, SearchError> {
        unimplemented!()
    }
    fn next(&mut self) -> Result<Option<&[u8]>, SearchError> {
        unimplemented!()
    }
    fn term(&self) -> &[u8] {
        self.leaf.terms[self.at.expect("positioned")].0.as_bytes()
    }
    fn doc_freq(&self) -> i32 {
        self.leaf.terms[self.at.expect("positioned")].1.len() as i32
    }
    fn total_term_freq(&self) -> i64 {
        -1
    }
    fn postings(&self, flags: PostingsFlags) -> Result<Box<dyn Postings + '_>, SearchError> {
        let (text, documents) = &self.leaf.terms[self.at.expect("positioned")];
        if flags >= PostingsFlags::Positions && !self.leaf.positions {
            return Err(SearchError::NoPositions(format!(
                "field \"f\" was indexed without position data; cannot run PhraseQuery \
                 (term={text})"
            )));
        }
        Ok(Box::new(FakePostings {
            documents,
            at: -1,
            next_position: 0,
        }))
    }
}

struct FakePostings<'a> {
    documents: &'a [(i32, Vec<i32>)],
    at: isize,
    next_position: usize,
}

impl DocIdSetIterator for FakePostings<'_> {
    fn doc_id(&self) -> i32 {
        match usize::try_from(self.at) {
            Err(_) => -1,
            Ok(at) => self.documents.get(at).map_or(NO_MORE_DOCS, |entry| entry.0),
        }
    }
    fn next_doc(&mut self) -> Result<i32, SearchError> {
        self.at += 1;
        self.next_position = 0;
        Ok(self.doc_id())
    }
    fn advance(&mut self, target: i32) -> Result<i32, SearchError> {
        loop {
            let doc = self.next_doc()?;
            if doc >= target {
                return Ok(doc);
            }
        }
    }
    fn cost(&self) -> i64 {
        self.documents.len() as i64
    }
}

impl Postings for FakePostings<'_> {
    fn freq(&self) -> i32 {
        self.documents[self.at as usize].1.len() as i32
    }
    fn next_position(&mut self) -> Result<i32, SearchError> {
        let position = self.documents[self.at as usize].1[self.next_position];
        self.next_position += 1;
        Ok(position)
    }
    fn start_offset(&self) -> i32 {
        -1
    }
    fn end_offset(&self) -> i32 {
        -1
    }
}

impl LeafReaderView for FakeLeaf {
    fn max_doc(&self) -> i32 {
        self.max_doc
    }
    fn doc_base(&self) -> i32 {
        0
    }
    fn is_live(&self, _doc: i32) -> bool {
        true
    }
    fn field(&self, _name: &str) -> Option<&FieldInfo> {
        None
    }
    fn terms(&self, field: &str) -> Result<Option<Box<dyn TermsEnum + '_>>, SearchError> {
        Ok((field == "f").then(|| {
            Box::new(FakeTerms {
                leaf: self,
                at: None,
            }) as _
        }))
    }
    fn norms(&self, _field: &str) -> Result<Option<Box<dyn NumericValues + '_>>, SearchError> {
        Ok(None)
    }
    fn numeric_doc_values(
        &self,
        _field: &str,
    ) -> Result<Option<Box<dyn NumericValues + '_>>, SearchError> {
        Ok(None)
    }
    fn binary_doc_values(
        &self,
        _field: &str,
    ) -> Result<Option<Box<dyn BinaryValues + '_>>, SearchError> {
        Ok(None)
    }
    fn sorted_doc_values(
        &self,
        _field: &str,
    ) -> Result<Option<Box<dyn SortedValues + '_>>, SearchError> {
        Ok(None)
    }
    fn sorted_set_doc_values(
        &self,
        _field: &str,
    ) -> Result<Option<Box<dyn SortedSetValues + '_>>, SearchError> {
        Ok(None)
    }
    fn document(&self, _doc: i32) -> Result<StoredDocument, SearchError> {
        Err(SearchError::NotBuilt("no stored fields in the fake leaf"))
    }
}

/// A phrase weight over the scoring index, scored over a fake leaf.
fn fake_phrase(reader: &IndexReaderView<'_>, arrays: &[&[&str]], slop: i32) -> PhraseWeight {
    let positions: Vec<i32> = (0..arrays.len() as i32).collect();
    fake_phrase_at(reader, arrays, &positions, slop)
}

/// The same with the arrays at `positions`.
fn fake_phrase_at(
    reader: &IndexReaderView<'_>,
    arrays: &[&[&str]],
    positions: &[i32],
    slop: i32,
) -> PhraseWeight {
    let term_arrays: Vec<Vec<Term>> = arrays
        .iter()
        .map(|array| array.iter().map(|word| term("f", word)).collect())
        .collect();
    let mut weight = PhraseWeight::multi_phrase(
        reader,
        &crate::java_text::JavaText::from("f"),
        &term_arrays,
        positions,
        slop,
        1.0,
        String::new(),
    )
    .expect("a weight");
    weight.normalize(1.0, 1.0);
    weight
}

/// The `(doc, freq)` the phrase scorer finds over `leaf`.
fn frequencies(weight: &PhraseWeight, leaf: &FakeLeaf) -> Vec<(i32, i32)> {
    let mut scorer = weight
        .scorer(leaf, true, true)
        .expect("scorer")
        .expect("some");
    let mut found = Vec::new();
    while scorer.next_doc().expect("next") != NO_MORE_DOCS {
        found.push((scorer.doc_id(), scorer.freq()));
    }
    found
}

#[test]
fn a_phrase_over_a_field_without_positions_fails_as_lucene() {
    let directory = scoring_directory();
    let reader = IndexReaderView::open(&directory)
        .expect("opens")
        .expect("a commit");
    let mut leaf = FakeLeaf::new(&[("a", &[(0, &[0])]), ("b", &[(0, &[1])])]);
    leaf.positions = false;
    let weight = fake_phrase(&reader, &[&["a"], &["b"]], 0);
    match weight.scorer(&leaf, true, true) {
        Err(SearchError::NoPositions(message)) => assert_eq!(
            message,
            "field \"f\" was indexed without position data; cannot run PhraseQuery (term=a)"
        ),
        Err(other) => panic!("{other}"),
        Ok(_) => panic!("a phrase scorer without positions"),
    }
    // A term absent from the leaf ends the scorer first.
    let weight = fake_phrase(&reader, &[&["z"], &["a"]], 0);
    assert!(
        weight
            .scorer(&leaf, true, true)
            .expect("no error")
            .is_none()
    );
}

#[test]
fn exact_and_union_phrases_count_their_occurrences() {
    let directory = scoring_directory();
    let reader = IndexReaderView::open(&directory)
        .expect("opens")
        .expect("a commit");
    let leaf = FakeLeaf::new(&[
        ("a", &[(1, &[0, 4, 9]), (2, &[3]), (5, &[0])]),
        ("b", &[(1, &[1, 5, 7]), (2, &[0]), (5, &[2])]),
        ("c", &[(1, &[2, 6]), (2, &[1]), (5, &[1])]),
    ]);
    // "a b": document 1 at 0 and 4.
    assert_eq!(
        frequencies(&fake_phrase(&reader, &[&["a"], &["b"]], 0), &leaf),
        [(1, 2)]
    );
    // "a b c": document 1 at 0 and 4 — the middle-term pass.
    assert_eq!(
        frequencies(&fake_phrase(&reader, &[&["a"], &["b"], &["c"]], 0), &leaf),
        [(1, 2)]
    );
    // "(a|b) c": a@0+c@1? no; b@1,c@2 / b@5,c@6 in 1; b@0,c@1 in 2;
    // a@0,c@1 in 5.
    assert_eq!(
        frequencies(&fake_phrase(&reader, &[&["a", "b"], &["c"]], 0), &leaf),
        [(1, 2), (2, 1), (5, 1)]
    );
}

/// `PhraseFreqVectors.java`'s output in the pinned image (run by hand; see
/// that file): per query, each match's `freq()` and the `phraseFreq` its
/// explanation reports, as float bits.
const PHRASE_FREQ_VECTORS: &str = "\
f:\"a b\"~2\t0:2:40000000,1:2:3faaaaab,2:2:3faaaaab,3:2:3faaaaab,5:1:3f800000,6:2:3faaaaab,7:1:3eaaaaab,9:2:3f800000,10:3:3fd55556,11:2:40000000
f:\"b a\"~2\t0:2:40000000,1:1:3f800000,2:2:3faaaaab,3:2:3faaaaab,5:1:3eaaaaab,6:2:3faaaaab,7:1:3f800000,9:1:3f000000,10:3:40155556,11:3:3f955556
f:\"a b c\"~4\t2:3:3fb33334,3:3:3fb33334,6:3:3fcaaaab,7:1:3e4ccccd,9:4:3f955556,11:3:40100000
f:\"c b a\"~4\t2:2:3f99999a,3:2:3f99999a,6:2:3f155556,7:1:3f800000,9:4:3f99999a,11:4:3faaaaab
f:\"c b\"~2\t2:1:3f800000,3:1:3f800000,6:2:3f555556,7:1:3f800000,9:2:40000000,11:4:3fd55556
f:\"g f\"~2\t3:1:3eaaaaab
f:\"ho my my\"~2\t4:3:3f955556
f:\"my ho my\"~2\t4:2:40000000
f:\"a a\"~1\t0:2:3f800000,1:1:3f000000,5:2:40000000,6:1:3f000000,10:2:40000000
f:\"a a\"~3\t0:2:3f800000,1:1:3f000000,2:1:3e800000,3:1:3e800000,5:2:40000000,6:1:3f000000,9:1:3e800000,10:3:40155556,11:1:3eaaaaab
f:\"a b a\"~2\t0:2:40000000,1:1:3f800000,2:1:3eaaaaab,3:1:3eaaaaab,5:1:3eaaaaab,6:2:3f2aaaab,9:1:3eaaaaab,10:4:3fc00001,11:1:3f000000
f:\"b a b a\"~5\t0:2:3faaaaab,2:1:3eaaaaab,3:1:3eaaaaab,5:1:3e4ccccd,6:1:3eaaaaab,9:1:3e2aaaab,10:6:40000000,11:1:3e800000
f:\"a a\"\t5:2:40000000,10:2:40000000
f:\"b a b\"\t0:1:3f800000
f:\"a b c\"\t2:1:3f800000,3:1:3f800000,6:1:3f800000,11:2:40000000
f:\"a ? b\"\t5:2:40000000,9:2:40000000,10:2:40000000
f:\"a ? b\"~1\t0:3:3fc00000,1:1:3f000000,2:2:3f800000,3:2:3f800000,5:2:40000000,6:2:3f800000,9:2:40000000,10:2:40000000,11:2:3f800000
f:\"(a b) b\"\t0:2:40000000,1:1:3f800000,2:1:3f800000,3:1:3f800000,5:2:40000000,6:1:3f800000,10:3:40400000,11:2:40000000
f:\"c (a b) (c a)\"\t2:1:3f800000,3:1:3f800000,7:1:3f800000
f:\"(a b) (a c)\"~2\t0:2:40000000,1:1:3f800000,2:2:40000000,3:2:40000000,5:2:40000000,6:4:40555555,7:1:3f800000,9:5:404aaaab,10:4:40800000,11:4:402aaaab
f:\"a (a b)\"~1\t0:3:40200000,1:1:3f800000,2:1:3f800000,3:1:3f800000,5:3:40400000,6:2:3fc00000,9:2:3f800000,10:3:40400000,11:2:40000000
f:\"(a c) b (a c)\"~3\t0:2:40000000,1:1:3f800000,2:2:40000000,3:2:40000000,5:1:3eaaaaab,6:3:3fd55556,7:1:3f800000,9:4:3fb55556,10:4:3fc00001,11:5:40400000
f:\"(b c) (a b)\"~2\t0:3:40200000,1:1:3f800000,2:3:40155556,3:3:40155556,5:1:3f800000,6:3:40200000,7:2:40000000,9:3:40200000,10:4:40800000,11:4:402aaaab
f:\"(a b) (b c) a\"~4\t0:3:40155556,1:1:3f800000,2:3:3f955556,3:3:3f955556,5:1:3eaaaaab,6:2:3faaaaab,7:1:3eaaaaab,9:3:3f800000,10:4:40355556,11:2:3fc00000
";

/// `PhraseFreqVectors.TEXTS`.
const PHRASE_TEXTS: [&str; 12] = [
    "a b a b a",
    "x a b a y",
    "a b c b a",
    "a b c b a f g",
    "my ho my ho my",
    "a a a b b",
    "b a c a b c",
    "c b a",
    "a x x x x b",
    "a c b d a c b",
    "b b a a b b a a",
    "c a b c a b c",
];

/// The `phraseFreq=` value of an explanation tree.
fn phrase_freq(explanation: &Explanation) -> Option<f32> {
    if explanation.description.starts_with("phraseFreq=") {
        return Some(explanation.value);
    }
    explanation.details.iter().find_map(phrase_freq)
}

/// Arrays, positions and slop of one probe query.
type PhraseCase = (&'static [&'static [&'static str]], &'static [i32], i32);

/// `PhraseFreqVectors.main`'s queries, in order.
const PHRASE_CASES: [PhraseCase; 24] = [
    (&[&["a"], &["b"]], &[0, 1], 2),
    (&[&["b"], &["a"]], &[0, 1], 2),
    (&[&["a"], &["b"], &["c"]], &[0, 1, 2], 4),
    (&[&["c"], &["b"], &["a"]], &[0, 1, 2], 4),
    (&[&["c"], &["b"]], &[0, 1], 2),
    (&[&["g"], &["f"]], &[0, 1], 2),
    (&[&["ho"], &["my"], &["my"]], &[0, 1, 2], 2),
    (&[&["my"], &["ho"], &["my"]], &[0, 1, 2], 2),
    (&[&["a"], &["a"]], &[0, 1], 1),
    (&[&["a"], &["a"]], &[0, 1], 3),
    (&[&["a"], &["b"], &["a"]], &[0, 1, 2], 2),
    (&[&["b"], &["a"], &["b"], &["a"]], &[0, 1, 2, 3], 5),
    (&[&["a"], &["a"]], &[0, 1], 0),
    (&[&["b"], &["a"], &["b"]], &[0, 1, 2], 0),
    (&[&["a"], &["b"], &["c"]], &[0, 1, 2], 0),
    (&[&["a"], &["b"]], &[0, 2], 0),
    (&[&["a"], &["b"]], &[0, 2], 1),
    (&[&["a", "b"], &["b"]], &[0, 1], 0),
    (&[&["c"], &["a", "b"], &["c", "a"]], &[0, 1, 2], 0),
    (&[&["a", "b"], &["a", "c"]], &[0, 1], 2),
    (&[&["a"], &["a", "b"]], &[0, 1], 1),
    (&[&["a", "c"], &["b"], &["a", "c"]], &[0, 1, 2], 3),
    (&[&["b", "c"], &["a", "b"]], &[0, 1], 2),
    (&[&["a", "b"], &["b", "c"], &["a"]], &[0, 1, 2], 4),
];

#[test]
fn phrase_frequencies_match_lucene() {
    let directory = scoring_directory();
    let reader = IndexReaderView::open(&directory)
        .expect("opens")
        .expect("a commit");
    let leaf = FakeLeaf::of_texts(&PHRASE_TEXTS);
    let rows: Vec<&str> = PHRASE_FREQ_VECTORS.lines().collect();
    assert_eq!(rows.len(), PHRASE_CASES.len());
    for ((arrays, positions, slop), row) in PHRASE_CASES.iter().zip(rows) {
        let (text, expected) = row.split_once('\t').expect("query and matches");
        let weight = fake_phrase_at(&reader, arrays, positions, *slop);
        let mut found = Vec::new();
        if let Some(mut scorer) = weight.scorer(&leaf, true, true).expect("a scorer") {
            loop {
                let doc = scorer.next_doc().expect("next_doc");
                if doc == NO_MORE_DOCS {
                    break;
                }
                let explained = weight.explain(&leaf, doc).expect("explain");
                let freq = phrase_freq(&explained).expect("a phraseFreq");
                found.push(format!("{doc}:{}:{:08x}", scorer.freq(), freq.to_bits()));
            }
        }
        let actual = if found.is_empty() {
            "-".to_owned()
        } else {
            found.join(",")
        };
        assert_eq!(actual, expected, "{text}");
    }
}

/// The auto rewrite's filter path over the scoring index: every term of
/// `:fulltext` starting with `b`.
struct BPrefix;

impl LeafFilter for BPrefix {
    fn doc_id_set<'a>(
        &'a self,
        leaf: &'a dyn LeafReaderView,
    ) -> Result<Option<Box<dyn DocIdSetIterator + 'a>>, SearchError> {
        let mut started = false;
        let set = multi_term_doc_id_set(leaf, ":fulltext", |terms| {
            let found = if started {
                terms.next()?.map(<[u8]>::to_vec)
            } else {
                started = true;
                match terms.seek_ceil(b"b")? {
                    SeekStatus::End => None,
                    _ => Some(terms.term().to_vec()),
                }
            };
            Ok(found.is_some_and(|term| term.first() == Some(&b'b')))
        })?;
        Ok(set.map(|set| Box::new(set) as Box<dyn DocIdSetIterator + 'a>))
    }
}

#[test]
fn a_filter_scores_its_documents_constantly_at_max_doc_cost() {
    let directory = scoring_directory();
    let reader = IndexReaderView::open(&directory)
        .expect("opens")
        .expect("a commit");
    let mut weight =
        ConstantWeight::new(ConstantInner::Filter(Box::new(BPrefix)), 3.0, String::new());
    let norm = normalization_norm(weight.value_for_normalization());
    weight.normalize(norm, 1.0);
    let found = scores(&reader, &weight);
    // "brown" and "barks"; document 3 is deleted and has neither.
    let documents: Vec<i32> = found.keys().copied().collect();
    assert_eq!(documents, [0, 4, 6, 9, 10, 11, 13]);
    // The `ConstantScore(…)^3.0` row's arithmetic: 3 * (1 / sqrt(9)).
    assert!(found.values().all(|score| score.to_bits() == 0x3f80_0000));
    let leaf = reader.leaf(0).expect("a leaf");
    let scorer = weight
        .scorer(&leaf, true, true)
        .expect("scorer")
        .expect("some");
    assert_eq!(scorer.cost(), 7);
}

#[test]
fn match_all_skips_deleted_documents() {
    let directory = scoring_directory();
    let reader = IndexReaderView::open(&directory)
        .expect("opens")
        .expect("a commit");
    let weight = normalized(&reader, &Query::MatchAll { boost: 1.0 });
    let leaf = reader.leaf(0).expect("a leaf");
    let mut scorer = weight
        .scorer(&leaf, true, true)
        .expect("scorer")
        .expect("some");
    assert_eq!(scorer.advance(3).expect("advance"), 4);
    assert_eq!(scorer.advance(7).expect("advance"), NO_MORE_DOCS);
    assert_eq!(scorer.cost(), 7);
}
