//! Table tests for the AST texts and keys: a case for every node kind
//! QL §9 lists, each AST built by hand.

use super::super::{QueryOptions, Traversal};
use super::*;
use crate::hashing::utf16_string_hash;
use crate::java_hash::{GenericJavaHashSet, JavaHashed};
use crate::java_number::BigDecimal;
use crate::query::model::values::{BinaryReference, Value};

fn string(text: &str) -> StaticOperand {
    StaticOperand::Literal(PropertyValue::single(
        PropertyType::String,
        Value::String(text.into()),
    ))
}

fn long(number: i64) -> StaticOperand {
    StaticOperand::Literal(PropertyValue::single(
        PropertyType::Long,
        Value::Long(number),
    ))
}

fn property(selector: &str, name: &str) -> DynamicOperand {
    DynamicOperand::PropertyValue {
        selector_name: selector.into(),
        property_name: name.into(),
        property_type: None,
    }
}

fn exists(selector: &str, name: &str) -> Constraint {
    Constraint::PropertyExistence {
        selector_name: selector.into(),
        property_name: name.into(),
    }
}

fn missing(selector: &str, name: &str) -> Constraint {
    Constraint::PropertyInexistence {
        selector_name: selector.into(),
        property_name: name.into(),
    }
}

fn equals(operand: DynamicOperand, value: StaticOperand) -> Constraint {
    Constraint::Comparison {
        operand1: operand,
        operator: Operator::Equal,
        operand2: value,
    }
}

fn selector(node_type_name: &str, name: &str) -> Selector {
    Selector {
        node_type: node_type_name.into(),
        node_type_name: Some(node_type_name.into()),
        is_mixin: false,
        selector_name: name.into(),
        matches_all_types: node_type_name == "nt:base",
        supertypes: GenericJavaHashSet::new(),
        primary_types: GenericJavaHashSet::new(),
        mixin_types: GenericJavaHashSet::new(),
    }
}

fn column(selector: &str, name: &str) -> Column {
    Column {
        selector_name: selector.into(),
        property_name: name.into(),
        column_name: name.into(),
        facet: false,
    }
}

fn query(source: Source, constraint: Option<Constraint>, orderings: Vec<Ordering>) -> Query {
    Query {
        columns: vec![column("a", "jcr:path")],
        source,
        constraint,
        orderings,
        distinct: false,
        explain: false,
        measure: false,
        internal: false,
        options: QueryOptions {
            traversal: Traversal::Default,
            ..QueryOptions::default()
        },
        statement: crate::java_text::JavaText::from(String::new()),
        limit: None,
        offset: None,
    }
}

// `ColumnImpl`, `FacetColumnImpl` and `quote`'s `]` doubling.
#[test]
fn columns() {
    assert_eq!(
        column("a", "jcr:path").to_string(),
        "[a].[jcr:path] as [jcr:path]"
    );
    let facet = Column {
        selector_name: "x]y".into(),
        property_name: "rep:facet(t)".into(),
        column_name: "f]]".into(),
        facet: true,
    };
    assert_eq!(facet.to_string(), "[x]]y].[rep:facet(t)] as [f]]]]]");
}

// `SelectorImpl` prints `jcr:nodeTypeName`, not the name as written.
#[test]
fn selectors() {
    let mut written = selector("nt:unstructured", "a");
    written.node_type = "{http://www.jcp.org/jcr/nt/1.0}unstructured".into();
    assert_eq!(written.to_string(), "[nt:unstructured] as [a]");
}

// `JoinImpl`, every `JoinType` and every `JoinConditionImpl`.
#[test]
fn joins_and_join_conditions() {
    let conditions = [
        (
            JoinCondition::Equi {
                selector1: "a".into(),
                property1: "x".into(),
                selector2: "b".into(),
                property2: "y".into(),
            },
            "[a].[x] = [b].[y]",
        ),
        (
            JoinCondition::SameNode {
                selector1: "a".into(),
                selector2: "b".into(),
                selector2_path: ".".into(),
            },
            "issamenode([a], [b], [.])",
        ),
        (
            JoinCondition::ChildNode {
                child: "a".into(),
                parent: "b".into(),
            },
            "ischildnode([a], [b])",
        ),
        (
            JoinCondition::DescendantNode {
                descendant: "a".into(),
                ancestor: "b".into(),
            },
            "isdescendantnode([a], [b])",
        ),
    ];
    for (condition, expected) in conditions {
        assert_eq!(condition.to_string(), expected);
    }
    let types = [
        (JoinType::Inner, "inner join"),
        (JoinType::LeftOuter, "left outer join"),
        (JoinType::RightOuter, "right outer join"),
    ];
    for (join_type, name) in types {
        let join = Join {
            left: Source::Selector(selector("nt:base", "a")),
            right: Source::Selector(selector("nt:file", "b")),
            join_type,
            condition: JoinCondition::ChildNode {
                child: "b".into(),
                parent: "a".into(),
            },
        };
        assert_eq!(
            Source::Join(Box::new(join)).to_string(),
            format!("[nt:base] as [a] {name} [nt:file] as [b] on ischildnode([b], [a])")
        );
    }
}

// `AndImpl` (a lone child unprotected), `OrImpl` and `NotImpl`, each
// child `protect`ed when its text holds a space.
#[test]
fn and_or_not() {
    let name = DynamicOperand::NodeName("a".into());
    let and = Constraint::And(vec![exists("a", "x"), equals(name, string("y"))]);
    assert_eq!(
        and.to_string(),
        "([a].[x] is not null) and (name([a]) = 'y')"
    );
    assert_eq!(
        Constraint::And(vec![exists("a", "x")]).to_string(),
        "[a].[x] is not null"
    );
    assert_eq!(
        Constraint::Or(vec![exists("a", "x")]).to_string(),
        "([a].[x] is not null)"
    );
    let or = Constraint::Or(vec![and, missing("a", "z")]);
    assert_eq!(
        or.to_string(),
        "(([a].[x] is not null) and (name([a]) = 'y')) or ([a].[z] is null)"
    );
    assert_eq!(
        Constraint::Not(Box::new(missing("a", "z"))).to_string(),
        "not ([a].[z] is null)"
    );
    // A child without a space is not wrapped.
    let bare = Constraint::And(vec![
        equals(DynamicOperand::Score("a".into()), long(1)),
        Constraint::Similar {
            selector_name: "a".into(),
            property_name: Some("p".into()),
            path_expression: StaticOperand::BindVariable("x".into()),
        },
    ]);
    assert_eq!(
        bare.to_string(),
        "(score([a]) = 1) and (similar([a].p, $x))"
    );
    let unspaced = Constraint::Not(Box::new(Constraint::SameNode {
        selector_name: "a".into(),
        path: "/x".into(),
    }));
    assert_eq!(unspaced.to_string(), "not (issamenode([a], [/x]))");
    let tight = Constraint::Or(vec![
        Constraint::ChildNode {
            selector_name: "a".into(),
            path: "/".into(),
        },
        Constraint::Spellcheck {
            selector_name: "a".into(),
            expression: StaticOperand::BindVariable("x".into()),
        },
    ]);
    assert_eq!(
        tight.to_string(),
        "(ischildnode([a], [/])) or (spellcheck([a], $x))"
    );
}

// `ComparisonImpl` with every `Operator`, `InImpl`, and the
// existence constraints.
#[test]
fn comparisons_in_and_existence() {
    let operators = [
        (Operator::Equal, "="),
        (Operator::NotEqual, "<>"),
        (Operator::GreaterThan, ">"),
        (Operator::GreaterOrEqual, ">="),
        (Operator::LessThan, "<"),
        (Operator::LessOrEqual, "<="),
        (Operator::Like, "like"),
    ];
    for (operator, text) in operators {
        let comparison = Constraint::Comparison {
            operand1: property("a", "x"),
            operator,
            operand2: string("v"),
        };
        assert_eq!(comparison.to_string(), format!("[a].[x] {text} 'v'"));
    }
    let within = Constraint::In {
        operand1: property("a", "x"),
        operand2: vec![
            string("v"),
            long(2),
            StaticOperand::BindVariable("b".into()),
        ],
    };
    assert_eq!(within.to_string(), "[a].[x] in('v', 2, $b)");
    assert_eq!(exists("a", "x").to_string(), "[a].[x] is not null");
    assert_eq!(missing("a", "x").to_string(), "[a].[x] is null");
}

// `FullTextSearchImpl` and `NotFullTextSearchImpl`.
#[test]
fn full_text_search() {
    let search = |relative_path: Option<&str>, property_name: Option<&str>, negated| {
        Constraint::FullTextSearch {
            selector_name: "a".into(),
            relative_path: relative_path.map(Into::into),
            property_name: property_name.map(Into::into),
            expression: string("it's"),
            negated,
        }
        .to_string()
    };
    assert_eq!(search(None, None, false), "contains([a].[*], 'it''s')");
    assert_eq!(search(None, Some("t"), false), "contains([a].[t], 'it''s')");
    assert_eq!(
        search(Some("c/d"), Some("t"), false),
        "contains([a].[c/d/t], 'it''s')"
    );
    assert_eq!(
        search(Some("c"), None, true),
        "not contains([a].[c/*], 'it''s')"
    );
}

// The path constraints and the function constraints.
#[test]
fn path_and_function_constraints() {
    let cases = [
        (
            Constraint::SameNode {
                selector_name: "a".into(),
                path: "/x".into(),
            },
            "issamenode([a], [/x])",
        ),
        (
            Constraint::ChildNode {
                selector_name: "a".into(),
                path: "/x]".into(),
            },
            "ischildnode([a], [/x]]])",
        ),
        (
            Constraint::DescendantNode {
                selector_name: "a".into(),
                path: "/".into(),
            },
            "isdescendantnode([a], [/])",
        ),
        (
            Constraint::Spellcheck {
                selector_name: "a".into(),
                expression: string("helo"),
            },
            "spellcheck([a], 'helo')",
        ),
        (
            Constraint::Suggest {
                selector_name: "a".into(),
                expression: string("he"),
            },
            "suggest([a], 'he')",
        ),
        (
            Constraint::Similar {
                selector_name: "a".into(),
                property_name: None,
                path_expression: string("/x"),
            },
            "similar([a], '/x')",
        ),
        (
            Constraint::Similar {
                selector_name: "a".into(),
                property_name: Some("p]".into()),
                path_expression: string("/x"),
            },
            "similar([a].p], '/x')",
        ),
        (
            Constraint::Native {
                selector_name: "a".into(),
                language: "lucene".into(),
                expression: string("title:x"),
            },
            "native([a], [lucene], 'title:x')",
        ),
    ];
    for (constraint, expected) in cases {
        assert_eq!(constraint.to_string(), expected);
    }
}

// Every `DynamicOperandImpl`.
#[test]
fn dynamic_operands() {
    let typed = |property_type| DynamicOperand::PropertyValue {
        selector_name: "a".into(),
        property_name: "c/x".into(),
        property_type: Some(property_type),
    };
    assert_eq!(property("a", "c/x").to_string(), "[a].[c/x]");
    assert_eq!(
        typed(PropertyType::WeakReference).to_string(),
        "property([a].[c/x], 'weakreference')"
    );
    assert_eq!(
        typed(PropertyType::Uri).to_string(),
        "property([a].[c/x], 'uri')"
    );
    let x = || Box::new(property("a", "x"));
    let cases = [
        (DynamicOperand::Length(x()), "length([a].[x])"),
        (DynamicOperand::NodeName("a".into()), "name([a])"),
        (DynamicOperand::NodeLocalName("a".into()), "localname([a])"),
        (DynamicOperand::Path("a".into()), "path([a])"),
        (DynamicOperand::Score("a".into()), "score([a])"),
        (DynamicOperand::LowerCase(x()), "lower([a].[x])"),
        (DynamicOperand::UpperCase(x()), "upper([a].[x])"),
        (
            DynamicOperand::Coalesce(x(), Box::new(DynamicOperand::First(x()))),
            "coalesce([a].[x], first([a].[x]))",
        ),
        (DynamicOperand::First(x()), "first([a].[x])"),
    ];
    for (operand, expected) in cases {
        assert_eq!(operand.to_string(), expected);
    }
}

// `LiteralImpl` for every type, `BindVariableValueImpl`, and a
// pending cast.
#[test]
fn static_operands() {
    let literal = |property_type, value| {
        StaticOperand::Literal(PropertyValue::single(property_type, value)).to_string()
    };
    assert_eq!(string("a'b''").to_string(), "'a''b'''''");
    assert_eq!(long(-12).to_string(), "-12");
    assert_eq!(long(i64::MIN).to_string(), "-9223372036854775808");
    assert_eq!(
        literal(PropertyType::Double, Value::Double(1.5)),
        "cast('1.5' as double)"
    );
    assert_eq!(
        literal(PropertyType::Double, Value::Double(1e20)),
        "cast('1.0E20' as double)"
    );
    let decimal = BigDecimal::parse("1.50").expect("decimal");
    assert_eq!(
        literal(PropertyType::Decimal, Value::Decimal(decimal)),
        "cast('1.50' as decimal)"
    );
    assert_eq!(
        literal(PropertyType::Boolean, Value::Boolean(true)),
        "cast('true' as boolean)"
    );
    assert_eq!(
        literal(
            PropertyType::Date,
            Value::Date("2012-03-28T15:56:18.327+02:00".into())
        ),
        "cast('2012-03-28T15:56:18.327+02:00' as date)"
    );
    assert_eq!(
        literal(
            PropertyType::Binary,
            Value::Binary(BinaryReference::Bytes(b"x'".to_vec()))
        ),
        "cast('x''' as binary)"
    );
    let named = [
        (PropertyType::Name, "name"),
        (PropertyType::Path, "path"),
        (PropertyType::Reference, "reference"),
        (PropertyType::WeakReference, "weakreference"),
        (PropertyType::Uri, "uri"),
    ];
    for (property_type, name) in named {
        assert_eq!(
            literal(property_type, Value::String("v".into())),
            format!("cast('v' as {name})")
        );
    }
    assert_eq!(StaticOperand::BindVariable("x".into()).to_string(), "$x");
    let pending = StaticOperand::Cast {
        value: PropertyValue::single(PropertyType::String, Value::String("10".into())),
        target: Some(PropertyType::Long),
    };
    assert_eq!(pending.to_string(), "10");
    let failing = StaticOperand::Cast {
        value: PropertyValue::single(PropertyType::String, Value::String("x".into())),
        target: Some(PropertyType::Long),
    };
    assert_eq!(failing.to_string(), "'x'");
}

// `OrderingImpl` prints `Order.name()`.
#[test]
fn orderings() {
    let ascending = Ordering {
        operand: property("a", "x"),
        descending: false,
    };
    let descending = Ordering {
        operand: DynamicOperand::Score("a".into()),
        descending: true,
    };
    assert_eq!(ascending.to_string(), "[a].[x] ASCENDING");
    assert_eq!(descending.to_string(), "score([a]) DESCENDING");
}

// `QueryImpl` and `UnionQueryImpl`.
#[test]
fn statements() {
    let ordering = Ordering {
        operand: property("a", "x"),
        descending: true,
    };
    let plain = query(Source::Selector(selector("nt:base", "a")), None, Vec::new());
    assert_eq!(
        Statement::Query(plain).to_string(),
        "select [a].[jcr:path] as [jcr:path] from [nt:base] as [a]"
    );
    let mut full = query(
        Source::Selector(selector("nt:base", "a")),
        Some(exists("a", "x")),
        vec![ordering.clone(), ordering.clone()],
    );
    full.columns.push(column("a", "x"));
    assert_eq!(
        full.to_string(),
        "select [a].[jcr:path] as [jcr:path], [a].[x] as [x] from [nt:base] as [a] \
         where [a].[x] is not null order by [a].[x] DESCENDING, [a].[x] DESCENDING"
    );
    let side = |path: &str| {
        Statement::Query(query(
            Source::Selector(selector("nt:base", "a")),
            Some(Constraint::DescendantNode {
                selector_name: "a".into(),
                path: path.into(),
            }),
            vec![ordering.clone()],
        ))
    };
    let union = |all| Union {
        left: side("/x"),
        right: side("/y"),
        all,
        orderings: vec![ordering.clone()],
        explain: false,
        measure: false,
        internal: false,
        limit: None,
        offset: None,
    };
    let branch = |path| {
        format!(
            "select [a].[jcr:path] as [jcr:path] from [nt:base] as [a] \
             where isdescendantnode([a], [{path}]) order by [a].[x] DESCENDING"
        )
    };
    assert_eq!(
        Statement::Union(Box::new(union(false))).to_string(),
        format!(
            "{} union {} order by [a].[x] DESCENDING",
            branch("/x"),
            branch("/y")
        )
    );
    let mut all = union(true);
    all.orderings.clear();
    assert_eq!(
        all.to_string(),
        format!("{} union all {}", branch("/x"), branch("/y"))
    );
}

// `toString().hashCode()`, checked against Java's `String.hashCode`
// of the same texts, worked out independently.
#[test]
fn constraints_hash_by_text() {
    // `PropertyExistenceImpl`/`PropertyInexistenceImpl` override it:
    // `"s".hashCode() * 31 + "p".hashCode()` = 115 * 31 + 112, the same
    // for both classes (the Oak 1.90.0 vectors of 1330 order the union
    // members by it).
    assert_eq!(missing("s", "p").java_hash_code(), 3677);
    assert_eq!(exists("s", "p").java_hash_code(), 3677);
    assert!(!missing("s", "p").java_equals(&exists("s", "p")));
    assert_eq!(property("s", "x").java_hash_code(), -1_756_809_481);
    // `List.hashCode()` of the children: (31 + 3677) * 31 + 3677.
    let and = Constraint::And(vec![missing("s", "p"), exists("s", "p")]);
    assert_eq!(and.java_hash_code(), 118_625);
    let or = Constraint::Or(vec![missing("s", "p"), exists("s", "p")]);
    assert_eq!(or.java_hash_code(), 118_625);
    // `InImpl`: its operand's hash.
    let within = Constraint::In {
        operand1: property("s", "x"),
        operand2: vec![string("a"), string("b")],
    };
    assert_eq!(within.java_hash_code(), -1_756_809_481);
}

// Oak's `equals`, including its asymmetry: a text-compared constraint
// equals a one-child `AndImpl` of the same text, not the reverse.
#[test]
fn constraint_equality() {
    let lone = Constraint::And(vec![exists("s", "p")]);
    assert!(exists("s", "p").java_equals(&lone));
    assert!(!lone.java_equals(&exists("s", "p")));
    assert!(lone.java_equals(&Constraint::And(vec![exists("s", "p")])));
    let and = Constraint::And(vec![missing("s", "p"), exists("s", "p")]);
    let or = Constraint::Or(vec![missing("s", "p"), exists("s", "p")]);
    assert!(!and.java_equals(&or));
    assert!(!and.java_equals(&Constraint::And(vec![exists("s", "p"), missing("s", "p")])));
    // `InImpl`: equal operand and equal value sets, in any order and
    // with repeats.
    let within = |values| Constraint::In {
        operand1: property("s", "x"),
        operand2: values,
    };
    let first = within(vec![string("a"), long(1), string("a")]);
    assert!(first.java_equals(&within(vec![long(1), string("a")])));
    assert!(!first.java_equals(&within(vec![long(1), string("b")])));
    assert!(!first.java_equals(&within(vec![long(1)])));
    // An `InImpl` is equal only to an `InImpl`.
    let single = within(vec![string("a")]);
    assert!(!single.java_equals(&equals(property("s", "x"), string("a"))));
    // Other constraints compare their texts.
    let typed = equals(
        DynamicOperand::PropertyValue {
            selector_name: "s".into(),
            property_name: "x".into(),
            property_type: Some(PropertyType::Long),
        },
        long(1),
    );
    assert!(typed.java_equals(&typed.clone()));
    assert!(!typed.java_equals(&equals(property("s", "x"), long(1))));
    assert!(
        Constraint::Not(Box::new(exists("s", "p")))
            .java_equals(&Constraint::Not(Box::new(exists("s", "p"))))
    );
}

// `DynamicOperandImpl`: text hash and text equality.
#[test]
fn dynamic_operand_keys() {
    let lower = DynamicOperand::LowerCase(Box::new(property("s", "x")));
    assert_eq!(lower.java_hash_code(), utf16_string_hash("lower([s].[x])"));
    assert!(lower.java_equals(&DynamicOperand::LowerCase(Box::new(property("s", "x")))));
    assert!(!lower.java_equals(&DynamicOperand::UpperCase(Box::new(property("s", "x")))));
}

// A text holding a supplementary character hashes over its UTF-16
// units, as `String.hashCode` does.
#[test]
fn hashes_run_over_utf16_units() {
    let hash = |text: &str| {
        text.encode_utf16().fold(0i32, |hash, unit| {
            hash.wrapping_mul(31).wrapping_add(i32::from(unit))
        })
    };
    let constraint = exists("s", "\u{1F600}");
    let expected = hash("s").wrapping_mul(31).wrapping_add(hash("\u{1F600}"));
    assert_eq!(constraint.java_hash_code(), expected);
    let not = Constraint::Not(Box::new(exists("s", "\u{1F600}")));
    assert_eq!(not.java_hash_code(), hash(&not.to_string()));
}

#[test]
fn deep_nested_not_hashes_and_renders_linearly() {
    let mut node = Constraint::Comparison {
        operand1: DynamicOperand::PropertyValue {
            selector_name: "s".into(),
            property_name: "p".into(),
            property_type: None,
        },
        operator: Operator::Equal,
        operand2: StaticOperand::Literal(PropertyValue::single(PropertyType::Long, Value::Long(1))),
    };
    for _ in 0..2_500 {
        node = Constraint::Not(Box::new(node));
    }
    work::take();
    let started = std::time::Instant::now();
    let hash = node.java_hash_code();
    let ops_hash = work::take();
    let text = node.java_text();
    let ops_text = work::take();

    assert_eq!(hash, text.hash_code());
    assert!(ops_hash <= 3_000, "unexpected hash ops: {ops_hash}");
    assert!(ops_text <= 3_000, "unexpected text ops: {ops_text}");
    assert!(started.elapsed().as_secs_f64() < 1.0);
    assert!(constraint_needs_parentheses(&node));
}

#[test]
fn in_constraint_equality_handles_empty_duplicates_and_large_sets() {
    let prop = property("s", "p");
    let make_in = |values: Vec<StaticOperand>| Constraint::In {
        operand1: prop.clone(),
        operand2: values,
    };

    let empty = make_in(Vec::new());
    let single = make_in(vec![long(1)]);
    assert!(empty.java_equals(&make_in(Vec::new())));
    assert!(!empty.java_equals(&single));
    assert!(!single.java_equals(&empty));
    assert_eq!(empty.java_hash_code(), prop.java_hash_code());

    let first: Vec<StaticOperand> = (0..100).map(long).chain(Some(long(42))).collect();
    let reversed: Vec<StaticOperand> = (0..100).rev().map(long).collect();
    let modified: Vec<StaticOperand> = (1..=100).map(long).collect();
    let c1 = make_in(first);
    let c2 = make_in(reversed);
    let c3 = make_in(modified);
    assert!(c1.java_equals(&c2));
    assert!(!c1.java_equals(&c3));
    assert_eq!(c1.java_hash_code(), c2.java_hash_code());
}

#[test]
fn operand_strong_hash_and_constraint_work_units_distinguish_collisions_and_scale() {
    let make_str = |bits: usize| {
        let mut s = String::with_capacity(20);
        for bit in 0..10 {
            s.push_str(if (bits >> bit) & 1 == 0 { "Aa" } else { "BB" });
        }
        string(&s)
    };
    let a = make_str(0);
    let b = make_str(1);
    assert_eq!(a.java_hash_code(), b.java_hash_code());
    assert_ne!(operand_strong_hash(&a), operand_strong_hash(&b));

    let large = Constraint::Comparison {
        operand1: property("s", "p"),
        operator: Operator::Equal,
        operand2: string(&"x".repeat(4096)),
    };
    assert!(constraint_work_units(&large) > 4096);
}
