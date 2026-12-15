use std::time::Instant;

use super::*;
use crate::java_hash::JavaHashed;
use crate::query::model::ast::{
    Column, Join, JoinType, Operator, QueryOptions, Selector, Source, work,
};
use crate::query::model::values::{PropertyType, PropertyValue, Value};

fn eq_one(index: usize) -> Constraint {
    Constraint::Comparison {
        operand1: DynamicOperand::PropertyValue {
            selector_name: "s".to_owned(),
            property_name: JavaText::from(format!("a_{index}")),
            property_type: None,
        },
        operator: Operator::Equal,
        operand2: StaticOperand::Literal(PropertyValue::single(PropertyType::Long, Value::Long(1))),
    }
}

#[test]
fn deep_alternating_not_and_simplifies_linearly_with_de_morgan_parity() {
    // Depth 1,999: NOT([a_0]=1 AND NOT([a_1]=1 AND ... AND [a_1999]=1))
    let depth = 1_999;
    let mut expr = eq_one(depth);
    for k in (0..depth).rev() {
        expr = Constraint::Not(Box::new(Constraint::And(vec![eq_one(k), expr])));
    }

    work::take();
    let started = Instant::now();
    let simplified = on_sized_thread(move || simplify(expr)).expect("simplifies");
    let elapsed = started.elapsed();
    let ops = work::take();

    assert!(
        elapsed.as_secs_f64() < 1.0,
        "1,999-deep alternating NOT/AND took {elapsed:?}"
    );
    assert!(ops < 50_000, "expected linear work, got {ops} ops");

    // Verify exact De Morgan equivalence across all 1,999 levels:
    // outer NOT(AND) -> OR(NOT([a_0]=1), AND([a_1]=1, OR(NOT([a_2]=1), ...)))
    let mut cursor = &simplified;
    for k in 0..depth {
        let negated = k % 2 == 0;
        let children = match (negated, cursor) {
            (true, Constraint::Or(children)) | (false, Constraint::And(children)) => children,
            other => panic!("unexpected node at depth {k}: {other:?}"),
        };
        assert_eq!(children.len(), 2, "depth {k}");
        let expected_head = if negated {
            Constraint::Not(Box::new(eq_one(k)))
        } else {
            eq_one(k)
        };
        assert!(
            children[0].java_equals(&expected_head),
            "head mismatch at depth {k}"
        );
        cursor = &children[1];
    }
    // Innermost leaf [a_1999]=1 sits under an odd number (1999) of NOTs.
    assert!(
        cursor.java_equals(&Constraint::Not(Box::new(eq_one(depth)))),
        "innermost leaf mismatch"
    );
}

#[test]
fn deep_alternating_not_or_simplifies_linearly_with_de_morgan_parity() {
    // Depth 1,999: NOT([a_0]=1 OR NOT([a_1]=1 OR ... OR [a_1999]=1))
    let depth = 1_999;
    let mut expr = eq_one(depth);
    for k in (0..depth).rev() {
        expr = Constraint::Not(Box::new(Constraint::Or(vec![eq_one(k), expr])));
    }

    work::take();
    let started = Instant::now();
    let simplified = on_sized_thread(move || simplify(expr)).expect("simplifies");
    let elapsed = started.elapsed();
    let ops = work::take();

    assert!(
        elapsed.as_secs_f64() < 1.0,
        "1,999-deep alternating NOT/OR took {elapsed:?}"
    );
    assert!(ops < 50_000, "expected linear work, got {ops} ops");

    // `OrState` orders `others` (the nested `NOT(...)` branch) before `merged`
    // (`[a_k]=1`), except at the innermost `k = depth - 1` where both leaves
    // sit in `merged` in `[a_1998]=1, [a_1999]=1` order.
    let mut cursor = &simplified;
    for k in 0..(depth - 1) {
        let negated = k % 2 == 0;
        let children = match (negated, cursor) {
            (true, Constraint::And(children)) | (false, Constraint::Or(children)) => children,
            other => panic!("unexpected node at depth {k}: {other:?}"),
        };
        assert_eq!(children.len(), 2, "depth {k}");
        let expected_tail_leaf = if negated {
            Constraint::Not(Box::new(eq_one(k)))
        } else {
            eq_one(k)
        };
        assert!(
            children[1].java_equals(&expected_tail_leaf),
            "tail leaf mismatch at depth {k}"
        );
        cursor = &children[0];
    }
    let Constraint::And(last) = cursor else {
        panic!("expected innermost AND, got {cursor:?}");
    };
    assert_eq!(last.len(), 2);
    assert!(last[0].java_equals(&Constraint::Not(Box::new(eq_one(depth - 1)))));
    assert!(last[1].java_equals(&Constraint::Not(Box::new(eq_one(depth)))));
}

fn colliding_str_operand(bits: usize, pairs: usize, suffix: &str) -> StaticOperand {
    let mut literal = String::with_capacity(pairs * 2 + suffix.len());
    for bit in 0..pairs {
        literal.push_str(if (bits >> bit) & 1 == 0 { "Aa" } else { "BB" });
    }
    literal.push_str(suffix);
    StaticOperand::Literal(PropertyValue::single(
        PropertyType::String,
        Value::String(literal.into()),
    ))
}

#[test]
fn simplify_charges_colliding_dynamic_operand_keys_by_length() {
    // Under 20,000 comparisons, but each compares two long property names.
    // Distinct right-hand sides avoid collisions on whole comparisons.
    let padding = "x".repeat(2_048);
    let make_operand = |bits: usize| {
        let mut name = padding.clone();
        for bit in 0..7 {
            name.push_str(if bits >> bit & 1 == 0 { "Aa" } else { "BB" });
        }
        DynamicOperand::PropertyValue {
            selector_name: "s".into(),
            property_name: name.into(),
            property_type: None,
        }
    };
    assert_eq!(
        make_operand(0).java_hash_code(),
        make_operand(1).java_hash_code()
    );
    let terms = (0..128)
        .map(|bits| Constraint::Comparison {
            operand1: make_operand(bits),
            operator: Operator::Equal,
            operand2: StaticOperand::BindVariable(format!("v{bits}")),
        })
        .collect();
    let err = simplify(Constraint::Or(terms)).expect_err("colliding keys must exhaust the budget");
    assert_eq!(err.refusal, Some(STACK_DEPTH));
}

#[test]
fn simplify_refuses_colliding_5000_element_in_list() {
    let prop = DynamicOperand::PropertyValue {
        selector_name: "s".to_owned(),
        property_name: JavaText::from("p"),
        property_type: None,
    };
    let values: Vec<StaticOperand> = (0..5_000)
        .map(|bits| colliding_str_operand(bits, 13, ""))
        .collect();
    let expr = Constraint::In {
        operand1: prop,
        operand2: values,
    };

    let started = Instant::now();
    let err = on_sized_thread(move || simplify(expr)).expect_err("colliding IN must refuse");
    assert_eq!(err.refusal, Some(STACK_DEPTH));
    assert!(
        started.elapsed().as_secs_f64() < 2.0,
        "5000-element colliding IN in simplify took {:?}",
        started.elapsed()
    );
}

#[test]
fn simplify_and_internal_init_refuse_colliding_large_literal_comparisons_in_or_and_and() {
    use crate::query::model::ast::{QueryOptions, Selector, Source};

    let prop = DynamicOperand::PropertyValue {
        selector_name: "s".to_owned(),
        property_name: JavaText::from("p"),
        property_type: None,
    };
    let padding = "x".repeat(50_000);
    let make_cmp = |bits: usize| Constraint::Comparison {
        operand1: prop.clone(),
        operator: Operator::Equal,
        operand2: colliding_str_operand(bits, 10, &padding),
    };
    let children: Vec<Constraint> = (0..200).map(make_cmp).collect();
    assert_eq!(children[0].java_hash_code(), children[1].java_hash_code());

    // 1. Direct simplify on OR and AND of colliding large-literal comparisons.
    for expr in [
        Constraint::Or(children.clone()),
        Constraint::And(children.clone()),
    ] {
        let started = Instant::now();
        let err = on_sized_thread(move || simplify(expr)).expect_err("must refuse");
        assert_eq!(err.refusal, Some(STACK_DEPTH));
        assert!(started.elapsed().as_secs_f64() < 2.0);
    }

    // 2. `/* oak-internal */` queries skip `alternative()` and enter `init()` -> `simplify()`.
    let make_internal_stmt = |constraint: Constraint| {
        Statement::Query(Query {
            columns: Vec::new(),
            source: Source::Selector(Selector {
                node_type: "nt:base".to_owned(),
                node_type_name: Some("nt:base".to_owned()),
                selector_name: "s".to_owned(),
                matches_all_types: true,
                is_mixin: false,
                supertypes: GenericJavaHashSet::new(),
                primary_types: GenericJavaHashSet::new(),
                mixin_types: GenericJavaHashSet::new(),
            }),
            constraint: Some(constraint),
            orderings: Vec::new(),
            distinct: false,
            explain: false,
            measure: false,
            internal: true,
            options: QueryOptions::default(),
            statement: JavaText::from("/* oak-internal */ select * from [nt:base] as s"),
            limit: None,
            offset: None,
        })
    };

    for expr in [Constraint::Or(children.clone()), Constraint::And(children)] {
        let mut stmt = make_internal_stmt(expr);
        let started = Instant::now();
        let err = init(&mut stmt).expect_err("internal query must refuse");
        assert_eq!(err.refusal, Some(STACK_DEPTH));
        assert!(started.elapsed().as_secs_f64() < 2.0);
    }
}

fn make_selector(name: &str) -> Source {
    Source::Selector(Selector {
        node_type: "nt:base".to_owned(),
        node_type_name: Some("nt:base".to_owned()),
        selector_name: name.to_owned(),
        matches_all_types: true,
        is_mixin: false,
        supertypes: GenericJavaHashSet::new(),
        primary_types: GenericJavaHashSet::new(),
        mixin_types: GenericJavaHashSet::new(),
    })
}

fn make_chain_query(names: &[String], last_condition_selector: Option<&str>) -> Statement {
    let mut source = make_selector(&names[0]);
    for i in 1..names.len() {
        let parent = if i + 1 == names.len()
            && let Some(override_name) = last_condition_selector
        {
            override_name.to_owned()
        } else {
            names[i - 1].clone()
        };
        source = Source::Join(Box::new(Join {
            left: source,
            right: make_selector(&names[i]),
            join_type: JoinType::Inner,
            condition: JoinCondition::ChildNode {
                child: names[i].clone(),
                parent,
            },
        }));
    }
    Statement::Query(Query {
        columns: vec![Column {
            selector_name: names[names.len() - 1].clone(),
            property_name: JavaText::from("jcr:path"),
            column_name: JavaText::from("jcr:path"),
            facet: false,
        }],
        source,
        constraint: Some(Constraint::Comparison {
            operand1: DynamicOperand::PropertyValue {
                selector_name: names[names.len() - 1].clone(),
                property_name: JavaText::from("p"),
                property_type: None,
            },
            operator: Operator::Equal,
            operand2: StaticOperand::BindVariable("v".to_owned()),
        }),
        orderings: Vec::new(),
        distinct: false,
        explain: false,
        measure: false,
        internal: false,
        options: QueryOptions::default(),
        statement: JavaText::from("select * from [nt:base]"),
        limit: None,
        offset: None,
    })
}

#[test]
fn init_binds_2000_selector_source_linearly_and_preserves_selector_errors() {
    on_sized_thread(|| {
        let names: Vec<String> = (0..2_000).map(|i| format!("s{i}")).collect();
        let mut statement = make_chain_query(&names, None);
        let started = Instant::now();
        let done = init(&mut statement).expect("2000 selectors bind");
        assert!(
            started.elapsed().as_secs_f64() < 1.0,
            "2000-selector init took {:?}",
            started.elapsed()
        );
        assert_eq!(done[0].selector_names, names);
        assert_eq!(done[0].bind_variable_names, vec!["v".to_owned()]);

        let mut dup_names = names.clone();
        dup_names[1_999] = "s0".to_owned();
        let mut dup_stmt = make_chain_query(&dup_names, None);
        let dup_err = init(&mut dup_stmt).expect_err("duplicate selector must fail");
        assert_eq!(dup_err.java_class, ILLEGAL_ARGUMENT);
        assert_eq!(
            dup_err.message.lossy(),
            "Two selectors with the same name: s0"
        );

        let mut unknown_stmt = make_chain_query(&names, Some("missing"));
        let unknown_err = init(&mut unknown_stmt).expect_err("unknown selector must fail");
        assert_eq!(unknown_err.java_class, ILLEGAL_ARGUMENT);
        assert_eq!(unknown_err.message.lossy(), "Unknown selector: missing");
        Ok(())
    })
    .expect("test thread");
}
