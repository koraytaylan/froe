//! `StandardQueryTreeBuilder` (QI §4.5.6, after the pipeline): each node's
//! query built after its children's, by the builder registered for its
//! class or the nearest superclass.

use super::{Kind, Modifier, NodeId, StandardParseError, Tree};
use crate::index::lucene::analysis::custom::JavaException;
use crate::index::lucene::search::api::{Occur, Query, Term};
use crate::java_text::JavaText;

/// `QueryTreeBuilder.build(root)`: the root's query.
pub(super) fn build(
    tree: &mut Tree,
    root: NodeId,
    max_clause_count: usize,
) -> Result<Query, StandardParseError> {
    process(tree, root, max_clause_count)?;
    tree.get_mut(root).built.take().ok_or_else(|| {
        StandardParseError::Refused(
            crate::index::lucene::analysis::custom::AnalysisError::Unsupported(
                "a full-text query whose root builds no Lucene query".to_owned(),
            ),
        )
    })
}

/// `QueryTreeBuilder.process`: children first, then the node.
fn process(
    tree: &mut Tree,
    node: NodeId,
    max_clause_count: usize,
) -> Result<(), StandardParseError> {
    for child in tree.children(node).unwrap_or_default() {
        process(tree, child, max_clause_count)?;
    }
    let query = build_node(tree, node, max_clause_count)?;
    if query.is_some() {
        tree.get_mut(node).built = query;
    }
    Ok(())
}

/// A `Term` of a node's field and text: `new Term(field, text)`, whose
/// bytes are the text's UTF-8 with U+FFFD for an unpaired surrogate.
fn term(field: &[u16], text: &[u16]) -> Term {
    Term {
        field: JavaText::from_units(field),
        bytes: String::from_utf16_lossy(text).into_bytes(),
    }
}

/// The child's query, taken from its tag.
fn child_query(tree: &mut Tree, node: NodeId) -> Option<Query> {
    let child = tree.first_child(node)?;
    tree.get_mut(child).built.take()
}

/// The builder of one node.
fn build_node(
    tree: &mut Tree,
    node: NodeId,
    max_clause_count: usize,
) -> Result<Option<Query>, StandardParseError> {
    let current = tree.get(node);
    let query = match current.kind {
        // `FieldQueryNodeBuilder`, for the quoted subclass too.
        Kind::Field | Kind::Quoted => Query::Term {
            term: term(&current.field, &current.text.units),
            boost: 1.0,
        },
        // `FuzzyQueryNodeBuilder`: `FuzzyQuery(term, floatToEdits(...),
        // prefixLength)`, so 50 expansions and transpositions.
        Kind::Fuzzy(similarity, prefix_length) => Query::Fuzzy {
            term: term(&current.field, &current.text.units),
            max_edits: float_to_edits(similarity, code_point_count(&current.text.units)),
            prefix_length,
            max_expansions: 50,
            transpositions: true,
            boost: 1.0,
        },
        Kind::Wildcard => Query::Wildcard {
            term: term(&current.field, &current.text.units),
            boost: 1.0,
        },
        Kind::PrefixWildcard => {
            let units = &current.text.units;
            Query::Prefix {
                prefix: term(&current.field, &units[..units.len() - 1]),
                boost: 1.0,
            }
        }
        Kind::Regexp => Query::Regexp {
            term: term(&current.field, &current.text.units),
            boost: 1.0,
        },
        Kind::TermRange(include_lower, include_upper) => {
            let bounds = tree.children(node).unwrap_or_default();
            let bound = |index: usize| {
                let text = &tree.get(bounds[index]).text.units;
                (!text.is_empty()).then(|| String::from_utf16_lossy(text).into_bytes())
            };
            Query::TermRange {
                field: JavaText::from_units(&tree.get(bounds[0]).field),
                lower: bound(0),
                upper: bound(1),
                include_lower,
                include_upper,
                boost: 1.0,
            }
        }
        Kind::Boolean | Kind::Or | Kind::And | Kind::StandardBoolean(_) => {
            return boolean(tree, node, max_clause_count).map(Some);
        }
        Kind::Group | Kind::Modifier(_) | Kind::BooleanModifier(_) => {
            return Ok(child_query(tree, node));
        }
        Kind::Boost(value) => {
            let Some(mut query) = child_query(tree, node) else {
                return Ok(None);
            };
            set_boost(&mut query, value);
            query
        }
        Kind::Slop(value) => {
            let Some(mut query) = child_query(tree, node) else {
                return Ok(None);
            };
            if let Query::Phrase { slop, .. } | Query::MultiPhrase { slop, .. } = &mut query {
                *slop = value;
            }
            query
        }
        Kind::TokenizedPhrase => phrase(tree, node),
        Kind::MultiPhrase => multi_phrase(tree, node),
        Kind::MatchNoDocs => Query::Boolean {
            clauses: Vec::new(),
            disable_coord: false,
            minimum_should_match: 0,
            boost: 1.0,
        },
        Kind::MatchAll => Query::MatchAll { boost: 1.0 },
        // No builder is registered for these classes.
        Kind::Deleted | Kind::NoTokenFound => {
            let class_name = if current.kind == Kind::Deleted {
                "org.apache.lucene.queryparser.flexible.core.nodes.DeletedQueryNode"
            } else {
                "org.apache.lucene.queryparser.flexible.core.nodes.NoTokenFoundQueryNode"
            };
            let mut message: Vec<u16> = "Cannot convert query to lucene syntax: "
                .encode_utf16()
                .collect();
            message.extend(tree.to_query_string(node)?);
            message.extend(" error: ".encode_utf16());
            message.extend(class_name.encode_utf16());
            return Err(super::query_node_exception_units(
                QUERY_NODE_EXCEPTION,
                "LUCENE_QUERY_CONVERSION_ERROR",
                &message,
                None,
            ));
        }
    };
    Ok(Some(query))
}

/// `org.apache.lucene.queryparser.flexible.core.QueryNodeException`.
const QUERY_NODE_EXCEPTION: &str = "org.apache.lucene.queryparser.flexible.core.QueryNodeException";

/// `String.codePointCount`.
fn code_point_count(units: &[u16]) -> usize {
    char::decode_utf16(units.iter().copied()).count()
}

/// `FuzzyQuery.floatToEdits(minimumSimilarity, termLen)`.
fn float_to_edits(similarity: f32, term_length: usize) -> i32 {
    if similarity >= 1.0 {
        similarity.min(2.0) as i32
    } else if similarity == 0.0 {
        0
    } else {
        // `(1.0 - minimumSimilarity) * termLen`: `int` to `double`.
        #[expect(clippy::cast_precision_loss, reason = "Java's int-to-double")]
        let length = term_length as f64;
        (((1.0 - f64::from(similarity)) * length) as i32).min(2)
    }
}

/// `BooleanQueryNodeBuilder` and `StandardBooleanQueryNodeBuilder`: a
/// clause per built child, `TooManyClauses` past the limit.
fn boolean(
    tree: &mut Tree,
    node: NodeId,
    max_clause_count: usize,
) -> Result<Query, StandardParseError> {
    let disable_coord = matches!(tree.kind(node), Kind::StandardBoolean(true));
    let mut clauses = Vec::new();
    for child in tree.children(node).unwrap_or_default() {
        let occur = match tree.kind(child).modifier() {
            Some(Modifier::Req) => Occur::Must,
            Some(Modifier::Not) => Occur::MustNot,
            None => Occur::Should,
        };
        let Some(query) = tree.get_mut(child).built.take() else {
            continue;
        };
        if clauses.len() >= max_clause_count {
            return Err(too_many_clauses(tree, node, max_clause_count));
        }
        clauses.push((query, occur));
    }
    Ok(Query::Boolean {
        clauses,
        disable_coord,
        minimum_should_match: 0,
        boost: 1.0,
    })
}

/// `TOO_MANY_BOOLEAN_CLAUSES` with the limit through `MessageFormat`
/// (`1,024` under `en_US`) and the node's query string.
fn too_many_clauses(tree: &Tree, node: NodeId, max_clause_count: usize) -> StandardParseError {
    let query_string = match tree.to_query_string(node) {
        Ok(units) => units,
        Err(error) => return error,
    };
    let mut message: Vec<u16> = format!(
        "Too many boolean clauses, the maximum supported is {}: ",
        grouped(max_clause_count)
    )
    .encode_utf16()
    .collect();
    message.extend(query_string);
    // `new QueryNodeException(message, ex)`: the `TooManyClauses` that
    // `BooleanQuery.add` threw is its cause.
    let too_many = JavaException::new(
        "org.apache.lucene.search.BooleanQuery$TooManyClauses",
        format!("maxClauseCount is set to {max_clause_count}"),
    );
    super::query_node_exception_units(
        QUERY_NODE_EXCEPTION,
        "TOO_MANY_BOOLEAN_CLAUSES",
        &message,
        Some(too_many),
    )
}

/// An integer as `MessageFormat` prints it under `en_US`: thousands
/// grouped with commas.
pub(super) fn grouped(value: usize) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// `PhraseQueryNodeBuilder`: each child's term at its position.
fn phrase(tree: &mut Tree, node: NodeId) -> Query {
    let mut terms = Vec::new();
    let mut positions = Vec::new();
    for child in tree.children(node).unwrap_or_default() {
        let current = tree.get(child);
        terms.push(term(&current.field, &current.text.units));
        positions.push(current.position_increment);
    }
    Query::Phrase {
        terms,
        positions,
        slop: 0,
        boost: 1.0,
    }
}

/// `MultiPhraseQueryNodeBuilder`: the children's terms grouped by
/// position, positions ascending.
fn multi_phrase(tree: &mut Tree, node: NodeId) -> Query {
    let mut by_position: std::collections::BTreeMap<i32, Vec<Term>> =
        std::collections::BTreeMap::new();
    for child in tree.children(node).unwrap_or_default() {
        let current = tree.get(child);
        by_position
            .entry(current.position_increment)
            .or_default()
            .push(term(&current.field, &current.text.units));
    }
    let field = by_position
        .values()
        .next()
        .and_then(|terms| terms.first())
        .map(|first| first.field.clone());
    let (positions, term_arrays) = by_position.into_iter().unzip();
    Query::MultiPhrase {
        field,
        term_arrays,
        positions,
        slop: 0,
        boost: 1.0,
    }
}

/// `query.setBoost(value)`.
fn set_boost(query: &mut Query, value: f32) {
    match query {
        Query::Term { boost, .. }
        | Query::Boolean { boost, .. }
        | Query::Phrase { boost, .. }
        | Query::MultiPhrase { boost, .. }
        | Query::Prefix { boost, .. }
        | Query::Wildcard { boost, .. }
        | Query::TermRange { boost, .. }
        | Query::NumericRange { boost, .. }
        | Query::Fuzzy { boost, .. }
        | Query::Regexp { boost, .. }
        | Query::MatchAll { boost }
        | Query::ConstantScore { boost, .. }
        | Query::MoreLikeThis { boost, .. } => *boost = value,
        // This parser never builds one (`add(null)` throws first).
        Query::Null => {}
    }
}
