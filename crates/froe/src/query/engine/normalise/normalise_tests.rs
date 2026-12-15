use std::time::Instant;

use super::*;
use crate::query::model::ast::work;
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
    assert_eq!(
        children[0].java_hash_code(),
        children[1].java_hash_code()
    );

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
