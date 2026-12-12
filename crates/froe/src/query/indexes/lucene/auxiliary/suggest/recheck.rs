//! ACL re-check over `:data` for each suggest result (`loadDocs`).

use std::collections::BTreeMap;

use super::super::spellcheck::java_error;
use super::{analysis_error, search_error, term_documents};
use crate::index::lucene::analysis::{Analyzer, TokenStreamResult, field_names};
use crate::index::lucene::search::api::{LeafReaderView, NO_MORE_DOCS, PostingsFlags, SearchError};
use crate::query::QueryError;

/// The re-check query over `:suggest` that `createFieldQuery` builds from
/// the quoted key, as far as which documents match.
pub(super) enum KeyQuery {
    /// No token: `parse` answers an empty `BooleanQuery`.
    Nothing,
    /// One token, or several at one position (`BooleanQuery` of `SHOULD`
    /// terms), or a `MultiPhraseQuery` of one position, which rewrites to
    /// that: any of the terms.
    AnyOf(Vec<Vec<u8>>),
    /// A `PhraseQuery` (one term a position) or `MultiPhraseQuery`, slop 0:
    /// each position with its alternatives.
    Phrase(Vec<(i32, Vec<Vec<u8>>)>),
}

/// `QueryBuilder.createFieldQuery(analyzer, SHOULD, ":suggest", key, quoted
/// = true, slop 0)` (`QueryParserBase.getFieldQuery`).
pub(super) fn key_query(analyzed: &TokenStreamResult) -> KeyQuery {
    let tokens = &analyzed.tokens;
    let term = |index: usize| tokens[index].term.as_bytes().to_vec();
    match tokens.len() {
        0 => return KeyQuery::Nothing,
        1 => return KeyQuery::AnyOf(vec![term(0)]),
        _ => {}
    }
    let mut position_count = 0i32;
    let mut several_at_one_position = false;
    for token in tokens {
        if token.position_increment == 0 {
            several_at_one_position = true;
        } else {
            position_count = position_count.wrapping_add(token.position_increment);
        }
    }
    if several_at_one_position && position_count == 1 {
        return KeyQuery::AnyOf((0..tokens.len()).map(term).collect());
    }
    let mut slots: Vec<(i32, Vec<Vec<u8>>)> = Vec::new();
    let mut position = -1i32;
    let mut current: Vec<Vec<u8>> = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        let increment = token.position_increment;
        if several_at_one_position && increment > 0 && !current.is_empty() {
            slots.push((position, std::mem::take(&mut current)));
        }
        position = position.wrapping_add(increment);
        if several_at_one_position {
            current.push(term(index));
        } else {
            slots.push((position, vec![term(index)]));
        }
    }
    if several_at_one_position {
        slots.push((position, current));
        // `MultiPhraseQuery.rewrite` of a single position.
        if slots.len() == 1 {
            let (_, terms) = slots.pop().unwrap_or_default();
            return KeyQuery::AnyOf(terms);
        }
    }
    KeyQuery::Phrase(slots)
}

/// The re-check query of the analyzed key, its failure as
/// `createFieldQuery` meets it ([`TokenStreamResult::query_tokens`]): an
/// `IOException` filling the token cache leaves no token, so a `null`
/// field query, and `parse` answers an empty `BooleanQuery`, which matches
/// nothing; one from `tokenStream` or `reset` is rethrown as
/// `RuntimeException("Error analyzing query text", e)`; anything else
/// propagates. Every exception ends `loadDocs`' loop; a `java.lang.Error`
/// escapes it.
pub(super) fn recheck_key_query(analyzed: &TokenStreamResult) -> Result<KeyQuery, QueryError> {
    match analyzed.query_tokens() {
        Ok([]) => Ok(KeyQuery::Nothing),
        Ok(_) => Ok(key_query(analyzed)),
        Err(failure) => Err(match failure.query_builder_exception() {
            Ok(exception) => java_error(&exception),
            Err(refusal) => analysis_error(refusal),
        }),
    }
}

/// Whether the key's re-check finds a live document of `:data`, reading the
/// first one's stored fields as `searcher.doc` does. Every path is
/// accessible to the admin session.
pub(super) fn accessible(
    leaves: &[&dyn LeafReaderView],
    analyzer: &Analyzer,
    key: &[u16],
    descendant: Option<&str>,
) -> Result<bool, QueryError> {
    let stream = analyzer.tokens_units(field_names::SUGGEST, key);
    let query = recheck_key_query(&stream)?;
    found(leaves, &query, descendant).map_err(|error| search_error(&error))
}

/// Whether `query` matches a live document of `:data` (under
/// `descendant`), whose stored fields are then read.
fn found(
    leaves: &[&dyn LeafReaderView],
    query: &KeyQuery,
    descendant: Option<&str>,
) -> Result<bool, SearchError> {
    for leaf in leaves {
        let mut docs = match query {
            KeyQuery::Nothing => Vec::new(),
            KeyQuery::AnyOf(terms) => {
                let mut union = std::collections::BTreeSet::new();
                for term in terms {
                    union.extend(term_documents(*leaf, field_names::SUGGEST, term)?);
                }
                union.into_iter().collect()
            }
            KeyQuery::Phrase(slots) => phrase_documents(*leaf, field_names::SUGGEST, slots)?,
        };
        if let Some(path) = descendant
            && !docs.is_empty()
        {
            let ancestors = term_documents(*leaf, field_names::ANCESTORS, path.as_bytes())?;
            docs.retain(|doc| ancestors.binary_search(doc).is_ok());
        }
        if let Some(&first) = docs.first() {
            leaf.document(first)?;
            return Ok(true);
        }
    }
    Ok(false)
}

/// One position's documents and their positions.
type Positions = BTreeMap<i32, Vec<i32>>;

/// The live documents matching an exact phrase (`ExactPhraseScorer`):
/// some start `b >= 0` with a term of every slot at `b` plus the slot's
/// position. Slots are opened in order as `PhraseWeight`/`MultiPhraseWeight`
/// open them: a slot whose one term the leaf lacks ends the leaf, before
/// a later slot's positions are asked for.
pub(super) fn phrase_documents(
    leaf: &dyn LeafReaderView,
    field: &str,
    slots: &[(i32, Vec<Vec<u8>>)],
) -> Result<Vec<i32>, SearchError> {
    let mut opened: Vec<(i32, Positions)> = Vec::with_capacity(slots.len());
    for (position, terms) in slots {
        let mut merged = Positions::new();
        let mut present = false;
        for term in terms {
            let Some(found) = term_positions(leaf, field, term)? else {
                if terms.len() == 1 {
                    return Ok(Vec::new());
                }
                continue;
            };
            present = true;
            for (doc, positions) in found {
                let entry = merged.entry(doc).or_default();
                entry.extend(positions);
                entry.sort_unstable();
                entry.dedup();
            }
        }
        if !present {
            return Ok(Vec::new());
        }
        opened.push((*position, merged));
    }
    let Some(((first_position, first), rest)) = opened.split_first() else {
        return Ok(Vec::new());
    };
    let mut docs = Vec::new();
    for (doc, positions) in first {
        let matches = positions.iter().any(|&at| {
            let start = i64::from(at) - i64::from(*first_position);
            start >= 0
                && rest.iter().all(|(position, slot)| {
                    let wanted = start + i64::from(*position);
                    slot.get(doc).is_some_and(|positions| {
                        i32::try_from(wanted)
                            .is_ok_and(|wanted| positions.binary_search(&wanted).is_ok())
                    })
                })
        });
        if matches {
            docs.push(*doc);
        }
    }
    Ok(docs)
}

/// The positions of `term` in every live document of `leaf`, `None` when
/// the field or the term is absent.
///
/// # Errors
///
/// [`SearchError::NoPositions`] for a field indexed without positions.
fn term_positions(
    leaf: &dyn LeafReaderView,
    field: &str,
    term: &[u8],
) -> Result<Option<Positions>, SearchError> {
    let Some(mut terms) = leaf.terms(field)? else {
        return Ok(None);
    };
    if !terms.seek_exact(term)? {
        return Ok(None);
    }
    let mut postings = terms.postings(PostingsFlags::Positions)?;
    let mut found = Positions::new();
    loop {
        let doc = postings.next_doc()?;
        if doc == NO_MORE_DOCS {
            return Ok(Some(found));
        }
        let mut positions = Vec::new();
        for _ in 0..postings.freq() {
            positions.push(postings.next_position()?);
        }
        found.insert(doc, positions);
    }
}
