//! Index selection over fake indexes: the skip rule, the tie orders,
//! advanced plans, traversal last and the potentially-slow rule
//! (QE §5.1–§5.5), and the sort-order helpers (QE §3.4, §5.1).

use std::cell::RefCell;

use super::*;
use crate::content::property::PropertyType as StoredType;
use crate::java_hash::GenericJavaHashSet;
use crate::query::indexes::property::test_support::{filter, with_root};
use crate::query::model::ast::{FullTextExpression, QueryOptions};
use crate::query::model::index_api::{Cursor, NodeTypeInfo};
use crate::query::model::values::Value;
use crate::writer::content_edit::fixture::Node;

/// What a fake index answers for any filter.
#[derive(Clone)]
enum Fake {
    /// A simple index's `getCost`.
    Simple(f64),
    /// An advanced index's plans: name, cost per execution, cost per
    /// entry, entry count, sort order served, path restriction support.
    Advanced(Vec<FakePlan>),
}

#[derive(Clone)]
struct FakePlan {
    name: &'static str,
    per_execution: f64,
    per_entry: f64,
    entries: i64,
    sorted: bool,
    path: bool,
}

fn plan(name: &'static str, per_execution: f64, entries: i64) -> FakePlan {
    FakePlan {
        name,
        per_execution,
        per_entry: 1.0,
        entries,
        sorted: false,
        path: false,
    }
}

/// A fake `QueryIndex` that logs the indexes asked, and is wrong for a
/// filter naming another index (`OPTION(INDEX NAME …)`, as the property
/// and Lucene indexes' `wrongIndex` are).
struct FakeIndex<'l> {
    name: &'static str,
    minimum: f64,
    answer: Fake,
    log: &'l RefCell<Vec<&'static str>>,
}

impl QueryIndex for FakeIndex<'_> {
    fn index_name(&self) -> &'static str {
        self.name
    }

    fn minimum_cost(&self) -> f64 {
        self.minimum
    }

    fn plans(
        &self,
        filter: &Filter,
        _sort: &[OrderEntry],
        _cx: &QueryContext<'_>,
    ) -> Result<Vec<IndexPlan>, QueryError> {
        self.log.borrow_mut().push(self.name);
        let wrong = filter
            .property_restriction(":indexName")
            .and_then(|restriction| restriction.first.as_ref())
            .is_some_and(|value| value.values != [Value::String(self.name.into())]);
        Ok(match &self.answer {
            Fake::Simple(cost) => {
                let mut plan = IndexPlan::new(self.name.to_owned(), filter.clone());
                plan.simple_cost = Some(if wrong { f64::INFINITY } else { *cost });
                vec![plan]
            }
            Fake::Advanced(_) if wrong => Vec::new(),
            Fake::Advanced(plans) => plans
                .iter()
                .map(|fake| {
                    let mut plan = IndexPlan::new(fake.name.to_owned(), filter.clone());
                    plan.cost_per_execution = fake.per_execution;
                    plan.cost_per_entry = fake.per_entry;
                    plan.estimated_entry_count = fake.entries;
                    plan.supports_path_restriction = fake.path;
                    plan.sort_order = fake.sorted.then(Vec::new);
                    plan
                })
                .collect(),
        })
    }

    fn plan_description(
        &self,
        _plan: &IndexPlan,
        _cx: &QueryContext<'_>,
    ) -> Result<crate::query::model::values::JavaText, QueryError> {
        Ok(crate::query::model::values::JavaText::new())
    }

    fn cost_info(&self, _plan: &IndexPlan) -> String {
        String::new()
    }

    fn query<'a>(
        &self,
        _plan: &IndexPlan,
        _cx: &QueryContext<'a>,
    ) -> Result<Box<dyn Cursor + 'a>, QueryError> {
        unreachable!("selection does not execute")
    }
}

struct NoTypes;

impl NodeTypeInfo for NoTypes {
    fn exists(&self, _: &str) -> bool {
        false
    }
    fn is_mixin(&self, _: &str) -> bool {
        false
    }
    fn supertypes(&self, _: &str) -> GenericJavaHashSet<String> {
        GenericJavaHashSet::new()
    }
    fn primary_subtypes(&self, _: &str) -> GenericJavaHashSet<String> {
        GenericJavaHashSet::new()
    }
    fn mixin_subtypes(&self, _: &str) -> GenericJavaHashSet<String> {
        GenericJavaHashSet::new()
    }
    fn named_single_valued_properties(&self, _: &str) -> Vec<String> {
        Vec::new()
    }
}

/// The outcome of [`best_plan`]: the chosen index (`traverse` or the
/// fake's name), the plan's name, the cost, whether it is potentially
/// slow, and the indexes asked in order.
#[derive(Debug, PartialEq)]
struct Outcome {
    index: &'static str,
    plan: String,
    cost: f64,
    slow: bool,
    asked: Vec<&'static str>,
}

/// [`best_plan`] over the fakes (in provider order) and `filter`, in the
/// store `store`.
fn select_in(
    store: &Node,
    fakes: &[(&'static str, f64, Fake)],
    filter: &Filter,
    sort: Option<&[OrderEntry]>,
    max_entries: i64,
) -> Outcome {
    let log = RefCell::new(Vec::new());
    let indexes: Vec<FakeIndex<'_>> = fakes
        .iter()
        .map(|(name, minimum, answer)| FakeIndex {
            name,
            minimum: *minimum,
            answer: answer.clone(),
            log: &log,
        })
        .collect();
    let offered: Vec<&dyn QueryIndex> = indexes.iter().map(|index| index as _).collect();
    let mut outcome = None;
    with_root(store, |root| {
        let settings = Settings::IMAGE;
        let cx = QueryContext {
            provider: root.provider(),
            root: *root,
            settings: &settings,
            node_types: &NoTypes,
            data_store: None,
        };
        let selection =
            best_plan(3, &offered, filter, sort, max_entries, &cx).expect("a selection");
        assert_eq!(selection.plan.selector, 3);
        let index = match selection.plan.index {
            ChosenIndex::Traversal => "traverse",
            ChosenIndex::Offered(at) => fakes[at].0,
        };
        outcome = Some(Outcome {
            index,
            plan: selection.plan.plan.plan_name.clone(),
            cost: selection.plan.cost,
            slow: selection.potentially_slow,
            asked: log.borrow().clone(),
        });
    });
    outcome.expect("ran")
}

fn select(fakes: &[(&'static str, f64, Fake)], filter: &Filter) -> Outcome {
    select_in(&Node::default(), fakes, filter, None, i64::MAX)
}

fn exact() -> Filter {
    filter(PathRestriction::Exact, "/content")
}

fn everything() -> Filter {
    filter(PathRestriction::NoRestriction, "/")
}

// QE §5.1: the indexes are asked in ascending minimum cost (stable for
// equal ones); a minimum cost above the best ends the search.
#[test]
fn the_cheapest_minimum_first_and_the_skip_rule() {
    let fakes = [
        ("lucene", 2.1, Fake::Simple(1.5)),
        ("nodeType", 2.05, Fake::Simple(3.0)),
        ("property", 2.0, Fake::Simple(2.0)),
        ("reference", 1.0, Fake::Simple(f64::INFINITY)),
    ];
    // The unique property hit (2.0) stops the search before `nodeType`.
    let outcome = select(&fakes, &everything());
    assert_eq!(outcome.index, "property");
    assert_eq!(outcome.asked, ["reference", "property"]);
    assert_eq!(outcome.cost.to_bits(), 2.0_f64.to_bits());
    assert!(!outcome.slow);
    // A reference cost of 1 ends it at once.
    let fakes = [
        ("property", 2.0, Fake::Simple(0.5)),
        ("reference", 1.0, Fake::Simple(1.0)),
    ];
    let outcome = select(&fakes, &everything());
    assert_eq!(
        (outcome.index, outcome.asked),
        ("reference", vec!["reference"])
    );
    // Equal minimum costs keep the provider order and keep looking.
    let fakes = [
        ("first", 2.0, Fake::Simple(1.0)),
        ("second", 2.0, Fake::Simple(1.0)),
        ("third", 2.0, Fake::Simple(0.5)),
    ];
    let outcome = select(&fakes, &everything());
    assert_eq!(outcome.asked, ["first", "second", "third"]);
    assert_eq!(outcome.index, "third");
    // Equal costs: the first asked keeps it.
    let outcome = select(&fakes[..2], &everything());
    assert_eq!(outcome.index, "first");
    // Within 0.00001 the minimum costs count as equal.
    let fakes = [
        ("first", 2.0, Fake::Simple(1.0)),
        ("second", 2.000_001, Fake::Simple(0.5)),
        ("third", 2.1, Fake::Simple(0.1)),
    ];
    let outcome = select(&fakes, &everything());
    assert_eq!(
        (outcome.index, outcome.asked),
        ("second", vec!["first", "second"])
    );
}

// QE §5.2: advanced plans, their cost, the plan-name tie and its
// asymmetry with simple indexes.
#[test]
fn advanced_plans_and_their_ties() {
    let advanced = |plans: Vec<FakePlan>| Fake::Advanced(plans);
    // `costPerExecution + entryCount × costPerEntry`; equal costs go to
    // the smaller plan name, by UTF-16 units (a surrogate pair sorts
    // below U+E000, which a code point order would put first).
    let fakes = [(
        "lucene",
        2.1,
        advanced(vec![
            plan("/oak:index/\u{FF5E}", 1.0, 10),
            plan("/oak:index/\u{1F600}", 2.0, 9),
            plan("/oak:index/\u{E000}", 3.0, 8),
            plan("/oak:index/\u{FFFF}", 4.0, 7),
        ]),
    )];
    let outcome = select(&fakes, &everything());
    assert_eq!(outcome.plan, "/oak:index/\u{1F600}");
    assert_eq!(outcome.cost.to_bits(), 11.0_f64.to_bits());
    // Per-entry costs multiply the count.
    let mut weighted = plan("/w", 1.5, 4);
    weighted.per_entry = 0.25;
    let outcome = select(&[("lucene", 2.1, advanced(vec![weighted]))], &everything());
    assert_eq!(outcome.cost.to_bits(), 2.5_f64.to_bits());
    // A simple index asked first keeps an equal advanced plan out…
    let fakes = [
        ("property", 2.0, Fake::Simple(11.0)),
        ("lucene", 2.1, advanced(vec![plan("/a", 1.0, 10)])),
    ];
    assert_eq!(select(&fakes, &everything()).index, "property");
    // …and an advanced plan asked first keeps an equal simple cost out.
    let fakes = [
        ("aggregate", 1.5, advanced(vec![plan("/a", 1.0, 10)])),
        ("property", 2.0, Fake::Simple(11.0)),
    ];
    let outcome = select(&fakes, &everything());
    assert_eq!((outcome.index, outcome.plan.as_str()), ("aggregate", "/a"));
    // A later index's plan with the smaller name wins the tie.
    let fakes = [
        ("aggregate", 2.0, advanced(vec![plan("/b", 1.0, 10)])),
        ("lucene", 2.0, advanced(vec![plan("/a", 1.0, 10)])),
    ];
    assert_eq!(select(&fakes, &everything()).index, "lucene");
    // An index with no plan changes nothing.
    let fakes = [("lucene", 2.1, advanced(Vec::new()))];
    assert_eq!(select(&fakes, &exact()).index, "traverse");
}

// QE §5.1–§5.2: `offset + limit` caps the entry count, unless the query
// is ordered and the plan cannot serve the order.
#[test]
fn the_limit_caps_the_entries_read() {
    let mut sorted = plan("/sorted", 1.0, 1000);
    sorted.sorted = true;
    let fakes = [(
        "lucene",
        2.1,
        Fake::Advanced(vec![plan("/unsorted", 1.0, 1000)]),
    )];
    let cost = |fakes: &[(&'static str, f64, Fake)], sort: Option<&[OrderEntry]>| {
        select_in(&Node::default(), fakes, &everything(), sort, 5).cost
    };
    let order = [OrderEntry {
        property_name: "num".into(),
        property_type: None,
        descending: false,
    }];
    assert_eq!(cost(&fakes, None).to_bits(), 6.0_f64.to_bits());
    assert_eq!(cost(&fakes, Some(&order)).to_bits(), 1001.0_f64.to_bits());
    let fakes = [("lucene", 2.1, Fake::Advanced(vec![sorted]))];
    assert_eq!(cost(&fakes, Some(&order)).to_bits(), 6.0_f64.to_bits());
    assert_eq!(max_entry_count(Some(3), Some(5)), 8);
    assert_eq!(max_entry_count(None, None), i64::MAX);
    assert_eq!(max_entry_count(Some(3), None), i64::MAX);
    assert_eq!(max_entry_count(None, Some(5)), 5);
}

// QE §5.2, observed in the pinned image on QI §8.4 #12's store: a plan of
// 129 entries and one of 8409 cost 130 and 8410 unlimited, but 116 each
// under `setLimit(70)`/`setOffset(45)` or `setLimit(115)`, so the name
// tie-break picks `/oak:index/lucene`; `setLimit(1)` costs 2 each.
#[test]
fn a_window_ties_the_scoring_plans_and_the_name_decides() {
    let fakes = [(
        "lucene-property",
        2.1,
        Fake::Advanced(vec![
            plan("/oak:index/scoring", 1.0, 129),
            plan("/oak:index/lucene", 1.0, 8409),
        ]),
    )];
    let pick = |max_entries: i64| {
        let outcome = select_in(&Node::default(), &fakes, &everything(), None, max_entries);
        (outcome.plan, outcome.cost.to_bits())
    };
    assert_eq!(
        pick(max_entry_count(None, None)),
        ("/oak:index/scoring".to_owned(), 130.0_f64.to_bits())
    );
    for window in [(Some(45), Some(70)), (None, Some(115))] {
        assert_eq!(
            pick(max_entry_count(window.0, window.1)),
            ("/oak:index/lucene".to_owned(), 116.0_f64.to_bits())
        );
    }
    assert_eq!(
        pick(max_entry_count(None, Some(1))),
        ("/oak:index/lucene".to_owned(), 2.0_f64.to_bits())
    );
    // At 129 both cost 130 and the name decides; from 130 on the capped
    // lucene plan costs 131 and scoring wins.
    assert_eq!(
        pick(max_entry_count(None, Some(129))).0,
        "/oak:index/lucene"
    );
    assert_eq!(
        pick(max_entry_count(None, Some(130))).0,
        "/oak:index/scoring"
    );
}

/// `/content/qe/t` with a counter that sampled it (`:cnt` 1000: 1100
/// under the maximum bound), nothing for `/` (the fallback 2000).
fn counted() -> Node {
    let t = Node::default().child("a", Node::default());
    let count = Node::default().prop(":cnt", StoredType::Long, "1000");
    let data = Node::default().child(
        "content",
        Node::default().child("qe", Node::default().child("t", count)),
    );
    Node::default()
        .child(
            "content",
            Node::default().child("qe", Node::default().child("t", t)),
        )
        .child(
            "oak:index",
            Node::default().child(
                "counter",
                Node::typed("oak:QueryIndexDefinition")
                    .string("type", "counter")
                    .child(":index", data),
            ),
        )
}

// QE §5.2 `scaleEntryCount`: only `ALL_CHILDREN` on a real path.
#[test]
fn entry_counts_scale_by_the_path_share() {
    with_root(&counted(), |root| {
        let scale =
            |filter: &Filter, count: i64| scale_entry_count(root, filter, count).expect("counted");
        let below = filter(PathRestriction::AllChildren, "/content/qe/t");
        // 1e6 / 2000 × 1100 = 550000 beats min(1e6, 880).
        assert_eq!(scale(&below, 1_000_000), 550_000);
        // min(500, 880) = 500 beats 275.
        assert_eq!(scale(&below, 500), 500);
        // 5000 / 2000 × 1100 = 2750 beats min(5000, 880).
        assert_eq!(scale(&below, 5000), 2750);
        assert_eq!(scale(&exact(), 5000), 5000);
        let placeholder = filter(PathRestriction::AllChildren, "//path/from/join");
        assert_eq!(scale(&placeholder, 5000), 5000);
        // A missing path counts 0: min(count, 0) against 0.
        let missing = filter(PathRestriction::AllChildren, "/content/none");
        assert_eq!(scale(&missing, 5000), 0);
    });
    // The plan's entries are scaled before the limit caps them.
    let mut scaled = plan("/scaled", 1.0, 1_000_000);
    scaled.path = true;
    // Cheaper than traversing the 1100 nodes.
    scaled.per_entry = 1.0 / 1024.0;
    let below = filter(PathRestriction::AllChildren, "/content/qe/t");
    let outcome = select_in(
        &counted(),
        &[("lucene", 2.1, Fake::Advanced(vec![scaled]))],
        &below,
        None,
        i64::MAX,
    );
    assert_eq!(outcome.index, "lucene");
    // 1 + 550000 / 1024.
    assert_eq!(outcome.cost.to_bits(), 538.109_375_f64.to_bits());
}

// QE §5.3, §5.5: traversal is asked last, wins only when cheaper or when
// nothing had a finite cost, and only then can the query be slow.
#[test]
fn traversal_last_and_potentially_slow() {
    // No index: traversal, slow for an unrestricted walk, not for one node.
    let outcome = select(&[], &everything());
    assert_eq!((outcome.index, outcome.slow), ("traverse", true));
    assert_eq!(outcome.cost.to_bits(), 1.0e8_f64.to_bits());
    let outcome = select(&[("property", 2.0, Fake::Simple(f64::INFINITY))], &exact());
    assert_eq!((outcome.index, outcome.slow), ("traverse", false));
    assert_eq!(outcome.plan, "traverse");
    // An index as cheap as traversal keeps it (strict `<`).
    let outcome = select(&[("property", 2.0, Fake::Simple(1.0))], &exact());
    assert_eq!((outcome.index, outcome.slow), ("property", false));
    // Traversal cheaper than an index: chosen, but not slow.
    let outcome = select(&[("property", 2.0, Fake::Simple(1.0e9))], &everything());
    assert_eq!((outcome.index, outcome.slow), ("traverse", false));
    // Every cost infinite (full text without a full-text index):
    // traversal all the same, slow.
    let mut full_text = exact();
    full_text.full_text_constraint = Some(FullTextExpression::Term {
        property: None,
        text: "x".into(),
        not: false,
        escaped: false,
        boost: None,
    });
    let outcome = select(
        &[("property", 2.0, Fake::Simple(f64::INFINITY))],
        &full_text,
    );
    assert_eq!((outcome.index, outcome.slow), ("traverse", true));
    assert_eq!(outcome.cost.to_bits(), f64::INFINITY.to_bits());
}

// QE §4.2 step 5, §5.1: `OPTION(INDEX NAME x)` reaches every index as a
// `:indexName` restriction; the indexes it does not name are wrong
// (`wrongIndex`), and with none left the selector traverses.
#[test]
fn option_index_name_selects_through_the_filter() {
    let fakes = [
        ("cheap", 2.0, Fake::Simple(1.5)),
        ("qeKind", 2.0, Fake::Simple(50.0)),
    ];
    let named = |name: &str| {
        let mut filter = everything();
        filter.query_options = QueryOptions {
            index_name: Some(name.to_owned()),
            ..QueryOptions::default()
        };
        filter.restrict_options().expect("restricted");
        filter
    };
    assert_eq!(select(&fakes, &everything()).index, "cheap");
    assert_eq!(select(&fakes, &named("qeKind")).index, "qeKind");
    let outcome = select(&fakes, &named("nope"));
    assert_eq!((outcome.index, outcome.slow), ("traverse", true));
}

fn property(selector: &str, name: &str) -> DynamicOperand {
    DynamicOperand::PropertyValue {
        selector_name: selector.to_owned(),
        property_name: name.into(),
        property_type: None,
    }
}

fn ordering(operand: DynamicOperand, descending: bool) -> Ordering {
    Ordering {
        operand,
        descending,
    }
}

/// Names that are already in their Oak form.
struct AsWritten;

impl crate::query::engine::normalise::OakNames for AsWritten {
    fn oak_path(&self, path: &JavaText) -> Result<JavaText, QueryError> {
        Ok(path.clone())
    }
}

// QE §5.1 `getSortOrder` and the operands' `getFunction`/`getOrderEntry`.
#[test]
fn sort_orders_name_properties_and_functions() {
    let lower = DynamicOperand::LowerCase(Box::new(property("a", "title")));
    assert_eq!(
        operand_function(&lower, "a", &AsWritten)
            .unwrap()
            .as_ref()
            .and_then(|text| text.as_str()),
        Some("lower*@title")
    );
    assert_eq!(operand_function(&lower, "b", &AsWritten).unwrap(), None);
    let coalesce = DynamicOperand::Coalesce(
        Box::new(property("a", "x")),
        Box::new(DynamicOperand::UpperCase(Box::new(
            DynamicOperand::NodeName("a".to_owned()),
        ))),
    );
    assert_eq!(
        operand_function(&coalesce, "a", &AsWritten)
            .unwrap()
            .as_ref()
            .and_then(|text| text.as_str()),
        Some("coalesce*@x*upper*@:name")
    );
    let mixed =
        DynamicOperand::Coalesce(Box::new(property("a", "x")), Box::new(property("b", "y")));
    assert_eq!(operand_function(&mixed, "a", &AsWritten).unwrap(), None);
    let first = DynamicOperand::First(Box::new(DynamicOperand::Path("a".to_owned())));
    assert_eq!(
        operand_function(&first, "a", &AsWritten)
            .unwrap()
            .as_ref()
            .and_then(|text| text.as_str()),
        Some("first*@:path")
    );
    let local = DynamicOperand::NodeLocalName("a".to_owned());
    assert_eq!(
        operand_function(&local, "a", &AsWritten)
            .unwrap()
            .as_ref()
            .and_then(|text| text.as_str()),
        Some("@:localname")
    );
    let score = DynamicOperand::Score("a".to_owned());
    assert_eq!(operand_function(&score, "a", &AsWritten).unwrap(), None);

    let orderings = [
        ordering(property("a", "num"), true),
        ordering(score.clone(), false),
        ordering(property("b", "other"), false),
        ordering(DynamicOperand::Length(Box::new(property("a", "t"))), false),
        ordering(lower, false),
    ];
    let entries = sort_order(&orderings, "a", &AsWritten)
        .unwrap()
        .expect("entries");
    let entry = |name: &str, property_type, descending| OrderEntry {
        property_name: name.into(),
        property_type,
        descending,
    };
    assert_eq!(
        entries,
        [
            entry("num", None, true),
            entry("function*length*@t", Some(PropertyType::Long), false),
            entry("function*lower*@title", Some(PropertyType::String), false),
        ]
    );
    assert_eq!(sort_order(&orderings[1..3], "a", &AsWritten).unwrap(), None);
    assert_eq!(sort_order(&[], "a", &AsWritten).unwrap(), None);
    assert_eq!(
        order_entry_property_name(&property("a", "num"), "a", &AsWritten)
            .unwrap()
            .as_ref()
            .and_then(|text| text.as_str()),
        Some("num")
    );
    assert_eq!(
        order_entry_property_name(&score, "a", &AsWritten).unwrap(),
        None
    );
}

// QE §3.4 `canSortByIndex`.
#[test]
fn only_one_selector_with_a_matching_advanced_plan_sorts_by_index() {
    let selection = |sort: Option<Vec<OrderEntry>>, advanced: bool| {
        let mut plan = IndexPlan::new("/l".to_owned(), everything());
        plan.sort_order = sort;
        if !advanced {
            plan.simple_cost = Some(1.0);
        }
        SelectorExecutionPlan {
            selector: 0,
            index: ChosenIndex::Offered(0),
            plan,
            cost: 1.0,
        }
    };
    let entry = |name: &str, descending| OrderEntry {
        property_name: name.into(),
        property_type: None,
        descending,
    };
    let one = ["a".to_owned()];
    let orderings = [ordering(property("a", "num"), false)];
    let served = selection(Some(vec![entry("num", false)]), true);
    assert!(can_sort_by_index(&orderings, &one, &served, &AsWritten).unwrap());
    // No orderings, two selectors, a simple plan, no sort order.
    assert!(!can_sort_by_index(&[], &one, &served, &AsWritten).unwrap());
    let two = ["a".to_owned(), "b".to_owned()];
    assert!(!can_sort_by_index(&orderings, &two, &served, &AsWritten).unwrap());
    let simple = selection(Some(vec![entry("num", false)]), false);
    assert!(!can_sort_by_index(&orderings, &one, &simple, &AsWritten).unwrap());
    assert!(!can_sort_by_index(&orderings, &one, &selection(None, true), &AsWritten).unwrap());
    // Another property, another direction, another length.
    let other = selection(Some(vec![entry("other", false)]), true);
    assert!(!can_sort_by_index(&orderings, &one, &other, &AsWritten).unwrap());
    let descending = selection(Some(vec![entry("num", true)]), true);
    assert!(!can_sort_by_index(&orderings, &one, &descending, &AsWritten).unwrap());
    let longer = selection(Some(vec![entry("num", false), entry("x", false)]), true);
    assert!(!can_sort_by_index(&orderings, &one, &longer, &AsWritten).unwrap());
    // `score()` is never index-sorted.
    let by_score = [ordering(DynamicOperand::Score("a".to_owned()), true)];
    let score_plan = selection(Some(vec![entry("jcr:score", true)]), true);
    assert!(!can_sort_by_index(&by_score, &one, &score_plan, &AsWritten).unwrap());
    let by_column = [ordering(property("a", "jcr:score"), true)];
    assert!(can_sort_by_index(&by_column, &one, &score_plan, &AsWritten).unwrap());
}

// QE §5.5, QL §13.2: only `FAIL` (explicit, or `DEFAULT` with
// `failTraversal`) throws, with froe's caller (SCOPE deviation).
#[test]
fn traversal_fails_only_when_asked_to() {
    let image = Settings::IMAGE;
    let statement = "SELECT * FROM [nt:base]";
    for traversal in [Traversal::Ok, Traversal::Warn, Traversal::Default] {
        verify_not_potentially_slow(
            true,
            traversal,
            &image,
            &crate::java_text::JavaText::from(statement),
        )
        .expect("allowed");
    }
    verify_not_potentially_slow(
        false,
        Traversal::Fail,
        &image,
        &crate::java_text::JavaText::from(statement),
    )
    .expect("not slow");
    let error = verify_not_potentially_slow(
        true,
        Traversal::Fail,
        &image,
        &crate::java_text::JavaText::from(statement),
    )
    .expect_err("fails");
    assert_eq!(error.java_class, ILLEGAL_ARGUMENT);
    assert_eq!(
        error.message,
        "Traversal query (query without index): SELECT * FROM [nt:base]; called by (<function not configured>); \
         consider creating an index"
    );
    let failing = Settings {
        fail_traversal: true,
        ..Settings::IMAGE
    };
    verify_not_potentially_slow(
        true,
        Traversal::Default,
        &failing,
        &crate::java_text::JavaText::from(statement),
    )
    .expect_err("the setting fails it");
    verify_not_potentially_slow(
        true,
        Traversal::Warn,
        &failing,
        &crate::java_text::JavaText::from(statement),
    )
    .expect("explicit");
}
