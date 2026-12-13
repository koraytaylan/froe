use super::super::joins::test_row::{TestRow, long, string, strings, with};
use super::super::tests::{compare, holds, on, property as own};
use super::*;
use crate::query::model::ast::Operator;
use crate::query::model::settings::Settings;

fn property(selector: &str, name: &str) -> DynamicOperand {
    DynamicOperand::PropertyValue {
        selector_name: selector.into(),
        property_name: name.into(),
        property_type: None,
    }
}

/// The operand's value on the row, or the error's `class: message`.
fn value(row: &TestRow, operand: &DynamicOperand) -> Result<Option<PropertyValue>, String> {
    with(&["s", "t"], &[], &Settings::IMAGE, |evaluator| {
        evaluator
            .current_property(operand, row)
            .map(|current| current.map(|current| current.value))
            .map_err(|error| format!("{}: {}", error.java_class, error.message.lossy()))
    })
}

#[test]
fn paths_split_and_join_as_path_utils_does() {
    assert_eq!(parent_path("/a/b"), "/a");
    assert_eq!(parent_path("/a"), "/");
    assert_eq!(parent_path("/"), "/");
    assert_eq!(parent_path("a"), "");
    assert_eq!(path_name("/a/b"), "b");
    assert_eq!(path_name("/"), "");
    assert_eq!(path_elements("/a//b/"), ["a", "", "b"]);
    assert_eq!(path_elements("../x"), ["..", "x"]);
    assert_eq!(path_elements(""), Vec::<&str>::new());
    assert!(is_hidden_path("/a/:b") && is_hidden_path(":x") && !is_hidden_path("/a:b"));
}

/// QL §14 #16 and §11.4: relative names walk `..`, `.` and children;
/// a missing node or the root's parent reads as null.
#[test]
fn relative_properties_walk_the_tree() {
    let row = TestRow::s1(&[Some("/content/t/a")]);
    let at = |name| value(&row, &property("s", name));
    assert_eq!(at("jcr:content/title"), Ok(Some(string("inner"))));
    assert_eq!(at("./jcr:content/../p"), Ok(Some(string("a"))));
    assert_eq!(
        at("x/../p"),
        Ok(Some(string("a"))),
        "no existence check mid-walk"
    );
    assert_eq!(at("../b/tags"), Ok(Some(strings(&["x", "y"]))));
    assert_eq!(at("nope/title"), Ok(None));
    assert_eq!(at("../../../../../p"), Ok(None));
    assert_eq!(at("missing"), Ok(None));
    let outer = TestRow::s1(&[None]);
    assert_eq!(value(&outer, &property("s", "p")), Ok(None));
}

/// QL §12.2: `jcr:path`, the index columns and `SCORE()`.
#[test]
fn pseudo_properties_read_the_row_and_the_index() {
    let mut row = TestRow::s1(&[Some("/content/t/a")]);
    let at = |row: &TestRow, name| value(row, &property("s", name));
    assert_eq!(at(&row, "jcr:path"), Ok(Some(string("/content/t/a"))));
    assert_eq!(
        at(&row, "jcr:content/jcr:path"),
        Ok(Some(string("/content/t/a")))
    );
    assert_eq!(at(&row, "jcr:score"), Ok(None));
    let score = DynamicOperand::Score("s".into());
    let zero = PropertyValue::single(PropertyType::Double, Value::Double(0.0));
    assert_eq!(value(&row, &score), Ok(Some(zero)));
    let half = PropertyValue::single(PropertyType::Double, Value::Double(0.5));
    row.columns.push((0, "jcr:score".into(), half.clone()));
    row.columns
        .push((0, "rep:excerpt(.)".into(), string("<b>x</b>")));
    assert_eq!(value(&row, &score), Ok(Some(half)));
    assert_eq!(at(&row, "rep:excerpt(.)"), Ok(Some(string("<b>x</b>"))));
    // A virtual row reads index columns even off the tree; a real
    // property of the root's parent is Oak's `NullPointerException`.
    row.virtual_row = true;
    assert_eq!(at(&row, "nope/jcr:score").map(|v| v.is_some()), Ok(true));
    assert_eq!(
        at(&row, "../../../../p"),
        Err(format!("java.lang.NullPointerException: {NULL_TREE}"))
    );
}

/// QL §11.4: `*` collects every property below, merged to one value.
#[test]
fn asterisks_aggregate_in_tree_order() {
    let row = TestRow::s1(&[Some("/content/t/a"), Some("/content/t")]);
    let typed = |name: &str, property_type| DynamicOperand::PropertyValue {
        selector_name: "s".into(),
        property_name: name.into(),
        property_type: Some(property_type),
    };
    let mixed = strings(&["a", "1", "2020-01-01T00:00:00.000Z"]);
    assert_eq!(value(&row, &property("s", "*")), Ok(Some(mixed)));
    assert_eq!(
        value(&row, &typed("*", PropertyType::Long)),
        Ok(Some(long(1)))
    );
    assert_eq!(value(&row, &typed("*", PropertyType::Name)), Ok(None));
    // Children in tree order; one LONG per child → a LONG array.
    let longs = PropertyValue::array(
        PropertyType::Long,
        vec![Value::Long(1), Value::Long(2), Value::Long(10)],
    );
    assert_eq!(value(&row, &property("t", "*/n")), Ok(Some(longs)));
    // Single STRINGs and a STRING array: their STRING reads.
    let p = strings(&["a", "b", "c", "a", "c", "é"]);
    assert_eq!(value(&row, &property("t", "*/p")), Ok(Some(p)));
    assert_eq!(
        value(&row, &property("t", "*/title")),
        Ok(Some(string("Hello World")))
    );
    assert_eq!(
        value(&row, &property("t", "*/*/title")),
        Ok(Some(string("inner")))
    );
}

/// QL §11.3, §14 #15: `LENGTH` counts UTF-8 bytes of a stored value,
/// UTF-16 units of an in-memory one, and fails on an array.
#[test]
fn length_follows_the_state_that_holds_the_value() {
    let row = TestRow::s1(&[Some("/content/t/é")]);
    let length = |operand| DynamicOperand::Length(Box::new(operand));
    assert_eq!(value(&row, &length(property("s", "p"))), Ok(Some(long(2))));
    let lower = DynamicOperand::LowerCase(Box::new(property("s", "p")));
    assert_eq!(value(&row, &length(lower)), Ok(Some(long(1))));
    assert_eq!(value(&row, &length(property("s", "q"))), Ok(None));
    let multi = TestRow::s1(&[Some("/content/t/d")]);
    assert_eq!(
        value(&multi, &length(property("s", "p"))),
        Err(
            "java.lang.IllegalArgumentException: LENGTH(x) on multi-valued property is not \
             supported"
                .into()
        )
    );
    let bytes = PropertyValue::single(
        PropertyType::Binary,
        Value::Binary(BinaryReference::Bytes(vec![0xff; 3])),
    );
    let current = Current::memory(bytes);
    assert_eq!(
        size(&current, crate::query::model::values::conversion::NO_STORE),
        Ok(3)
    );
}

/// QL §4.8: the node functions and the string functions.
#[test]
fn functions_of_the_node_and_of_values() {
    let row = TestRow::s1(&[Some("/content/t/a/jcr:content"), None]);
    let name = |value: &str| PropertyValue::single(PropertyType::Name, Value::String(value.into()));
    assert_eq!(
        value(&row, &DynamicOperand::NodeName("s".into())),
        Ok(Some(name("jcr:content")))
    );
    assert_eq!(
        value(&row, &DynamicOperand::NodeLocalName("s".into())),
        Ok(Some(string("content")))
    );
    assert_eq!(
        value(&row, &DynamicOperand::Path("s".into())),
        Ok(Some(string("/content/t/a/jcr:content")))
    );
    assert_eq!(value(&row, &DynamicOperand::NodeName("t".into())), Ok(None));
    let upper = |operand| DynamicOperand::UpperCase(Box::new(operand));
    let c = TestRow::s1(&[Some("/content/t/c")]);
    assert_eq!(
        value(&c, &upper(property("s", "title"))),
        Ok(Some(string("HELLO WORLD")))
    );
    assert_eq!(java_upper_case("straße"), "STRASSE");
    assert_eq!(java_lower_case("İ"), "i\u{307}");
    let d = TestRow::s1(&[Some("/content/t/d")]);
    assert_eq!(
        value(&d, &upper(property("s", "p"))),
        Ok(Some(strings(&["A", "C"])))
    );
    let first = |operand| DynamicOperand::First(Box::new(operand));
    assert_eq!(value(&d, &first(property("s", "p"))), Ok(Some(string("a"))));
    assert_eq!(value(&c, &first(property("s", "n"))), Ok(Some(long(10))));
    let coalesce = DynamicOperand::Coalesce(
        Box::new(property("s", "title")),
        Box::new(property("s", "p")),
    );
    assert_eq!(value(&d, &coalesce), Ok(Some(strings(&["a", "c"]))));
    assert_eq!(value(&c, &coalesce), Ok(Some(string("Hello World"))));
}

/// QL §4.9, §14 #11, §13.4: literals, bind values and casts.
#[test]
fn static_values_bind_and_cast() {
    let bindings = vec![("v".to_owned(), long(1)), ("v".to_owned(), long(2))];
    with(&["s"], &bindings, &Settings::IMAGE, |evaluator| {
        let bound = evaluator.static_value(&StaticOperand::BindVariable("v".into()));
        assert_eq!(bound, Ok(long(2)));
        let unset = evaluator
            .static_value(&StaticOperand::BindVariable("w".into()))
            .expect_err("unset");
        assert_eq!(unset.message, "Bind variable value not set: w");
        let cast = StaticOperand::Cast {
            value: string("x"),
            target: Some(PropertyType::Long),
        };
        let error = evaluator.static_value(&cast).expect_err("not a long");
        assert_eq!(
            (error.java_class.as_str(), error.message.lossy()),
            ("java.lang.NumberFormatException", "For input string: \"x\"")
        );
    });
}

/// QL §14 #12–#15: `LIKE`, `NAME()`, `LOCALNAME()`, `LENGTH()`.
#[test]
fn functions_compare_as_oak_does() {
    let lower = DynamicOperand::LowerCase(Box::new(own("title")));
    assert!(holds(
        "/content/t/c",
        &compare(lower, Operator::Like, string("hello%"))
    ));
    let name = DynamicOperand::NodeName("s".into());
    assert!(holds(
        "/content/t/a",
        &compare(name.clone(), Operator::Equal, string("a"))
    ));
    let inner = "/content/t/a/jcr:content";
    assert!(holds(
        inner,
        &compare(name, Operator::Equal, string("jcr:content"))
    ));
    let local = DynamicOperand::NodeLocalName("s".into());
    assert!(!holds(
        inner,
        &compare(local.clone(), Operator::Like, string("jcr%"))
    ));
    assert!(holds(
        inner,
        &compare(local, Operator::Like, string("c_nt%"))
    ));
    let length = compare(
        DynamicOperand::Length(Box::new(own("p"))),
        Operator::Equal,
        long(1),
    );
    assert!(holds("/content/t/a", &length));
    let error = on("/content/t/d", &Settings::IMAGE, |_| {}, &length).expect_err("multi");
    assert!(error.ends_with("LENGTH(x) on multi-valued property is not supported"));
}
