use std::fmt::Write as _;

use crate::content::NodeState;
use crate::query::indexes::type_registry::TypeRegistry;
use crate::query::model::index_api::QueryContext;
use crate::query::model::settings::Settings;
use crate::writer::content_edit::fixture::{standard_types, store};

use super::{Collected, execute, on_query_thread, request};

fn star_join(disjuncts: usize) -> String {
    let mut sql = String::from("EXPLAIN SELECT s0.[jcr:path] FROM [nt:base] AS s0");
    for i in 1..20 {
        write!(
            sql,
            " INNER JOIN [nt:base] AS s{i} ON ISCHILDNODE(s{i}, s0)"
        )
        .expect("string write");
    }
    sql.push_str(" WHERE ");
    for i in 0..disjuncts {
        if i > 0 {
            sql.push_str(" OR ");
        }
        write!(sql, "s0.[p{i}] = 1").expect("string write");
    }
    sql
}

#[test]
fn star_join_and_or_union_share_the_total_prepare_budget() {
    on_query_thread(|| {
        let (segments, head) = store(&standard_types(), vec![]);
        let super_root = NodeState::new(&segments, head);
        let root = super_root.child_node("root").unwrap().unwrap();
        let registry = TypeRegistry::new(&root).unwrap();
        let cx = QueryContext {
            provider: &segments,
            root,
            settings: &Settings::IMAGE,
            node_types: &registry,
            data_store: None,
        };
        let explain = |disjuncts| {
            execute(
                &cx,
                &[],
                &request(&star_join(disjuncts)),
                &mut Collected::default(),
            )
        };

        // The original query and each UNION member cost 1,351 prepare steps.
        // With 36 disjuncts the total is 49,987, just below the 50,000 limit.
        assert_eq!(
            explain(36).expect("within the total prepare budget").rows,
            1
        );
        let err = explain(37).expect_err("one more UNION member exhausts the total prepare budget");
        assert_eq!(err.refusal, Some("R-query-heap"));
        assert_eq!(
            err.message.as_str(),
            Some("join planning exceeded selector prepare budget")
        );
    });
}
