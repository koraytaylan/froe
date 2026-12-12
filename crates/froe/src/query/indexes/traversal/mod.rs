//! `TraversingIndex`: the index of last resort, its cost from the node
//! counters, and the walk of the tree a filter's path restriction allows,
//! with reads counted as Oak counts them.
//!
//! QE §6.1, QE §5.5–§5.6 and QL §13.2 specify it; this module ports
//! `oak-core` `query/index/TraversingIndex.java` of Oak 1.90.0
//! (Apache-2.0), and [`cursor`] its `TraversingCursor`.
//!
//! Traversal is a simple `QueryIndex`: its one plan carries `getCost` in
//! [`IndexPlan::simple_cost`]. The engine asks it last and takes it when
//! it is cheaper than every index or when every cost is infinite (QE §5.3),
//! and asks [`TraversingIndex::is_potentially_slow`] for the traversal
//! warning (QE §5.5).

#![allow(
    dead_code,
    reason = "index selection (task 1332 of plan 0013) runs the traversal"
)]

pub(crate) mod cursor;

use crate::content::NodeState;
use crate::java_number::double_to_string;
use crate::query::QueryError;
use crate::query::indexes::property::counting::estimated_node_count;
use crate::query::model::filter::{Filter, PathRestriction};
use crate::query::model::index_api::{Cursor, IndexPlan, OrderEntry, QueryContext, QueryIndex};
use crate::query::model::values::JavaText;

use cursor::{REP_FACET, TraversingCursor};

/// `JoinConditionImpl.SPECIAL_PATH_PREFIX`: a join's run-time path, which
/// never reaches a filter's path (QE §6.1), kept as Oak tests it.
const SPECIAL_PATH_PREFIX: &str = "//";

/// The worst case of descendants Oak assumes: 100 million.
const NODE_COUNT: f64 = 100_000_000.0;

/// The worst case of children Oak assumes: 100 thousand.
const NODE_COUNT_CHILDREN: f64 = 100_000.0;

/// `TraversingIndex` (QE §6.1).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct TraversingIndex;

impl TraversingIndex {
    /// `getCost(filter, rootState)` (QE §6.1, §5.6).
    ///
    /// # Errors
    ///
    /// What `NodeCounter` throws reading a count that does not convert
    /// ([`estimated_node_count`]), or a counter record that cannot be read.
    pub(crate) fn cost(filter: &Filter, root: &NodeState<'_>) -> Result<f64, QueryError> {
        if filter.full_text_constraint.is_some()
            || filter.contains_native_constraint()
            || filter.property_restriction(REP_FACET).is_some()
        {
            return Ok(f64::INFINITY);
        }
        if filter.always_false {
            return Ok(0.0);
        }
        let path = filter.path.lossy();
        let restriction = filter.path_restriction;
        match restriction {
            PathRestriction::Exact => return Ok(1.0),
            PathRestriction::Parent => return Ok(if path == "/" { 0.0 } else { 1.0 }),
            PathRestriction::NoRestriction
            | PathRestriction::AllChildren
            | PathRestriction::DirectChildren => {}
        }
        if !path.starts_with(SPECIAL_PATH_PREFIX) {
            let test_path = if restriction == PathRestriction::NoRestriction {
                "/"
            } else {
                path
            };
            // A path holding an unpaired surrogate names no node: `0`.
            let mut count = if filter.path.has_unpaired_surrogate()
                && restriction != PathRestriction::NoRestriction
            {
                0
            } else {
                estimated_node_count(root, test_path)?
            };
            if count >= 0 {
                if restriction == PathRestriction::DirectChildren {
                    count /= 2;
                }
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "Java's widening `long` to `double` rounds the same way"
                )]
                return Ok(count as f64);
            }
        }
        Ok(match restriction {
            PathRestriction::AllChildren if path != "/" => {
                let depth = depth(path);
                let mut node_count = NODE_COUNT;
                for _ in 0..depth {
                    // Ten children a node, but above `DIRECT_CHILDREN`'s cost.
                    node_count =
                        (NODE_COUNT_CHILDREN * 2.0 - f64::from(depth)).max(node_count / 10.0);
                }
                node_count
            }
            PathRestriction::DirectChildren => NODE_COUNT_CHILDREN,
            _ => NODE_COUNT,
        })
    }

    /// `isPotentiallySlow(filter, rootState)` (QE §5.5): a full-text or
    /// native condition, or a walk below a node; never an always-false
    /// filter or a walk of one level.
    pub(crate) fn is_potentially_slow(filter: &Filter) -> bool {
        if filter.full_text_constraint.is_some() || filter.contains_native_constraint() {
            return true;
        }
        if filter.always_false {
            return false;
        }
        match filter.path_restriction {
            PathRestriction::Exact | PathRestriction::Parent | PathRestriction::DirectChildren => {
                false
            }
            PathRestriction::NoRestriction | PathRestriction::AllChildren => true,
        }
    }

    /// `getPlan(filter, rootState)` (QE §6.1, QL §12.5): `traverse`, the
    /// walk, and `estimatedEntries` — the cost read again.
    ///
    /// # Errors
    ///
    /// As [`cost`](Self::cost).
    pub(crate) fn plan_text(filter: &Filter, root: &NodeState<'_>) -> Result<JavaText, QueryError> {
        let mut text = JavaText::from("traverse\n    ");
        let walk = match filter.path_restriction {
            PathRestriction::Exact => Some("oneNode: "),
            PathRestriction::Parent => Some("parent: "),
            PathRestriction::NoRestriction => None,
            PathRestriction::AllChildren => Some("allDescendents: "),
            PathRestriction::DirectChildren => Some("onlyDirectChildren: "),
        };
        match walk {
            Some(walk) => {
                text.push_str(walk);
                text.push_text(&filter.path);
            }
            None => text.push_str("allNodes (warning: slow)"),
        }
        let cost = double_to_string(Self::cost(filter, root)?);
        text.push_str(&format!("\n    estimatedEntries: {cost}\n"));
        Ok(text)
    }
}

/// `PathUtils.getDepth(path)`: the number of elements; 0 for `/` and `""`.
fn depth(path: &str) -> i32 {
    if path.is_empty() || path == "/" {
        return 0;
    }
    let body = path.strip_prefix('/').unwrap_or(path);
    let separators = body.bytes().filter(|&byte| byte == b'/').count();
    i32::try_from(separators).map_or(i32::MAX, |count| count.saturating_add(1))
}

impl QueryIndex for TraversingIndex {
    fn index_name(&self) -> &'static str {
        "traverse"
    }

    fn minimum_cost(&self) -> f64 {
        0.0
    }

    fn plans(
        &self,
        filter: &Filter,
        _sort: &[OrderEntry],
        cx: &QueryContext<'_>,
    ) -> Result<Vec<IndexPlan>, QueryError> {
        let mut plan = IndexPlan::new(self.index_name().to_owned(), filter.clone());
        plan.simple_cost = Some(Self::cost(filter, &cx.root)?);
        Ok(vec![plan])
    }

    fn plan_description(
        &self,
        plan: &IndexPlan,
        cx: &QueryContext<'_>,
    ) -> Result<crate::query::model::values::JavaText, QueryError> {
        Self::plan_text(&plan.filter, &cx.root)
    }

    /// `getIndexCostInfo`'s cost of a simple index: `getCost` of the
    /// preparing filter, which the plan already holds.
    fn cost_info(&self, plan: &IndexPlan) -> String {
        double_to_string(plan.simple_cost.unwrap_or(f64::INFINITY))
    }

    fn query<'a>(
        &self,
        plan: &IndexPlan,
        cx: &QueryContext<'a>,
    ) -> Result<Box<dyn Cursor + 'a>, QueryError> {
        Ok(Box::new(TraversingCursor::new(
            &plan.filter,
            cx.root,
            cx.settings,
        )?))
    }
}

#[cfg(test)]
mod tests {
    use super::{TraversingIndex, depth};
    use crate::content::NodeState;
    use crate::content::property::PropertyType as StoredType;
    use crate::query::indexes::property::test_support::{filter, with_root};
    use crate::query::indexes::type_registry::TypeRegistry;
    use crate::query::model::ast::{FullTextExpression, Operator};
    use crate::query::model::filter::{Filter, PathRestriction};
    use crate::query::model::index_api::{QueryContext, QueryIndex};
    use crate::query::model::settings::Settings;
    use crate::query::model::values::conversion::NO_STORE;
    use crate::query::model::values::{PropertyType, PropertyValue, Value};
    use crate::writer::content_edit::fixture::Node;

    /// `/content/qe/t` (F1 of QE §14) and `/content/qe/big` with `big`
    /// children (F6), under a counter whose `:index` mirror holds `counts`.
    fn store(big: usize, counter: Option<&[(&str, i64)]>) -> Node {
        let t = Node::typed("nt:unstructured")
            .child("b", Node::typed("sling:Folder"))
            .child(
                "a",
                Node::typed("nt:unstructured")
                    .child("a1", Node::default())
                    .child("a2", Node::default()),
            )
            .child("c", Node::default());
        let mut big_node = Node::default();
        for i in 0..big {
            big_node = big_node.child(&format!("n{i:04}"), Node::default());
        }
        let mut root = Node::default().child(
            "content",
            Node::default().child("qe", Node::default().child("t", t).child("big", big_node)),
        );
        if let Some(counts) = counter {
            let mut data = Node::default();
            for (path, count) in counts {
                data = with_count(data, path, *count);
            }
            root = root.child(
                "oak:index",
                Node::default().child(
                    "counter",
                    Node::typed("oak:QueryIndexDefinition")
                        .string("type", "counter")
                        .child(":index", data),
                ),
            );
        }
        root
    }

    /// `node` with `:cnt = count` on the mirror node of `path`.
    fn with_count(node: Node, path: &str, count: i64) -> Node {
        let mut names = path.split('/').filter(|name| !name.is_empty());
        let Some(first) = names.next() else {
            return node.prop(":cnt", StoredType::Long, &count.to_string());
        };
        let rest: Vec<&str> = names.collect();
        let mut node = node;
        let position = node.children.iter().position(|(name, _)| name == first);
        let child = position.map_or_else(Node::default, |at| node.children.remove(at).1);
        let child = with_count(child, &rest.join("/"), count);
        node.children.push((first.to_owned(), child));
        node
    }

    fn plan(root: &NodeState<'_>, filter: &Filter) -> String {
        TraversingIndex::plan_text(filter, root)
            .expect("plan")
            .into_lossy()
    }

    /// The cost's bits, compared exactly.
    fn cost(root: &NodeState<'_>, filter: &Filter) -> u64 {
        TraversingIndex::cost(filter, root).expect("cost").to_bits()
    }

    fn bits(value: f64) -> u64 {
        value.to_bits()
    }

    // QE §14 #1–#4: the plan texts and costs of the four F1 statements,
    // the counter having sampled `/content/qe/t` (`:cnt` 1000, so 1100
    // under the maximum bound).
    #[test]
    fn plans_of_the_path_restrictions() {
        with_root(&store(0, Some(&[("/content/qe/t", 1000)])), |root| {
            assert_eq!(
                plan(
                    root,
                    &filter(PathRestriction::DirectChildren, "/content/qe/t")
                ),
                "traverse\n    onlyDirectChildren: /content/qe/t\n    estimatedEntries: 550.0\n"
            );
            assert_eq!(
                plan(root, &filter(PathRestriction::AllChildren, "/content/qe/t")),
                "traverse\n    allDescendents: /content/qe/t\n    estimatedEntries: 1100.0\n"
            );
            assert_eq!(
                plan(root, &filter(PathRestriction::Exact, "/content/qe/t/a")),
                "traverse\n    oneNode: /content/qe/t/a\n    estimatedEntries: 1.0\n"
            );
            // A missing node plans the same.
            assert_eq!(
                plan(root, &filter(PathRestriction::Exact, "/content/qe/t/zz")),
                "traverse\n    oneNode: /content/qe/t/zz\n    estimatedEntries: 1.0\n"
            );
            assert_eq!(
                plan(root, &filter(PathRestriction::Parent, "/content/qe/t/a")),
                "traverse\n    parent: /content/qe/t/a\n    estimatedEntries: 1.0\n"
            );
            assert_eq!(
                plan(root, &filter(PathRestriction::Parent, "/")),
                "traverse\n    parent: /\n    estimatedEntries: 0.0\n"
            );
            // The counter has data but nothing for `/`: the fallback 2000.
            assert_eq!(
                plan(root, &filter(PathRestriction::NoRestriction, "/")),
                "traverse\n    allNodes (warning: slow)\n    estimatedEntries: 2000.0\n"
            );
        });
    }

    // QE §14 #43: `estimatedEntries` before and after the counter sampled
    // `/content/qe/big`, and with no counter at all.
    #[test]
    fn estimated_entries_follow_the_counter() {
        let big = || filter(PathRestriction::AllChildren, "/content/qe/big");
        with_root(&store(1200, Some(&[("/content/qe/t", 3)])), |root| {
            assert_eq!(
                plan(root, &big()),
                "traverse\n    allDescendents: /content/qe/big\n    estimatedEntries: 2000.0\n"
            );
        });
        with_root(&store(1200, Some(&[("/content/qe/big", 1024)])), |root| {
            assert_eq!(
                plan(root, &big()),
                "traverse\n    allDescendents: /content/qe/big\n    estimatedEntries: 1124.0\n"
            );
            assert_eq!(
                cost(
                    root,
                    &filter(PathRestriction::DirectChildren, "/content/qe/big")
                ),
                bits(562.0)
            );
        });
        with_root(&store(1200, None), |root| {
            // Depth 3: 1e8 → 1e7 → 1e6 → max(199997, 1e5).
            assert_eq!(
                plan(root, &big()),
                "traverse\n    allDescendents: /content/qe/big\n    estimatedEntries: 199997.0\n"
            );
            assert_eq!(
                plan(
                    root,
                    &filter(PathRestriction::DirectChildren, "/content/qe/big")
                ),
                "traverse\n    onlyDirectChildren: /content/qe/big\n    estimatedEntries: 100000.0\n"
            );
            assert_eq!(
                plan(root, &filter(PathRestriction::NoRestriction, "/")),
                "traverse\n    allNodes (warning: slow)\n    estimatedEntries: 1.0E8\n"
            );
            assert_eq!(
                plan(root, &filter(PathRestriction::AllChildren, "/")),
                "traverse\n    allDescendents: /\n    estimatedEntries: 1.0E8\n"
            );
            // A missing path counts 0.
            assert_eq!(
                cost(root, &filter(PathRestriction::AllChildren, "/content/none")),
                bits(0.0)
            );
        });
    }

    #[test]
    fn the_cost_of_deep_paths_without_a_counter() {
        with_root(&store(0, None), |root| {
            let at = |path: &str| cost(root, &filter(PathRestriction::AllChildren, path));
            // Existing paths only: a missing one counts 0.
            assert_eq!(at("/content"), bits(10_000_000.0));
            assert_eq!(at("/content/qe"), bits(1_000_000.0));
            assert_eq!(at("/content/qe/t/a"), bits(199_996.0));
        });
    }

    fn text(value: &str) -> PropertyValue {
        PropertyValue::single(PropertyType::String, Value::String(value.into()))
    }

    #[test]
    fn full_text_native_and_facet_filters_cost_infinity() {
        with_root(&store(0, None), |root| {
            let mut full_text = filter(PathRestriction::Exact, "/content");
            full_text.full_text_constraint = Some(FullTextExpression::Term {
                property: None,
                text: "x".into(),
                not: false,
                escaped: false,
                boost: None,
            });
            assert_eq!(cost(root, &full_text), bits(f64::INFINITY));
            assert!(TraversingIndex::is_potentially_slow(&full_text));
            for name in ["native*lucene", "rep:facet"] {
                let mut restricted = filter(PathRestriction::Exact, "/content");
                restricted
                    .restrict_property(name, Operator::Equal, Some(text("x")), None, NO_STORE)
                    .expect("restricted");
                assert_eq!(cost(root, &restricted), bits(f64::INFINITY));
                assert_eq!(
                    plan(root, &restricted),
                    "traverse\n    oneNode: /content\n    estimatedEntries: Infinity\n"
                );
            }
            let mut never = filter(PathRestriction::NoRestriction, "/");
            never.set_always_false();
            assert_eq!(cost(root, &never), bits(0.0));
            assert!(!TraversingIndex::is_potentially_slow(&never));
        });
    }

    #[test]
    fn potentially_slow_walks() {
        let slow = |restriction| TraversingIndex::is_potentially_slow(&filter(restriction, "/a"));
        assert!(slow(PathRestriction::NoRestriction));
        assert!(slow(PathRestriction::AllChildren));
        assert!(!slow(PathRestriction::Exact));
        assert!(!slow(PathRestriction::Parent));
        assert!(!slow(PathRestriction::DirectChildren));
    }

    // The simple-index contract the engine reads (QE §5.1, §5.3, §10.1).
    #[test]
    fn the_index_answers_through_the_query_index_contract() {
        with_root(&store(0, Some(&[("/content/qe/t", 1000)])), |root| {
            let settings = Settings::IMAGE;
            let registry = TypeRegistry::new(root).expect("registry");
            let cx = QueryContext {
                provider: root.provider(),
                root: *root,
                settings: &settings,
                node_types: &registry,
                data_store: None,
            };
            let index = TraversingIndex;
            assert_eq!(index.index_name(), "traverse");
            assert_eq!(bits(index.minimum_cost()), bits(0.0));
            let filter = filter(PathRestriction::AllChildren, "/content/qe/t");
            let plans = index.plans(&filter, &[], &cx).expect("plans");
            assert_eq!(plans.len(), 1);
            assert_eq!(plans[0].simple_cost.map(f64::to_bits), Some(bits(1100.0)));
            assert_eq!(index.cost_info(&plans[0]), "1100.0");
            assert_eq!(
                index.plan_description(&plans[0], &cx).expect("plan"),
                "traverse\n    allDescendents: /content/qe/t\n    estimatedEntries: 1100.0\n"
            );
            let mut cursor = index.query(&plans[0], &cx).expect("cursor");
            let mut rows = Vec::new();
            while let Some(row) = cursor.next_row().expect("row") {
                assert!(row.columns.is_empty() && !row.is_virtual);
                rows.push(row.path);
            }
            assert_eq!(rows.first().map(String::as_str), Some("/content/qe/t"));
            assert_eq!(rows.len(), 6);
            assert_eq!(cursor.read_count(), 6);
        });
    }

    #[test]
    fn depth_counts_elements() {
        assert_eq!(depth("/"), 0);
        assert_eq!(depth("/a"), 1);
        assert_eq!(depth("/a/b/c"), 3);
    }
}
