use std::time::Instant;

use super::*;
use crate::java_hash::GenericJavaHashSet;
use crate::query::model::ast::{QueryOptions, Selector};
use crate::query::model::values::JavaBigDecimal;

use PathRestriction::{AllChildren, DirectChildren, Exact, NoRestriction, Parent};

fn filter() -> Filter {
    let selector = Selector {
        node_type: "nt:base".to_owned(),
        node_type_name: Some("nt:base".to_owned()),
        is_mixin: false,
        selector_name: "s".to_owned(),
        matches_all_types: true,
        supertypes: GenericJavaHashSet::new(),
        primary_types: GenericJavaHashSet::new(),
        mixin_types: GenericJavaHashSet::new(),
    };
    Filter::new(&selector, "q".to_owned(), QueryOptions::default())
}

fn at(restriction: PathRestriction, path: &str) -> Filter {
    let mut filter = filter();
    filter.path = path.into();
    filter.path_restriction = restriction;
    filter
}

/// `(current, current path, added, added path) → (restriction, path,
/// always false)`: every cell of QE §4.3's table, each condition both
/// ways.
#[rustfmt::skip]
const TABLE: &[(PathRestriction, &str, PathRestriction, &str, PathRestriction, &str, bool)] = &[
    // Added NO_RESTRICTION: unchanged.
    (NoRestriction, "/", NoRestriction, "/x", NoRestriction, "/", false),
    (Parent, "/a/b", NoRestriction, "/x", Parent, "/a/b", false),
    (Exact, "/a/b", NoRestriction, "/x", Exact, "/a/b", false),
    (AllChildren, "/a/b", NoRestriction, "/x", AllChildren, "/a/b", false),
    (DirectChildren, "/a/b", NoRestriction, "/x", DirectChildren, "/a/b", false),
    // Added PARENT p.
    (NoRestriction, "/", Parent, "/a", Parent, "/a", false),
    (Parent, "/a/b", Parent, "/x", Parent, "/x", false),
    (Exact, "/a/b", Parent, "/a/b/c", Parent, "/a/b/c", false),
    (Exact, "/a/b", Parent, "/x", Parent, "/x", true),
    (AllChildren, "/a/b", Parent, "/a/b/c/d", Parent, "/a/b/c/d", false),
    (AllChildren, "/a/b", Parent, "/a/b", Parent, "/a/b", true),
    (DirectChildren, "/a/b", Parent, "/a/b/c", Parent, "/a/b/c", false),
    (DirectChildren, "/a/b", Parent, "/a", Parent, "/a", true),
    // Added EXACT p.
    (NoRestriction, "/", Exact, "/a", Exact, "/a", false),
    (Parent, "/a/b", Exact, "/a", Exact, "/a", false),
    (Parent, "/a/b", Exact, "/", Exact, "/", false),
    (Parent, "/a/b", Exact, "/a/b", Exact, "/a/b", true),
    (Exact, "/a/b", Exact, "/a/b", Exact, "/a/b", false),
    (Exact, "/a/b", Exact, "/a/c", Exact, "/a/c", true),
    (AllChildren, "/a", Exact, "/a/b/c", Exact, "/a/b/c", false),
    (AllChildren, "/a", Exact, "/a", Exact, "/a", true),
    (DirectChildren, "/a", Exact, "/a/b", Exact, "/a/b", false),
    (DirectChildren, "/a", Exact, "/a/b/c", Exact, "/a/b/c", true),
    (DirectChildren, "/", Exact, "/a", Exact, "/a", false),
    // Added ALL_CHILDREN p.
    (NoRestriction, "/", AllChildren, "/a", AllChildren, "/a", false),
    (Parent, "/a/b", AllChildren, "/a", Parent, "/a/b", false),
    (Parent, "/a/b", AllChildren, "/a/b", Exact, "/", true),
    (Exact, "/a/b", AllChildren, "/", Exact, "/a/b", false),
    (Exact, "/a/b", AllChildren, "/x", Exact, "/", true),
    (AllChildren, "/a", AllChildren, "/a/b", AllChildren, "/a/b", false),
    (AllChildren, "/a/b", AllChildren, "/a/b", AllChildren, "/a/b", false),
    (AllChildren, "/a/b", AllChildren, "/a", AllChildren, "/a/b", false),
    (AllChildren, "/a/b", AllChildren, "/a/c", Exact, "/", true),
    (DirectChildren, "/a/b", AllChildren, "/a/b", DirectChildren, "/a/b", false),
    (DirectChildren, "/a/b", AllChildren, "/a", DirectChildren, "/a/b", false),
    (DirectChildren, "/a/b", AllChildren, "/a/b/c", Exact, "/", true),
    // Added DIRECT_CHILDREN p.
    (NoRestriction, "/", DirectChildren, "/a", DirectChildren, "/a", false),
    (Parent, "/a/b", DirectChildren, "/a", Parent, "/a/b", false),
    (Parent, "/a/b", DirectChildren, "/x", Exact, "/", true),
    (Exact, "/a/b", DirectChildren, "/a", Exact, "/a/b", false),
    (Exact, "/a/b", DirectChildren, "/", Exact, "/", true),
    (AllChildren, "/a", DirectChildren, "/a", DirectChildren, "/a", false),
    (AllChildren, "/a", DirectChildren, "/a/b", DirectChildren, "/a/b", false),
    (AllChildren, "/a/b", DirectChildren, "/a", Exact, "/", true),
    (DirectChildren, "/a", DirectChildren, "/a", DirectChildren, "/a", false),
    (DirectChildren, "/a", DirectChildren, "/a/b", Exact, "/", true),
];

#[test]
fn every_path_restriction_intersection_follows_qe_4_3() {
    for &(current, path, added, added_path, restriction, expected_path, always_false) in TABLE {
        let mut filter = at(current, path);
        filter.restrict_path(Some(added_path), added);
        let case = format!("{current:?} {path} + {added:?} {added_path}");
        assert_eq!(filter.path_restriction, restriction, "{case}");
        assert_eq!(filter.path, expected_path, "{case}");
        assert_eq!(filter.always_false, always_false, "{case}");
    }
}

#[test]
fn every_cell_of_the_table_is_covered() {
    let all = [NoRestriction, Parent, Exact, AllChildren, DirectChildren];
    for current in all {
        for added in all {
            assert!(
                TABLE.iter().any(|row| row.0 == current && row.2 == added),
                "{current:?} + {added:?}"
            );
        }
    }
}

#[test]
fn always_false_survives_later_restrictions() {
    let mut filter = at(Exact, "/a");
    filter.restrict_path(Some("/b"), Exact);
    assert!(filter.always_false);
    filter.restrict_path(Some("/b"), Exact);
    filter.restrict_path(Some("/b"), AllChildren);
    assert!(filter.always_false);
    // `/b//*` over `EXACT /b`: `/b` is not below itself, so false again.
    assert_eq!(
        (filter.path_restriction, filter.path.as_str()),
        (Exact, Some("/"))
    );
}

#[test]
fn an_unknown_path_is_the_root_and_a_join_placeholder_only_extends_the_plan() {
    let mut filter = at(AllChildren, "/a");
    filter.restrict_path(None::<&str>, DirectChildren);
    assert!(filter.always_false, "/ is not /a nor below it");
    let mut filter = at(AllChildren, "/a");
    filter.restrict_path(Some("//s1"), DirectChildren);
    filter.restrict_path(Some("//s2"), AllChildren);
    assert_eq!(filter.path_plan.as_deref(), Some("//s1/* && //s2//*"));
    assert_eq!(
        (filter.path_restriction, filter.path.as_str()),
        (AllChildren, Some("/a"))
    );
    assert!(!filter.always_false);
}

fn string(text: &str) -> PropertyValue {
    super::string(crate::java_text::JavaText::from(text))
}

fn restricted(operator: Operator, value: Option<PropertyValue>) -> PropertyRestriction {
    let mut filter = filter();
    filter
        .restrict_property("p", operator, value, Some(PropertyType::Long), NO_STORE)
        .expect("in memory");
    filter.property_restrictions_of("p")[0].clone()
}

#[test]
fn each_operator_sets_its_fields() {
    let v = Some(string("v"));
    let equal = restricted(Operator::Equal, v.clone());
    assert_eq!((&equal.first, &equal.last), (&v, &v));
    assert!(equal.first_including && equal.last_including);
    assert_eq!(equal.property_type, Some(PropertyType::Long));
    assert_eq!(equal.sort_order(), 10);
    let null = restricted(Operator::Equal, None);
    assert!(null.is_null_restriction());
    let not = restricted(Operator::NotEqual, v.clone());
    assert!(not.is_not && not.not == v && not.first.is_none());
    assert!(!not.is_not_null_restriction());
    let not_null = restricted(Operator::NotEqual, None);
    assert!(not_null.is_not_null_restriction() && !not_null.is_not);
    let greater = restricted(Operator::GreaterThan, v.clone());
    assert!(greater.first == v && !greater.first_including && greater.last.is_none());
    let at_least = restricted(Operator::GreaterOrEqual, v.clone());
    assert!(at_least.first == v && at_least.first_including);
    let less = restricted(Operator::LessThan, v.clone());
    assert!(less.last == v && !less.last_including && less.first.is_none());
    let at_most = restricted(Operator::LessOrEqual, v.clone());
    assert!(at_most.last == v && at_most.last_including);
    let like = restricted(Operator::Like, v.clone());
    assert!(like.is_like && like.first == v && like.last.is_none());
    assert!(!like.first_including);
}

#[test]
fn restrictions_accumulate_without_intersecting_and_skip_equal_duplicates() {
    let mut filter = filter();
    let decimal = |text: &str| {
        PropertyValue::single(
            PropertyType::Decimal,
            Value::Decimal(JavaBigDecimal::parse(text).expect("decimal")),
        )
    };
    let mut add = |operator, value| {
        filter
            .restrict_property("p", operator, Some(value), None, NO_STORE)
            .expect("in memory");
    };
    add(Operator::GreaterThan, decimal("1"));
    add(Operator::GreaterThan, decimal("2"));
    add(Operator::Equal, decimal("1.0"));
    // `compareTo == 0`: 1.00 equals 1.0.
    add(Operator::Equal, decimal("1.00"));
    add(Operator::GreaterThan, decimal("1"));
    // A different type is a different restriction.
    filter
        .restrict_property(
            "p",
            Operator::Equal,
            Some(decimal("1.0")),
            Some(PropertyType::Decimal),
            NO_STORE,
        )
        .expect("in memory");
    let list = filter.property_restrictions_of("p");
    assert_eq!(list.len(), 4);
    assert_eq!(filter.property_restriction("p"), Some(&list[2]));
}

#[test]
fn in_lists_compare_element_by_element() {
    let mut filter = filter();
    for list in [
        vec![string("a"), string("b")],
        vec![string("a"), string("b")],
        vec![string("a")],
        vec![string("b"), string("a")],
    ] {
        filter
            .restrict_property_as_list("p", list, NO_STORE)
            .expect("in memory");
    }
    let list = filter.property_restrictions_of("p");
    assert_eq!(list.len(), 3);
    assert_eq!(list[0].sort_order(), 5);
    assert_eq!(list[0].property_type, None);
}

#[test]
fn a_lone_surrogate_bound_is_kept_exactly() {
    let mut filter = filter();
    // `LIKE 'a\u{D7FF}%'`: the upper bound `a` + U+D800.
    let lone = [u16::from(b'a'), 0xD800];
    let replaced: Vec<u16> = "a\u{FFFD}".encode_utf16().collect();
    filter
        .restrict_property_units("p", Operator::LessThan, &lone, None, NO_STORE)
        .expect("in memory");
    // The same text with U+FFFD is another restriction in Oak.
    filter
        .restrict_property_units("p", Operator::LessThan, &replaced, None, NO_STORE)
        .expect("in memory");
    filter
        .restrict_property_units("p", Operator::LessThan, &lone, None, NO_STORE)
        .expect("in memory");
    let list = filter.property_restrictions_of("p");
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].value_units.as_deref(), Some(&lone[..]));
    // The value itself is the exact Java string too (the UTF-16
    // follow-up), not `a` + U+FFFD.
    assert_eq!(
        list[0].last.as_ref().map(|value| value.values.clone()),
        Some(vec![crate::query::model::values::Value::String(
            crate::java_text::JavaText::from_units(&lone)
        )])
    );
    assert_eq!(list[1].value_units, None);
    // Valid units carry no extension.
    filter
        .restrict_property_units("q", Operator::Equal, &replaced, None, NO_STORE)
        .expect("in memory");
    assert_eq!(filter.property_restrictions_of("q")[0].value_units, None);
}

fn column(selector: &str, name: &str) -> Column {
    Column {
        selector_name: selector.to_owned(),
        property_name: name.into(),
        column_name: name.into(),
        facet: name.starts_with(REP_FACET),
    }
}

#[test]
fn auxiliary_columns_add_fake_restrictions() {
    let mut filter = filter();
    let columns = [
        column("s", "jcr:path"),
        column("s", "rep:excerpt"),
        column("s", "rep:excerpt(text)"),
        column("s", "rep:excerpt"),
        column("s", "rep:facet(tags)"),
        column("s", "oak:scoreExplanation"),
        column("other", "rep:facet(other)"),
    ];
    filter.restrict_columns(&columns).expect("strings");
    let excerpts = filter.property_restrictions_of(REP_EXCERPT);
    assert_eq!(excerpts.len(), 2);
    assert_eq!(excerpts[1].first, Some(string("rep:excerpt(text)")));
    assert_eq!(excerpts[1].sort_order(), 10);
    let facets = filter.property_restrictions_of(REP_FACET);
    assert_eq!(facets.len(), 1);
    assert_eq!(facets[0].first, Some(string("rep:facet(tags)")));
    let explanation = filter.property_restrictions_of(OAK_SCORE_EXPLANATION);
    assert!(explanation[0].is_not_null_restriction());
    assert_eq!(filter.property_restrictions_of("jcr:path"), []);
}

#[test]
fn index_options_add_name_then_tag() {
    let mut filter = filter();
    filter.restrict_options().expect("strings");
    assert!(filter.property_restrictions.is_empty());
    filter.query_options.index_name = Some("lucene".to_owned());
    filter.query_options.index_tag = Some("fast".to_owned());
    filter.restrict_options().expect("strings");
    assert_eq!(
        filter
            .property_restriction(INDEX_NAME_OPTION)
            .and_then(|r| r.first.clone()),
        Some(string("lucene"))
    );
    assert_eq!(
        filter
            .property_restriction(INDEX_TAG_OPTION)
            .and_then(|r| r.first.clone()),
        Some(string("fast"))
    );
}

#[test]
fn full_text_setters_store_what_they_are_given() {
    let mut filter = filter();
    filter.restrict_fulltext_condition("a".to_owned());
    filter.restrict_fulltext_condition("a".to_owned());
    assert_eq!(filter.fulltext_conditions, ["a", "a"]);
    let term = FullTextExpression::Term {
        property: None,
        text: "t".into(),
        not: false,
        escaped: false,
        boost: None,
    };
    filter.set_full_text_constraint(Some(term.clone()));
    assert_eq!(filter.full_text_constraint, Some(term));
    filter.set_full_text_constraint(None);
    assert_eq!(filter.full_text_constraint, None);
}

#[test]
fn add_restriction_handles_balanced_depth_15_and_tree_linearly() {
    enum AndTree {
        Leaf(i64),
        And(Box<AndTree>, Box<AndTree>),
    }

    fn build(depth: u32, next_id: &mut i64) -> AndTree {
        if depth == 0 {
            let id = *next_id;
            *next_id += 1;
            return AndTree::Leaf(id);
        }
        AndTree::And(
            Box::new(build(depth - 1, next_id)),
            Box::new(build(depth - 1, next_id)),
        )
    }

    fn apply(node: &AndTree, filter: &mut Filter) {
        let mut stack = vec![node];
        while let Some(cur) = stack.pop() {
            match cur {
                AndTree::And(left, right) => {
                    stack.push(right);
                    stack.push(left);
                }
                AndTree::Leaf(id) => {
                    let val = PropertyValue::single(PropertyType::Long, Value::Long(*id));
                    filter
                        .restrict_property("p", Operator::NotEqual, Some(val), None, NO_STORE)
                        .expect("in memory");
                }
            }
        }
    }

    let mut next_id = 0i64;
    let tree = build(15, &mut next_id);
    assert_eq!(next_id, 32_768);

    let mut filter = filter();
    let started = Instant::now();
    apply(&tree, &mut filter);
    let elapsed = started.elapsed();

    assert!(
        elapsed.as_secs_f64() < 1.0,
        "32,768-leaf add_restriction took {elapsed:?}"
    );
    let list = filter.property_restrictions_of("p");
    assert_eq!(list.len(), 32_768);
    assert_eq!(
        list[0].not,
        Some(PropertyValue::single(PropertyType::Long, Value::Long(0)))
    );
    assert_eq!(
        list[32_767].not,
        Some(PropertyValue::single(
            PropertyType::Long,
            Value::Long(32_767)
        ))
    );

    // Adding duplicates does not grow the list or change order.
    let dup = PropertyValue::single(PropertyType::Long, Value::Long(42));
    filter
        .restrict_property("p", Operator::NotEqual, Some(dup), None, NO_STORE)
        .expect("in memory");
    assert_eq!(filter.property_restrictions_of("p").len(), 32_768);
}

#[test]
fn side_index_matches_java_equals_for_doubles_binaries_and_syncs_after_direct_puts() {
    use crate::query::model::values::BinaryReference;

    let mut filter = filter();
    // Doubles: NaNs equal each other; -0.0 and +0.0 stay distinct.
    let d = |v: f64| PropertyValue::single(PropertyType::Double, Value::Double(v));
    for v in [f64::NAN, f64::from_bits(0x7ff8_0000_0000_0001), -0.0, 0.0] {
        filter
            .restrict_property("d", Operator::Equal, Some(d(v)), None, NO_STORE)
            .expect("in memory");
    }
    assert_eq!(filter.property_restrictions_of("d").len(), 3);

    // Binary fallback: deduplicates identical in-memory byte streams.
    let bin = |bytes: &[u8]| {
        PropertyValue::single(
            PropertyType::Binary,
            Value::Binary(BinaryReference::Bytes(bytes.to_vec())),
        )
    };
    for bytes in [b"ab".as_slice(), b"ab".as_slice(), b"cd".as_slice()] {
        filter
            .restrict_property("b", Operator::Equal, Some(bin(bytes)), None, NO_STORE)
            .expect("in memory");
    }
    assert_eq!(filter.property_restrictions_of("b").len(), 2);

    // Direct `property_restrictions.put` followed by `restrict_property` syncs.
    let mut manual = PropertyRestriction::new("m");
    manual.is_not = true;
    manual.not = Some(string("x"));
    filter.property_restrictions.put("m".into(), manual);
    filter
        .restrict_property("m", Operator::NotEqual, Some(string("x")), None, NO_STORE)
        .expect("in memory");
    assert_eq!(filter.property_restrictions_of("m").len(), 1);

    // `set_always_false` clears both list and side index cleanly.
    filter.set_always_false();
    filter
        .restrict_property("d", Operator::Equal, Some(d(0.0)), None, NO_STORE)
        .expect("in memory");
    assert_eq!(filter.property_restrictions_of("d").len(), 1);
}
