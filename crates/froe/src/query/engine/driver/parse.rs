//! `QueryEngineImpl.parseQuery`: the statement parsed in its language,
//! the `OR` to `UNION` alternative built, and each query initialised,
//! with the `ISSAMENODE` conditions the alternative's copies share.

use crate::query::engine::normalise::{self, Initialised};
use crate::query::language::sql2::{self, Dialect, PARSE_EXCEPTION, ParseOptions};
use crate::query::language::xpath;
use crate::query::model::ast::{JavaString, JoinCondition, Source, Statement};
use crate::query::model::values::JavaText;
use crate::query::{Language, QueryError, QueryRequest};

use super::selector::Env;
use super::validator::QueryValidator;

/// `QueryEngineImpl.parseQuery`: the length limit, the validator, the
/// parser for the language, the alternative, then `init` of each query.
pub(super) fn parse_query(
    env: &Env<'_, '_>,
    request: &QueryRequest,
) -> Result<Vec<(Statement, Vec<Initialised>)>, QueryError> {
    let settings = env.settings();
    let statement = request.statement.as_str();
    let units: Vec<u16> = statement.encode_utf16().collect();
    sql2::check_query_length(&units, settings)?;
    // `QueryValidator.init` runs while the repository starts, outside
    // `executeQuery`'s `catch`: its exceptions (a `PatternSyntaxException`
    // too) reach the caller unmapped, which `WhileIterating` stands for.
    QueryValidator::load(&env.cx.root)
        .map_err(QueryError::while_iterating)?
        .check_statement(statement)?;
    let root = &env.cx.root;
    let allow_literals = !request.no_literals;
    let parsed = match request.language {
        Language::Sql2 | Language::Sql => {
            let dialect = if request.language == Language::Sql {
                Dialect::Sql1
            } else {
                Dialect::Sql2
            };
            sql2::parse(
                &units,
                ParseOptions {
                    dialect,
                    allow_literals,
                },
                root,
                settings,
            )?
        }
        Language::XPath => {
            let converted = xpath::convert(statement, settings)?;
            let options = ParseOptions {
                dialect: Dialect::XPath,
                allow_literals,
            };
            sql2::parse(&converted, options, root, settings)
                .map_err(|error| xpath::converted_to_sql2(statement, error))?
        }
    };
    let shares_same_node =
        matches!(&parsed, Statement::Query(query) if has_same_node(&query.source));
    let mut queries = vec![];
    let alternative = match &parsed {
        Statement::Query(query) if settings.sql2_optimisation && !query.internal => {
            normalise::alternative(query, settings)?
        }
        _ => None,
    };
    queries.push(parsed);
    queries.extend(alternative);
    let mut out = Vec::with_capacity(queries.len());
    for mut query in queries {
        match normalise::init(&mut query) {
            Ok(initialised) => out.push((query, initialised)),
            Err(error) if error.refusal.is_some() => return Err(error),
            Err(error) => {
                let mut message = statement_text(&query);
                message.push_str(": ");
                message.push_text(&error.message);
                return Err(QueryError::new(PARSE_EXCEPTION, message).caused_by(error));
            }
        }
    }
    if shares_same_node && out.len() > 1 {
        mark_same_node_bound_elsewhere(&mut out);
    }
    Ok(out)
}

/// Whether `source` joins on `ISSAMENODE`.
fn has_same_node(source: &Source) -> bool {
    match source {
        Source::Selector(_) => false,
        Source::Join(join) => {
            matches!(join.condition, JoinCondition::SameNode { .. })
                || has_same_node(&join.left)
                || has_same_node(&join.right)
        }
    }
}

/// `JoinImpl.copyOf` copies its condition with `copyElementAndCheckReference`,
/// and `SameNodeJoinConditionImpl` inherits `AstElement.copyOf`, which
/// returns `this`: the original and every copy of the alternative share
/// each `ISSAMENODE` condition, and each `init` re-binds it to its own
/// selectors (`bindSelector`). The last `init` is the alternative's
/// right-most copy (`UnionQueryImpl.init`: left, then right), so every
/// other query's condition reads selectors that never run (review finding
/// E1, `query-review-1375/out/out.tsv`, `same-node-or`).
fn mark_same_node_bound_elsewhere(out: &mut [(Statement, Vec<Initialised>)]) {
    let last = out.len() - 1;
    for (at, (_, initialised)) in out.iter_mut().enumerate() {
        let count = initialised.len();
        for (index, init) in initialised.iter_mut().enumerate() {
            init.same_node_bound_elsewhere = !(at == last && index + 1 == count);
        }
    }
}

/// `Query.getStatement()`: a query's text as given, a union's `toString()`.
fn statement_text(statement: &Statement) -> JavaText {
    match statement {
        Statement::Query(query) => query.statement.clone(),
        Statement::Union(union) => union.java_text(),
    }
}
