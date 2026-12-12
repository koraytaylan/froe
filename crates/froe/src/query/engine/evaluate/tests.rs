use super::joins::test_row::{TestRow, long, string, with};
use super::*;
use crate::query::model::ast::DynamicOperand;

pub(super) fn property(name: &str) -> DynamicOperand {
    DynamicOperand::PropertyValue {
        selector_name: "s".into(),
        property_name: name.into(),
        property_type: None,
    }
}

pub(super) fn compare(
    operand1: DynamicOperand,
    operator: Operator,
    value: PropertyValue,
) -> Constraint {
    Constraint::Comparison {
        operand1,
        operator,
        operand2: StaticOperand::Literal(value),
    }
}

pub(super) fn decimal(text: &str) -> PropertyValue {
    let value = crate::query::model::values::JavaBigDecimal::parse(text).expect("a decimal");
    PropertyValue::single(PropertyType::Decimal, Value::Decimal(value))
}

/// `constraint` on the S1 node `path` as selector `s`: the outcome,
/// `evaluateStop()`, or the error's `class: message`.
pub(super) fn on(
    path: &str,
    settings: &Settings,
    row: impl FnOnce(&mut TestRow),
    constraint: &Constraint,
) -> Result<(bool, bool), String> {
    let mut test_row = TestRow::s1(&[Some(path), None]);
    row(&mut test_row);
    with(&["s", "o"], &[], settings, |evaluator| {
        let outcome = evaluator.evaluate(constraint, &test_row);
        let stop = evaluator.evaluate_stop(constraint, &test_row);
        outcome
            .and_then(|outcome| Ok((outcome, stop?)))
            .map_err(|error| format!("{}: {}", error.java_class, error.message.lossy()))
    })
}

pub(super) fn holds(path: &str, constraint: &Constraint) -> bool {
    on(path, &Settings::IMAGE, |_| {}, constraint)
        .expect("evaluates")
        .0
}

/// QL §14 #8–#10, §11.3: the literal converted to the property's type
/// (DECIMAL 1.5 → LONG 1), else both to STRING; arrays match by element.
#[test]
fn comparisons_convert_as_oak_does() {
    let n_gt = |value| compare(property("n"), Operator::GreaterThan, value);
    assert!(!holds("/content/t/a", &n_gt(decimal("1.5"))));
    assert!(holds("/content/t/b", &n_gt(decimal("1.5"))));
    assert!(holds("/content/t/a", &n_gt(decimal("-1.5"))));
    let date = PropertyValue::single(
        PropertyType::Date,
        Value::Date("2019-01-01T00:00:00.000Z".into()),
    );
    assert!(holds(
        "/content/t/a",
        &compare(property("d"), Operator::GreaterThan, date)
    ));
    assert!(holds(
        "/content/t/a",
        &compare(property("n"), Operator::Equal, string("1"))
    ));
    assert!(!holds(
        "/content/t/a",
        &compare(property("p"), Operator::Equal, long(1))
    ));
    // 'x' is no LONG: the NumberFormatException is caught, both compare
    // as STRING.
    assert!(holds(
        "/content/t/a",
        &compare(property("n"), Operator::LessThan, string("x"))
    ));
    assert!(holds(
        "/content/t/d",
        &compare(property("p"), Operator::Equal, string("c"))
    ));
    assert!(holds(
        "/content/t/d",
        &compare(property("p"), Operator::NotEqual, string("a"))
    ));
    assert!(holds(
        "/content/t/b",
        &compare(property("tags"), Operator::GreaterOrEqual, string("y"))
    ));
    assert!(!holds(
        "/content/t/e",
        &compare(property("p"), Operator::NotEqual, string("a"))
    ));
    // QL §14 #11: a failing CAST throws while evaluating.
    let cast = Constraint::Comparison {
        operand1: property("n"),
        operator: Operator::Equal,
        operand2: StaticOperand::Cast {
            value: string("x"),
            target: Some(PropertyType::Long),
        },
    };
    let error = on("/content/t/a", &Settings::IMAGE, |_| {}, &cast).expect_err("NFE");
    assert_eq!(
        error,
        "java.lang.NumberFormatException: For input string: \"x\""
    );
}

/// QL §14 #16–#17 and the module docs: `IS NOT NULL`, `IS NULL`, `IN`.
#[test]
fn existence_inexistence_and_lists() {
    let exists = |name: &str| Constraint::PropertyExistence {
        selector_name: "s".into(),
        property_name: name.into(),
    };
    let null = |name: &str| Constraint::PropertyInexistence {
        selector_name: "s".into(),
        property_name: name.into(),
    };
    assert!(holds("/content/t/a", &exists("jcr:content/title")));
    assert!(!holds("/content/t/e", &exists("p")));
    assert!(holds("/content/t/e", &null("p")));
    assert!(!holds("/content/t/a", &null("jcr:content/title")));
    assert!(holds("/content/t/a", &null("jcr:content/nope")));
    // A missing intermediate node: a match, unless the old check is on.
    assert!(holds("/content/t/e", &null("jcr:content/title")));
    assert!(holds("/content/t/a", &null("x/../p")));
    let old = Settings {
        use_old_inexistence_check: true,
        ..Settings::IMAGE
    };
    let under = |path: &str, constraint: &Constraint| {
        on(path, &old, |_| {}, constraint).expect("evaluates").0
    };
    assert!(!under("/content/t/e", &null("jcr:content/title")));
    assert!(!under("/content/t/a", &null("x/../p")));
    assert!(under("/content/t/a", &null("jcr:content/nope")));
    let list = |values: Vec<PropertyValue>| Constraint::In {
        operand1: property("p"),
        operand2: values.into_iter().map(StaticOperand::Literal).collect(),
    };
    assert!(holds("/content/t/d", &list(vec![string("z"), string("a")])));
    assert!(!holds("/content/t/b", &list(vec![string("z"), long(1)])));
    let n_in = Constraint::In {
        operand1: property("n"),
        operand2: vec![StaticOperand::Literal(string("2"))],
    };
    assert!(holds("/content/t/b", &n_in));
}

/// QL §8.6, QE §3.3: full text decided by the index; without one,
/// rejected and stopping, unless compared without an index.
#[test]
fn full_text_follows_the_index() {
    let contains = |property: Option<&str>, text: &str, negated| Constraint::FullTextSearch {
        selector_name: "s".into(),
        relative_path: None,
        property_name: (property.map(str::to_owned)).map(crate::java_text::JavaText::from),
        expression: StaticOperand::Literal(string(text)),
        negated,
    };
    let image = &Settings::IMAGE;
    let index = |row: &mut TestRow| row.full_text = true;
    assert_eq!(
        on(
            "/content/t/c",
            image,
            |_| {},
            &contains(None, "hello", false)
        ),
        Ok((false, true))
    );
    assert_eq!(
        on("/content/t/c", image, index, &contains(None, "x", false)),
        Ok((true, false))
    );
    assert_eq!(
        on(
            "/content/t/a",
            image,
            index,
            &contains(Some("title"), "x", false)
        ),
        Ok((false, false))
    );
    assert_eq!(
        on(
            "/content/t/a",
            image,
            index,
            &contains(Some("title"), "x", true)
        ),
        Ok((true, false))
    );
    let without = Settings {
        full_text_comparison_without_index: true,
        ..Settings::IMAGE
    };
    let text = |constraint: &Constraint| {
        on("/content/t/c", &without, |_| {}, constraint).expect("evaluates")
    };
    assert_eq!(text(&contains(None, "hello", false)), (true, false));
    assert_eq!(text(&contains(None, "hello", true)), (false, false));
    assert_eq!(text(&contains(Some("p"), "c", false)), (true, false));
    assert_eq!(text(&contains(None, "wor*", false)), (true, false));
    assert_eq!(negated_raw_text(&"  a or  b ".into()), "-a or -b");
    // AND stops when one child does, OR only when all do.
    let and = Constraint::And(vec![
        contains(None, "x", false),
        compare(property("p"), Operator::Equal, string("c")),
    ]);
    assert_eq!(on("/content/t/c", image, |_| {}, &and), Ok((false, true)));
    let or = Constraint::Or(vec![
        contains(None, "x", false),
        compare(property("p"), Operator::Equal, string("c")),
    ]);
    assert_eq!(on("/content/t/c", image, |_| {}, &or), Ok((true, false)));
    assert!(!holds("/content/t/c", &Constraint::Not(Box::new(or))));
}
