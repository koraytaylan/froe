//! Feature-vector similarity (QI §6.6.2): `SimSearchUtils
//! .getSimilarityQuery`, which builds the `mlt?` query of a definition with
//! similarity properties, and `SimSearchUtils.bruteForceFVRerank`, which
//! reorders the first batch of its hits.
//!
//! # The query
//!
//! The parameters are `split("&")`, each part `split("=")`; a part that
//! does not split into exactly two throws, but only up to the first
//! `stream.body`, where the loop stops. Without one, or without similarity
//! properties, there is no query. The source document is the top hit of
//! `TermQuery(:path, text)`, as for `MoreLikeThis`; without one there is
//! no query either. For each similarity property, in rule order, the
//! document's first string value of `sim:<name>` that is not blank after
//! `String.trim` is analyzed with `LSHAnalyzer` into min-hash tokens, each a
//! `SHOULD ConstantScoreQuery(TermQuery(sim:<name>, token))` of a
//! `BooleanQuery` (coord on; one band, so no minimum); that query is a
//! `SHOULD` clause of the outer `BooleanQuery(true)` (coord **off**), and
//! when the document stores `simtags` values a `BooleanQuery` of their raw
//! `SHOULD TermQuery(simtags, tag)`s, boosted `0.5f`, follows it — once per
//! such property. An outer query without clauses is `null`.
//!
//! # The rerank
//!
//! For each rerank property, the first hit's `simbin:<name>` (the first
//! stored binary of that name) is the input vector, its bytes read as
//! big-endian doubles (a trailing partial double ignored). Every hit with
//! such a binary gets `distance = sqrt(Σ (y[i] - x[i])²) + 1e-10` over the
//! input's length (`Math.pow(·, 2)` is the exact square; a shorter vector
//! throws `ArrayIndexOutOfBoundsException`); a NaN or infinite distance
//! marks the hit for removal, any other is summed, counted, recorded for
//! the hit and makes its score `(float) (1d / distance)`. A later property
//! overwrites an earlier one's distance and score. The marked hits are
//! removed, then every hit without a distance below `10 * sum / count` —
//! with no distance at all the threshold is NaN and nothing stays; the rest
//! are sorted by score, descending (`Arrays.parallelSort`, which for so few
//! elements is the stable `TimSort`), and the first 15 kept.

use super::{
    STREAM_BODY, Thrown, add_clause, boolean, java_split, source_document, stored_fields,
    string_value, string_values,
};
use crate::index::lucene::analysis::{Analyzer, AnalyzerSettings};
use crate::index::lucene::documents::rules::PropertyDefinition;
use crate::index::lucene::search::api::{
    ConstantScoreInner, LeafReaderView, Query, SearchError, Term,
};
use crate::index::lucene::search::scoring::searcher::java_double_compare;
use crate::index::lucene::writer::StoredValue;
use crate::query::QueryError;
use crate::query::indexes::lucene::LuceneHit;

/// `FieldNames.SIMILARITY_PREFIX`.
const SIMILARITY_PREFIX: &str = "sim:";

/// `FieldNames.SIMILARITY_BINARY_PREFIX`.
const SIMILARITY_BINARY_PREFIX: &str = "simbin:";

/// `FieldNames.SIMILARITY_TAGS`.
const SIMILARITY_TAGS: &str = "simtags";

/// The boost of the tags' `BooleanQuery`.
const TAGS_BOOST: f32 = 0.5;

/// `bruteForceFVRerank`'s `k`: the nearest neighbours kept.
const NEIGHBOURS: usize = 15;

/// `SimSearchUtils.getSimilarityQuery(sp, reader, parameters)`, before its
/// wrapper catches what it threw.
pub(super) fn similarity_query(
    properties: &[PropertyDefinition],
    leaves: &[&dyn LeafReaderView],
    parameters: &str,
    limit: usize,
) -> Result<Option<Query>, Thrown> {
    let mut text = None;
    for part in java_split(parameters, '&') {
        match java_split(part, '=').as_slice() {
            [key, value] => {
                if *key == STREAM_BODY {
                    text = Some(*value);
                    break;
                }
            }
            _ => {
                return Err(Thrown::Java(
                    super::RUNTIME_EXCEPTION,
                    format!("Unparsable native Lucene query for fv similarity: {parameters}"),
                ));
            }
        }
    }
    let Some(text) = text else {
        return Ok(None);
    };
    if properties.is_empty() {
        return Ok(None);
    }
    let mut clauses = Vec::new();
    if let Some((ord, doc)) = source_document(leaves, text)? {
        let stored = stored_fields(leaves[ord], doc)?;
        for definition in properties {
            let field = format!("{SIMILARITY_PREFIX}{}", definition.name);
            // `doc.get(field)`: the first string value.
            let vector = stored
                .iter()
                .filter(|(name, _)| *name == field)
                .find_map(|(_, value)| string_value(value));
            let Some(vector) = vector else {
                continue;
            };
            // `String.trim()`: every char up to U+0020 off both ends.
            if vector.trim_matches(|c: char| c <= ' ').is_empty() {
                continue;
            }
            add_clause(&mut clauses, lsh_query(&field, &vector, limit)?, limit)?;
            let tags = string_values(&stored, SIMILARITY_TAGS);
            if !tags.is_empty() {
                let mut tag_clauses = Vec::new();
                for tag in tags {
                    let term = Query::Term {
                        term: Term {
                            field: SIMILARITY_TAGS.into(),
                            bytes: tag.into_bytes(),
                        },
                        boost: 1.0,
                    };
                    add_clause(&mut tag_clauses, term, limit)?;
                }
                let tag_query = Query::Boolean {
                    clauses: tag_clauses,
                    disable_coord: false,
                    minimum_should_match: 0,
                    boost: TAGS_BOOST,
                };
                add_clause(&mut clauses, tag_query, limit)?;
            }
        }
    }
    Ok((!clauses.is_empty()).then(|| boolean(clauses, true)))
}

/// `getSimQuery(new LSHAnalyzer(), field, vector)`: `createLSHQuery` of
/// the vector's min-hash tokens, similarity and expected true positive
/// both `1f`, so one band and no minimum.
fn lsh_query(field: &str, vector: &str, limit: usize) -> Result<Query, SearchError> {
    let analyzer =
        Analyzer::new(AnalyzerSettings::default()).with_similarity_fields(vec![field.to_owned()]);
    let mut clauses = Vec::new();
    for token in analyzer.tokens(field, vector).tokens {
        // `new BytesRef(token)`: a lone surrogate becomes U+FFFD, as the
        // token's text already has it.
        let term = Query::Term {
            term: Term {
                field: field.into(),
                bytes: token.term.into_bytes(),
            },
            boost: 1.0,
        };
        let constant = Query::ConstantScore {
            inner: ConstantScoreInner::Query(Box::new(term)),
            boost: 1.0,
        };
        add_clause(&mut clauses, constant, limit)?;
    }
    Ok(boolean(clauses, false))
}

/// `Document.getBinaryValue(name)`: the first stored field of that name
/// with binary bytes.
fn binary_value(stored: &[(String, StoredValue)], name: &str) -> Option<Vec<u8>> {
    stored.iter().find_map(|(field, value)| match value {
        StoredValue::Binary(bytes) if field == name => Some(bytes.clone()),
        _ => None,
    })
}

/// `toDoubleArray`: the bytes as big-endian doubles, a trailing partial one
/// ignored.
fn doubles(bytes: &[u8]) -> Vec<f64> {
    bytes
        .chunks_exact(8)
        .map(|chunk| {
            let mut array = [0u8; 8];
            array.copy_from_slice(chunk);
            f64::from_be_bytes(array)
        })
        .collect()
}

/// `dist(x, y)`: the Euclidean distance over `x`'s length.
fn distance(x: &[f64], y: &[f64]) -> Result<f64, QueryError> {
    let mut sum = 0f64;
    for (index, value) in x.iter().enumerate() {
        let Some(other) = y.get(index) else {
            return Err(QueryError::new(
                "java.lang.ArrayIndexOutOfBoundsException",
                format!("Index {index} out of bounds for length {}", y.len()),
            ));
        };
        let difference = other - value;
        sum += difference * difference;
    }
    Ok(sum.sqrt())
}

/// A search error as the exception `bruteForceFVRerank` lets through to
/// `loadDocs`: a refusal stays one.
fn search_error(error: &SearchError) -> QueryError {
    super::refusal(error)
        .unwrap_or_else(|| QueryError::new("java.io.IOException", error.to_string()))
}

/// The stored fields of a hit.
fn hit_fields(
    leaves: &[&dyn LeafReaderView],
    hit: &LuceneHit,
) -> Result<Vec<(String, StoredValue)>, QueryError> {
    let leaf = leaves.get(hit.leaf).ok_or_else(|| {
        QueryError::new(
            "java.lang.IllegalArgumentException",
            format!("no leaf {} in the reader", hit.leaf),
        )
    })?;
    stored_fields(*leaf, hit.doc).map_err(|error| search_error(&error))
}

/// `SimSearchUtils.bruteForceFVRerank(properties, docs, searcher)` over a
/// batch of at least two hits, best first.
pub(super) fn rerank(
    properties: &[&PropertyDefinition],
    hits: &[LuceneHit],
    leaves: &[&dyn LeafReaderView],
) -> Result<Vec<LuceneHit>, QueryError> {
    let mut distance_sum = 0f64;
    let mut counter = 0f64;
    let mut distances: Vec<Option<f64>> = vec![None; hits.len()];
    let mut discarded = vec![false; hits.len()];
    let mut scores: Vec<f32> = hits.iter().map(|hit| hit.score).collect();
    if hits.is_empty() {
        return Ok(Vec::new());
    }
    let mut fields = Vec::with_capacity(hits.len());
    for hit in hits {
        fields.push(hit_fields(leaves, hit)?);
    }
    for definition in properties {
        let name = format!("{SIMILARITY_BINARY_PREFIX}{}", definition.name);
        // `docs.scoreDocs[0]` is taken for the input.
        let Some(input_bytes) = binary_value(&fields[0], &name) else {
            continue;
        };
        let input_vector = doubles(&input_bytes);
        for (index, stored) in fields.iter().enumerate() {
            let Some(bytes) = binary_value(stored, &name) else {
                continue;
            };
            let value = distance(&input_vector, &doubles(&bytes))? + 1e-10;
            if value.is_nan() || value.is_infinite() {
                discarded[index] = true;
            } else {
                distance_sum += value;
                counter += 1.0;
                distances[index] = Some(value);
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "Java's (float) of a double rounds the same way"
                )]
                let score = (1.0 / value) as f32;
                scores[index] = score;
            }
        }
    }
    let threshold = 10.0 * distance_sum / counter;
    let mut kept: Vec<LuceneHit> = hits
        .iter()
        .enumerate()
        .filter(|(index, _)| !discarded[*index])
        .filter(|(index, _)| distances[*index].is_some_and(|value| value < threshold))
        .map(|(index, hit)| LuceneHit {
            score: scores[index],
            ..*hit
        })
        .collect();
    // `-1 * Double.compare(o1.score, o2.score)`, stable. A kept score is
    // `(float) (1 / value)` with `value` finite and at least `1e-10` (a
    // square root plus `1e-10`; NaN and infinite values were discarded),
    // so it is never NaN nor `-0.0`; `Double.compare` is used all the same.
    kept.sort_by(|first, second| {
        java_double_compare(f64::from(second.score), f64::from(first.score))
    });
    kept.truncate(NEIGHBOURS);
    Ok(kept)
}
