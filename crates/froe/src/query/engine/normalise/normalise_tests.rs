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
    let simplified = on_sized_thread(move || Ok(simplify(expr))).expect("simplifies");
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
    let simplified = on_sized_thread(move || Ok(simplify(expr))).expect("simplifies");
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
