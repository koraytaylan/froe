//! `QueryEngineImpl.parseQuery`: the statement parsed in its language,
//! the `OR` to `UNION` alternative built, and each query initialised,
//! with the `ISSAMENODE` conditions the alternative's copies share.

use crate::query::engine::normalise::{self, Initialised};
use crate::query::engine::selection::join::MAX_JOIN_SELECTORS;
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
            )?
        }
        Language::XPath => {
            let converted = xpath::convert(statement, settings)?;
            let options = ParseOptions {
                dialect: Dialect::XPath,
                allow_literals,
            };
            sql2::parse(&converted, options, root)
                .map_err(|error| xpath::converted_to_sql2(statement, error))?
        }
    };
    check_join_selector_limit(&parsed)?;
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

/// Refuses any query whose join tree exceeds [`MAX_JOIN_SELECTORS`] before
/// `normalise::alternative` or `normalise::init` runs on it.
fn check_join_selector_limit(statement: &Statement) -> Result<(), QueryError> {
    let mut pending = vec![statement];
    while let Some(next) = pending.pop() {
        match next {
            Statement::Query(query) => {
                let count = count_selectors(&query.source);
                if count > MAX_JOIN_SELECTORS {
                    return Err(QueryError::refused(
                        "R-query-heap",
                        format!(
                            "join has {count} selectors, exceeding limit of {MAX_JOIN_SELECTORS}"
                        ),
                    ));
                }
            }
            Statement::Union(union) => {
                pending.push(&union.right);
                pending.push(&union.left);
            }
        }
    }
    Ok(())
}

/// Iterative count of `Source::Selector` leaves under `source`.
fn count_selectors(source: &Source) -> usize {
    let mut count = 0;
    let mut pending = vec![source];
    while let Some(current) = pending.pop() {
        match current {
            Source::Selector(_) => count += 1,
            Source::Join(join) => {
                pending.push(&join.right);
                pending.push(&join.left);
            }
        }
    }
    count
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

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;
    use std::time::Instant;

    use crate::content::NodeState;
    use crate::query::engine::evaluate::{StoreBinaries, StoreMapper};
    use crate::query::indexes::type_registry::TypeRegistry;
    use crate::query::model::index_api::QueryContext;
    use crate::query::model::settings::Settings;
    use crate::writer::content_edit::fixture::{standard_types, store};

    use super::*;

    fn join_sql(joins: usize, extra_where: &str) -> String {
        let mut sql = String::from("SELECT s0.[jcr:path] FROM [nt:base] AS s0");
        for i in 1..=joins {
            write!(
                sql,
                " INNER JOIN [nt:base] AS s{i} ON ISSAMENODE(s{}, s{i})",
                i - 1
            )
            .expect("string write");
        }
        if !extra_where.is_empty() {
            write!(sql, " WHERE {extra_where}").expect("string write");
        }
        sql
    }

    fn run_parse(statement: &str) -> Result<Vec<(Statement, Vec<Initialised>)>, QueryError> {
        let (segments, head) = store(&standard_types(), vec![]);
        let super_root = NodeState::new(&segments, head);
        let root = super_root.child_node("root").unwrap().unwrap();
        let registry = TypeRegistry::new(&root).unwrap();
        let settings = Settings::IMAGE;
        let cx = QueryContext {
            provider: &segments,
            root,
            settings: &settings,
            node_types: &registry,
            data_store: None,
        };
        let binaries = StoreBinaries {
            provider: &segments,
        };
        let mapper = StoreMapper::new(cx.root).unwrap();
        let env = Env {
            cx: &cx,
            indexes: &[],
            binaries: &binaries,
            mapper: &mapper,
        };
        let request = QueryRequest {
            statement: statement.to_owned(),
            language: Language::Sql2,
            no_literals: false,
            limit: None,
            offset: None,
            bindings: Vec::new(),
            data_store: None,
        };
        parse_query(&env, &request)
    }

    #[test]
    fn parse_query_allows_max_join_selectors_and_refuses_above_before_normalisation() {
        // Exactly MAX_JOIN_SELECTORS (64 selectors = 63 joins) is accepted.
        let at_limit = join_sql(MAX_JOIN_SELECTORS - 1, "");
        assert!(run_parse(&at_limit).is_ok());

        // 65 selectors (64 joins), 65 joins (66 selectors), and a UNION branch
        // above the cap are refused with R-query-heap.
        for joins in [MAX_JOIN_SELECTORS, MAX_JOIN_SELECTORS + 1] {
            let wide_or: Vec<String> = (0..600).map(|i| format!("s0.[a{i}] = 1")).collect();
            let wide_or_right: Vec<String> = (0..400).map(|i| format!("s0.[b{i}] = 1")).collect();
            // If `normalise::alternative` ran, 600 * 400 OR product would fail with
            // R-query-stack-depth instead of R-query-heap.
            let where_clause = format!(
                "({}) AND ({})",
                wide_or.join(" OR "),
                wide_or_right.join(" OR ")
            );
            let sql = join_sql(joins, &where_clause);
            crate::query::model::ast::work::take();
            let err = run_parse(&sql).expect_err("over limit must refuse");
            assert_eq!(crate::query::model::ast::work::take(), 0);
            assert_eq!(err.refusal, Some("R-query-heap"));
        }

        let union_sql = format!(
            "SELECT [jcr:path] FROM [nt:base] UNION {}",
            join_sql(MAX_JOIN_SELECTORS, "")
        );
        let union_err = run_parse(&union_sql).expect_err("union branch over limit must refuse");
        assert_eq!(union_err.refusal, Some("R-query-heap"));
    }

    #[test]
    fn parse_query_refuses_3999_join_with_wide_or_immediately() {
        let wide_or_left: Vec<String> = (0..600).map(|i| format!("s0.[a{i}] = 1")).collect();
        let wide_or_right: Vec<String> = (0..400).map(|i| format!("s0.[b{i}] = 1")).collect();
        let where_clause = format!(
            "({}) AND ({})",
            wide_or_left.join(" OR "),
            wide_or_right.join(" OR ")
        );
        let sql = join_sql(3_999, &where_clause);
        let err = std::thread::Builder::new()
            .stack_size(crate::query::STACK_SIZE)
            .spawn(move || {
                crate::query::model::ast::work::take();
                let started = Instant::now();
                let err = run_parse(&sql).expect_err("3999-join query must refuse");
                assert_eq!(crate::query::model::ast::work::take(), 0);
                assert!(
                    started.elapsed().as_secs_f64() < 10.0,
                    "3999-join refusal took {:?}",
                    started.elapsed()
                );
                err
            })
            .expect("spawn")
            .join()
            .expect("join");
        assert_eq!(err.refusal, Some("R-query-heap"));
    }
}
