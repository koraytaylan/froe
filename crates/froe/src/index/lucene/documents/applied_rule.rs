//! A rule as it applies to a node — `new IndexingRule(rule, ntName)` —
//! and what a rule is read against.
//!
//! `docs/analysis/lucene-oak-documents.md` §2.1, from `oak-search`'s
//! `IndexDefinition.IndexingRule(IndexingRule, String)` and `combine`
//! (1.90.0).

use crate::content::node::NodeState;
use crate::index::lucene::documents::aggregate::{self, Aggregate};
use crate::index::lucene::documents::rules::IndexingRule;

/// What a rule is read against: the definition's settings that reach into
/// the inner `IndexingRule`.
#[derive(Clone, Copy)]
pub struct RuleContext<'state, 'aggregates> {
    /// The repository root, whose type registry names the subtypes.
    pub content_root: &'state NodeState<'state>,
    /// The definition's `aggregates`.
    pub aggregates: &'aggregates [Aggregate],
    /// The definition's `nodeTypeIndex`.
    pub node_type_index: bool,
}

/// `new IndexingRule(rule, ntName)`: a rule as it applies to a node, under
/// the type name it was registered and found under.
///
/// The derived rule shares everything with the one `indexRules` declares
/// but its aggregate, which `combine(propAggregate, ntName)` takes from the
/// **found name's** `aggregates` child — so a subtype's nodes aggregate
/// what the subtype declares, not what the rule's own type does — and the
/// flags that follow from it:
///
/// ```java
/// this.aggregate = combine(propAggregate, nodeTypeName);
/// this.fulltextEnabled = aggregate.hasNodeAggregates() || original.fulltextEnabled;
/// this.nodeFullTextIndexed = aggregate.hasNodeAggregates() || original.nodeFullTextIndexed;
/// this.indexesAllNodesOfMatchingType = areAlMatchingNodeByTypeIndexed();
/// ```
#[derive(Clone, Copy, Debug)]
pub struct AppliedRule<'rules> {
    rule: &'rules IndexingRule,
    /// The node aggregate declared for the name the rule was found under.
    pub aggregate: &'rules Aggregate,
    /// The derived `fulltextEnabled`.
    pub fulltext_enabled: bool,
    /// The derived `nodeFullTextIndexed`.
    pub node_fulltext_indexed: bool,
    /// The derived `indexesAllNodesOfMatchingType`.
    pub indexes_all_nodes_of_matching_type: bool,
}

impl<'rules> AppliedRule<'rules> {
    /// The rule `rule` as found under `type_name`.
    #[must_use]
    pub fn new(
        rule: &'rules IndexingRule,
        aggregates: &'rules [Aggregate],
        type_name: &str,
    ) -> Self {
        let aggregate = aggregate::for_node_type(aggregates, type_name);
        let node_aggregates = aggregate.has_node_aggregates();
        let node_fulltext_indexed = node_aggregates || rule.node_fulltext_indexed;
        Self {
            rule,
            aggregate,
            fulltext_enabled: node_aggregates || rule.fulltext_enabled,
            node_fulltext_indexed,
            // `areAlMatchingNodeByTypeIndexed` differs from the declared
            // rule's only through `nodeFullTextIndexed`.
            indexes_all_nodes_of_matching_type: node_fulltext_indexed
                || rule.indexes_all_nodes_of_matching_type,
        }
    }

    /// The rule `indexRules` declares.
    #[must_use]
    pub const fn rule(&self) -> &'rules IndexingRule {
        self.rule
    }
}

impl std::ops::Deref for AppliedRule<'_> {
    type Target = IndexingRule;

    fn deref(&self) -> &IndexingRule {
        self.rule
    }
}
