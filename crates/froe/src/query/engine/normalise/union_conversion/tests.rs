use super::*;
use crate::content::NodeState;
use crate::content::property::PropertyType;
use crate::query::language::sql2::{Dialect, ParseOptions, parse};
use crate::query::model::ast::DynamicOperand;
use crate::writer::content_edit::fixture::{Node as FixtureNode, write, writer};

fn parse_query(statement: &str) -> Query {
    let types = FixtureNode::typed("rep:NodeTypes").child(
        "nt:base",
        FixtureNode::typed("rep:NodeType")
            .prop("jcr:nodeTypeName", PropertyType::Name, "nt:base")
            .boolean("jcr:isMixin", false)
            .names("rep:namedSingleValuedProperties", &["jcr:primaryType"]),
    );
    let root = FixtureNode::typed("rep:root").child(
        "jcr:system",
        FixtureNode::typed("rep:system").child("jcr:nodeTypes", types),
    );
    let mut w = writer();
    let head = write(&mut w, &root);
    let segments = w.finish().unwrap();
    let state = NodeState::new(&segments, head);
    let units: Vec<u16> = statement.encode_utf16().collect();
    let options = ParseOptions {
        dialect: Dialect::Sql2,
        allow_literals: true,
    };
    match parse(&units, options, &state).expect(statement) {
        Statement::Query(query) => query,
        Statement::Union(_) => panic!("unexpected union: {statement}"),
    }
}

#[test]
fn add_to_union_list_bounds_exponential_step_blowup() {
    fn flatten_and(constraint: Constraint, out: &mut Vec<Constraint>) {
        match constraint {
            Constraint::And(children) => {
                for child in children {
                    flatten_and(child, out);
                }
            }
            other => out.push(other),
        }
    }

    let factor = "([a] = 1 or ([a] = 1 and [a] = 1))";
    let mut factors = vec![factor; 30];
    factors.push("([b] = 1 or [b] = 2)");
    let sql = format!("select * from [nt:base] where {}", factors.join(" and "));
    let mut parsed = parse_query(&sql);

    let start = std::time::Instant::now();
    // Left-deep binary `AND` from SQL-2 parsing hits `MAX_UNION_EXPANSION_STEPS`
    // at an inner `AND` (`Oversized`), which its parent `AND` turns into `Ok(None)`.
    assert!(alternative(&parsed, &Settings::IMAGE).unwrap().is_none());
    assert!(
        start.elapsed() < std::time::Duration::from_secs(10),
        "left-deep union expansion took {:?}",
        start.elapsed()
    );

    // Flatten the `AND` spine into one 31-child `Constraint::And`: hits the
    // step cap directly in `add_to_union_list` and returns `STACK_DEPTH`.
    let mut flat = Vec::new();
    flatten_and(parsed.constraint.take().unwrap(), &mut flat);
    parsed.constraint = Some(Constraint::And(flat));

    let start = std::time::Instant::now();
    let err = alternative(&parsed, &Settings::IMAGE).unwrap_err();
    assert_eq!(err.refusal, Some(STACK_DEPTH));
    assert!(
        err.message.lossy().contains("expansion budget exceeded"),
        "{err}"
    );
    assert!(
        start.elapsed() < std::time::Duration::from_secs(15),
        "flat union expansion took {:?}",
        start.elapsed()
    );
}

#[test]
fn pure_and_spine_skips_flattening_every_prefix() {
    on_sized_thread(|| {
        let terms: Vec<_> = (0..4_000).map(|i| format!("[p{i}] = 1")).collect();
        let parsed = parse_query(&format!(
            "select * from [nt:base] where {}",
            terms.join(" and ")
        ));
        let mut conversion = Conversion::new(&Settings::IMAGE);
        let members = conversion
            .convert(parsed.constraint.as_ref().unwrap())
            .unwrap();
        assert!(matches!(members, Members::NoOr));
        assert_eq!(conversion.flattened_nodes, 0);
        Ok(())
    })
    .expect("sized thread succeeds");
}

#[test]
fn collapsed_union_still_exposes_or_to_parent_and() {
    let parsed = parse_query(
        "select * from [nt:base] where ([a] = 1 or [a] = 1) and ([b] = 1 or [b] = 1) and [c] = 1",
    );
    let mut conversion = Conversion::new(&Settings::IMAGE);
    let result = conversion
        .convert(parsed.constraint.as_ref().unwrap())
        .unwrap();
    assert!(matches!(result, Members::Empty));
}

#[test]
fn deep_and_spine_with_wide_or_refuses_before_copying() {
    crate::query::engine::normalise::on_sized_thread(|| {
        let and_terms: Vec<String> = (1..=2_998).map(|i| format!("[p{i}] = 1")).collect();
        let or_terms: Vec<String> = (1..=1_000).map(|i| format!("[q{i}] = 1")).collect();
        let sql = format!(
            "select * from [nt:base] where ({}) and ({})",
            and_terms.join(" and "),
            or_terms.join(" or ")
        );
        let parsed = parse_query(&sql);

        // The SQL is small, but copying the same AND into all 1,000
        // branches would materialise nearly six million constraint nodes.
        let err = alternative(&parsed, &Settings::IMAGE).unwrap_err();
        assert_eq!(err.refusal, Some("R-query-heap"));
        Ok(())
    })
    .expect("sized thread succeeds");
}

#[test]
fn aggregate_budget_includes_metadata_and_recomposed_text() {
    use crate::query::model::ast::{Ordering, Source};

    let base = left_deep_in_query(400, 1);
    let long = "x".repeat(180_000);
    let check = |query: &Query| {
        let err = alternative(query, &Settings::IMAGE).unwrap_err();
        assert_eq!(err.refusal, Some("R-query-heap"));
    };

    let mut columns = base.clone();
    columns.columns[0].column_name = long.as_str().into();
    check(&columns);

    let mut source = base.clone();
    let Source::Selector(selector) = &mut source.source else {
        unreachable!()
    };
    selector.primary_types.insert(long.clone());
    check(&source);

    let mut order = base.clone();
    order.orderings.push(Ordering {
        operand: DynamicOperand::NodeName(long.clone()),
        descending: false,
    });
    check(&order);

    let mut options = base.clone();
    options.options.prefetch.push(long.clone());
    check(&options);

    let mut text = base;
    text.statement = format!("select * from [nt:base] /*{long}*/ where [p] = 1").into();
    check(&text);
    text.statement =
        format!("select * from [nt:base] where [p] = 1 order by [p] /*{long}*/").into();
    check(&text);
}

#[test]
fn deep_not_alternative_completes_linearly() {
    use crate::query::model::ast::{Operator, StaticOperand, work};
    use crate::query::model::values::{PropertyValue, Value};

    on_sized_thread(|| {
        // Deep nested NOT(...) with Conversion::tree_hash + alternative.
        let leaf = Constraint::Comparison {
            operand1: DynamicOperand::PropertyValue {
                selector_name: "nt:base".into(),
                property_name: "p".into(),
                property_type: None,
            },
            operator: Operator::Equal,
            operand2: StaticOperand::Literal(PropertyValue::single(
                PropertyType::Long,
                Value::Long(1),
            )),
        };
        let mut deep_not = leaf.clone();
        for _ in 0..2_000 {
            deep_not = Constraint::Not(Box::new(deep_not));
        }
        assert_eq!(deep_not.java_hash_code(), deep_not.java_text().hash_code());

        let mut not_query = parse_query("select * from [nt:base] where [a] = 1 or [b] = 2");
        not_query.constraint = Some(Constraint::Or(vec![deep_not, leaf]));
        work::take();
        let not_alt =
            alternative(&not_query, &Settings::IMAGE)?.expect("deep NOT OR produces union");
        let ops_not = work::take();
        assert!(ops_not < 20_000, "unexpected work for deep NOT: {ops_not}");
        assert!(matches!(not_alt, Statement::Union(_)));
        Ok(())
    })
    .expect("sized thread succeeds");
}

fn union_branch_count(statement: &Statement) -> usize {
    let mut count = 1usize;
    let mut cursor = statement;
    while let Statement::Union(union) = cursor {
        count += 1;
        cursor = &union.right;
    }
    count
}

fn left_deep_in_query(terms: usize, operands_per_in: usize) -> Query {
    use crate::query::model::values::{PropertyValue, Value};

    let prop = DynamicOperand::PropertyValue {
        selector_name: "nt:base".into(),
        property_name: "a".into(),
        property_type: None,
    };
    let make_in = |idx: usize| -> Constraint {
        let base = (idx * operands_per_in) as i64;
        let operand2 = (0..operands_per_in)
            .map(|offset| {
                StaticOperand::Literal(PropertyValue::single(
                    PropertyType::Long,
                    Value::Long(base + offset as i64),
                ))
            })
            .collect();
        Constraint::In {
            operand1: prop.clone(),
            operand2,
        }
    };
    let mut expr = make_in(0);
    for idx in 1..terms {
        expr = Constraint::Or(vec![expr, make_in(idx)]);
    }
    let mut parsed = parse_query("select * from [nt:base] where [a] = 0");
    parsed.constraint = Some(expr);
    parsed
}

#[test]
fn left_deep_in_or_chain_completes_quickly_without_cubic_blowup() {
    // 500 distinct IN terms on the same property (50 operands each) stay within
    // the work budget and convert to a 500-branch union without copying or
    // operand cloning.
    let small = left_deep_in_query(500, 50);
    let started_small = std::time::Instant::now();
    let union = alternative(&small, &Settings::IMAGE)
        .expect("500-term IN OR stays within work budget")
        .expect("produces a union");
    assert!(
        started_small.elapsed() < std::time::Duration::from_secs(2),
        "500-term left-deep IN OR took {:?}",
        started_small.elapsed()
    );
    assert_eq!(union_branch_count(&union), 500);

    // 2,000 distinct IN terms on the same property (50 operands each): completes
    // quickly without O(N^3 * M) blowup and stops cleanly at the work budget.
    let large = left_deep_in_query(2_000, 50);
    let started_large = std::time::Instant::now();
    let err = alternative(&large, &Settings::IMAGE).unwrap_err();
    assert_eq!(err.refusal, Some(STACK_DEPTH));
    assert!(
        started_large.elapsed() < std::time::Duration::from_secs(2),
        "2000-term left-deep IN OR took {:?}",
        started_large.elapsed()
    );
}

#[test]
fn crafted_hash_colliding_or_chain_returns_stack_depth() {
    use crate::query::model::ast::Operator;
    use crate::query::model::values::{PropertyValue, Value};

    let prop = DynamicOperand::PropertyValue {
        selector_name: "nt:base".into(),
        property_name: "a".into(),
        property_type: None,
    };
    // `"Aa".hashCode() == "BB".hashCode()`, so 2^11 = 2,048 distinct 22-char
    // strings share the exact same Java String hash and Constraint hash.
    let make_colliding_comparison = |bits: usize| -> Constraint {
        let mut literal = String::with_capacity(22);
        for bit in 0..11 {
            literal.push_str(if (bits >> bit) & 1 == 0 { "Aa" } else { "BB" });
        }
        Constraint::Comparison {
            operand1: prop.clone(),
            operator: Operator::Equal,
            operand2: StaticOperand::Literal(PropertyValue::single(
                PropertyType::String,
                Value::String(literal.into()),
            )),
        }
    };

    let first = make_colliding_comparison(0);
    let second = make_colliding_comparison(1);
    assert_eq!(first.java_hash_code(), second.java_hash_code());

    let mut expr = first;
    for idx in 1..2_000 {
        expr = Constraint::Or(vec![expr, make_colliding_comparison(idx)]);
    }
    let mut parsed = parse_query("select * from [nt:base] where [a] = 'x'");
    parsed.constraint = Some(expr);

    let started = std::time::Instant::now();
    let err = alternative(&parsed, &Settings::IMAGE).unwrap_err();
    assert_eq!(err.refusal, Some(STACK_DEPTH));
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "hash-colliding OR chain took {:?}",
        started.elapsed()
    );
}

#[test]
fn colliding_long_in_properties_exhaust_comparison_budget() {
    use crate::query::model::values::{PropertyValue, Value};

    let padding = "x".repeat(16_384);
    let values = [1, 2].map(|value| {
        StaticOperand::Literal(PropertyValue::single(
            PropertyType::Long,
            Value::Long(value),
        ))
    });
    let terms: Vec<Constraint> = (0..80)
        .map(|bits| {
            // Equal-length Aa/BB pairs give distinct properties the same Java hash.
            let mut property_name = padding.clone();
            for bit in 0..7 {
                property_name.push_str(if (bits >> bit) & 1 == 0 { "Aa" } else { "BB" });
            }
            Constraint::In {
                operand1: DynamicOperand::PropertyValue {
                    selector_name: "nt:base".into(),
                    property_name: property_name.into(),
                    property_type: None,
                },
                operand2: values.to_vec(),
            }
        })
        .collect();
    assert_eq!(terms[0].java_hash_code(), terms[1].java_hash_code());

    let mut query = parse_query("select * from [nt:base] where [guard] = 1");
    let guard = query.constraint.take().unwrap();
    query.constraint = Some(Constraint::Or(terms.clone()));
    let direct = alternative(&query, &Settings::IMAGE).unwrap_err();
    assert_eq!(direct.refusal, Some(STACK_DEPTH));

    query.constraint = Some(Constraint::Or(
        terms
            .into_iter()
            .map(|term| Constraint::And(vec![term, guard.clone()]))
            .collect(),
    ));
    let nested = alternative(&query, &Settings::IMAGE).unwrap_err();
    assert_eq!(nested.refusal, Some(STACK_DEPTH));
}

#[test]
fn in_set_signature_deduplicates_reordered_and_duplicate_operands() {
    let parsed = parse_query(
        "select * from [nt:base] where \
         ([a] in(1, 2, 1) and [b] = 1) or \
         ([a] in(2, 1) and [b] = 1) or \
         ([a] in(1, 3) and [b] = 1)",
    );
    let union = alternative(&parsed, &Settings::IMAGE)
        .expect("normalises cleanly")
        .expect("produces a union");
    assert_eq!(union_branch_count(&union), 2);
}

fn colliding_literal(bits: usize, pairs: usize, suffix: &str) -> StaticOperand {
    use crate::query::model::values::{PropertyValue, Value};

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
fn colliding_5000_element_in_list_refuses_in_alternative() {
    let prop = DynamicOperand::PropertyValue {
        selector_name: "nt:base".into(),
        property_name: "a".into(),
        property_type: None,
    };
    let values: Vec<StaticOperand> = (0..5_000)
        .map(|bits| colliding_literal(bits, 13, ""))
        .collect();
    let big_in = Constraint::In {
        operand1: prop.clone(),
        operand2: values,
    };
    let other = Constraint::Comparison {
        operand1: prop,
        operator: crate::query::model::ast::Operator::Equal,
        operand2: colliding_literal(0, 1, ""),
    };

    let mut or_query = parse_query("select * from [nt:base] where [a] = 'x'");
    or_query.constraint = Some(Constraint::Or(vec![big_in.clone(), other.clone()]));
    let started = std::time::Instant::now();
    let err = alternative(&or_query, &Settings::IMAGE).unwrap_err();
    assert_eq!(err.refusal, Some(STACK_DEPTH));
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "5000-element colliding IN in OR took {:?}",
        started.elapsed()
    );

    let mut and_or_query = parse_query("select * from [nt:base] where [a] = 'x'");
    and_or_query.constraint = Some(Constraint::And(vec![
        Constraint::Or(vec![big_in, other.clone()]),
        other,
    ]));
    let started_and = std::time::Instant::now();
    let err_and = alternative(&and_or_query, &Settings::IMAGE).unwrap_err();
    assert_eq!(err_and.refusal, Some(STACK_DEPTH));
    assert!(
        started_and.elapsed() < std::time::Duration::from_secs(2),
        "5000-element colliding IN under AND took {:?}",
        started_and.elapsed()
    );
}

#[test]
fn equal_size_colliding_in_subsets_in_or_reject_in_o1_via_strong_header() {
    let prop = DynamicOperand::PropertyValue {
        selector_name: "nt:base".into(),
        property_name: "a".into(),
        property_type: None,
    };
    // 120 distinct 16-element subsets drawn from `("Aa"|"BB")^13` (all 2^13
    // strings share the same 32-bit Java hashCode), plus 1 reordered duplicate
    // of subset 0.
    let mut terms: Vec<Constraint> = (0..120)
        .map(|subset_idx| {
            let start = subset_idx * 16;
            let operand2 = (start..start + 16)
                .map(|bits| colliding_literal(bits, 13, ""))
                .collect();
            Constraint::In {
                operand1: prop.clone(),
                operand2,
            }
        })
        .collect();
    let duplicate = Constraint::In {
        operand1: prop,
        operand2: (0..16)
            .rev()
            .map(|bits| colliding_literal(bits, 13, ""))
            .collect(),
    };
    terms.push(duplicate);

    let mut expr = terms.remove(0);
    for term in terms {
        expr = Constraint::Or(vec![expr, term]);
    }
    let mut parsed = parse_query("select * from [nt:base] where [a] = 'x'");
    parsed.constraint = Some(expr);

    let started = std::time::Instant::now();
    let union = alternative(&parsed, &Settings::IMAGE)
        .expect("normalises cleanly")
        .expect("produces a union");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "equal-size colliding IN subsets took {:?}",
        started.elapsed()
    );
    assert_eq!(union_branch_count(&union), 120);
}

#[test]
fn colliding_large_literal_comparisons_in_or_and_and_refuse_quickly() {
    let prop_a = DynamicOperand::PropertyValue {
        selector_name: "nt:base".into(),
        property_name: "a".into(),
        property_type: None,
    };
    let prop_b = DynamicOperand::PropertyValue {
        selector_name: "nt:base".into(),
        property_name: "b".into(),
        property_type: None,
    };
    let padding = "x".repeat(50_000);
    let make_cmp = |bits: usize| Constraint::Comparison {
        operand1: prop_a.clone(),
        operator: crate::query::model::ast::Operator::Equal,
        operand2: colliding_literal(bits, 10, &padding),
    };
    let guard = Constraint::Comparison {
        operand1: prop_b,
        operator: crate::query::model::ast::Operator::Equal,
        operand2: colliding_literal(0, 1, ""),
    };
    assert_eq!(make_cmp(0).java_hash_code(), make_cmp(1).java_hash_code());

    // Colliding large literals in OR.
    let or_terms: Vec<Constraint> = (0..200).map(make_cmp).collect();
    let mut or_query = parse_query("select * from [nt:base] where [a] = 'x'");
    or_query.constraint = Some(Constraint::Or(or_terms.clone()));
    let started_or = std::time::Instant::now();
    let err_or = alternative(&or_query, &Settings::IMAGE).unwrap_err();
    assert_eq!(err_or.refusal, Some(STACK_DEPTH));
    assert!(
        err_or
            .message
            .lossy()
            .contains("conversion work budget exceeded"),
        "{err_or}"
    );
    assert!(started_or.elapsed() < std::time::Duration::from_secs(2));

    // Colliding large-literal AND terms inside OR (`convert_and` -> `Empty` -> `Or`).
    let and_in_or: Vec<Constraint> = or_terms
        .into_iter()
        .map(|c| Constraint::And(vec![c, guard.clone()]))
        .collect();
    let mut and_query = parse_query("select * from [nt:base] where [a] = 'x'");
    and_query.constraint = Some(Constraint::Or(and_in_or));
    let started_and = std::time::Instant::now();
    let err_and = alternative(&and_query, &Settings::IMAGE).unwrap_err();
    assert_eq!(err_and.refusal, Some(STACK_DEPTH));
    assert!(started_and.elapsed() < std::time::Duration::from_secs(2));
}
