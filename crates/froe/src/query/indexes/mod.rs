//! The query indexes Oak offers a filter, in its provider order: the
//! node-type registry the selectors read, traversal, the property family
//! (property, unique, node type, reference) and Lucene
//! (`docs/analysis/query-indexes.md`, QI; QE §1.1).
//!
//! Each child is filled by the task of plan 0013 its module comment
//! names:
//!
//! * `type_registry` — the node-type sets a selector's filter carries and
//!   the `NodeTypeInfo` view of the registry (QE §4.1, QI §2.5, QL §4.3);
//! * `traversal` — `TraversingIndex`: its cost and the tree walk
//!   (QE §6.1, QE §5.6, QL §13.2);
//! * `property` — `PropertyIndex` and its mirror and unique strategies:
//!   plans, counting and entry walks (QI §2.2–§2.4, QE §6.2);
//! * `node_type` — `NodeTypeIndex` and `ReferenceIndex`
//!   (QI §2.5–§2.6, QE §6.3–§6.4);
//! * `lucene` — `LucenePropertyIndex` and compatVersion 1: planning, the
//!   Lucene request, full-text queries, the cursor and the auxiliary
//!   features (QI §3, §4, §6; QE §6.5–§6.6).
//!
//! Here: [`OfferedIndexes`], the list `WhiteboardIndexProvider` answers.

pub(crate) mod lucene;
pub(crate) mod node_type;
pub(crate) mod property;
pub(crate) mod traversal;
pub(crate) mod type_registry;

use crate::query::model::index_api::QueryIndex;
use crate::query::model::values::conversion::BinaryContent;

use lucene::cursor::LucenePropertyIndex;
use lucene::cursor::compat::AggregateLuceneIndex;
use node_type::NodeTypeIndex;
use node_type::reference::ReferenceIndex;
use property::plan::PropertyIndex;

/// The query indexes the image's only provider, `WhiteboardIndexProvider`,
/// answers for every query (QE §1.1), each built as its provider builds
/// it.
///
/// `TraversingIndex` is not among them: the engine adds it itself
/// (QE §5.4). The engine orders the list by minimum cost, stably
/// (`MINIMAL_COST_ORDERING`); every minimum cost differs, so the order
/// here decides nothing, but it is the provider order all the same.
pub(crate) struct OfferedIndexes<'b> {
    /// `PropertyIndexProvider`: one `PropertyIndex`.
    property: PropertyIndex<'b>,
    /// `LuceneIndexProvider`'s first: `AggregateIndex(new LuceneIndex(…))`,
    /// compatVersion 1 (QE §6.6).
    aggregate: AggregateLuceneIndex<'b>,
    /// `LuceneIndexProvider`'s second: `LucenePropertyIndex`, which reaches
    /// every `LuceneFeature` through the definition it plans (QE §6.5).
    lucene: LucenePropertyIndex<'b>,
}

impl<'b> OfferedIndexes<'b> {
    /// The indexes, reading the stored binaries a restriction value holds
    /// (a join's value) through `binaries`.
    pub(crate) fn new(binaries: &'b dyn BinaryContent) -> Self {
        Self {
            property: PropertyIndex::new(binaries),
            aggregate: AggregateLuceneIndex::new(binaries),
            lucene: LucenePropertyIndex::new(binaries),
        }
    }

    /// `WhiteboardIndexProvider.getQueryIndexes`: the providers'
    /// lists concatenated in service order — `PropertyIndexProvider`,
    /// `NodeTypeIndexProvider`, `ReferenceIndexProvider`, then
    /// `LuceneIndexProvider` (aggregate first, then `LucenePropertyIndex`).
    pub(crate) fn as_list(&self) -> [&dyn QueryIndex; 5] {
        [
            &self.property,
            &NodeTypeIndex,
            &ReferenceIndex,
            &self.aggregate,
            &self.lucene,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::OfferedIndexes;
    use crate::query::model::values::conversion::NO_STORE;

    // QE §1.1: the provider order and each index's name and minimum cost.
    #[test]
    fn the_indexes_are_offered_in_the_provider_order() {
        let offered = OfferedIndexes::new(NO_STORE);
        let list = offered.as_list();
        let names: Vec<&str> = list.iter().map(|index| index.index_name()).collect();
        assert_eq!(
            names,
            [
                "property",
                "nodeType",
                "reference",
                "aggregate lucene",
                "lucene-property"
            ]
        );
        let costs: Vec<f64> = list.iter().map(|index| index.minimum_cost()).collect();
        assert_eq!(costs, [2.0, 2.05, 1.0, 2.2, 2.1]);
    }
}
