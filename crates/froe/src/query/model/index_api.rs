//! The contract between the engine and the query indexes: `oak-query-spi`
//! `spi/query/QueryIndex.java` (`QueryIndex`, `AdvancedQueryIndex`,
//! `IndexPlan`, `OrderEntry`), `Cursor.java` and `IndexRow.java`
//! (QE §5, QI §1), with the node-type registry view a selector reads
//! (`oak-core` `query/ast/NodeTypeInfo.java`, QE §4.1) and the row view
//! evaluation, columns and results read (QL §12).
//!
//! froe folds Oak's two index forms into one trait: a simple index
//! (`getCost`, `getPlan`, `query(Filter)`: property, node type, reference,
//! traversal) answers one [`IndexPlan`] whose [`IndexPlan::simple_cost`]
//! is its `getCost`; an advanced one (Lucene) answers its `getPlans`. The
//! selection rules that treat them differently (QE §5.1–§5.4) read that
//! field.

use std::any::Any;
use std::path::Path;
use std::rc::Rc;

use crate::content::{NodeState, SegmentProvider};
use crate::java_hash::GenericJavaHashSet;
use crate::query::QueryError;

use super::filter::{Filter, PropertyRestriction};
use super::settings::Settings;
use super::values::{JavaText, PropertyType, PropertyValue};

/// The node-type registry as a selector reads it: `NodeTypeInfo` of
/// `NodeStateNodeTypeInfoProvider` over the query's base state,
/// `/jcr:system/jcr:nodeTypes/<name>` (QE §4.1, QL §4.3–§4.4).
/// `read-node-type-sets` (task 1328) implements it.
pub(crate) trait NodeTypeInfo {
    /// Whether the type node exists (`NodeTypeInfoProvider.getNodeTypeInfo`
    /// answers one that `exists()`).
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "implemented on TypeRegistry and tested")
    )]
    fn exists(&self, name: &str) -> bool;
    /// `jcr:isMixin`.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "implemented on TypeRegistry and tested")
    )]
    fn is_mixin(&self, name: &str) -> bool;
    /// `getSuperTypes()`: `rep:supertypes` as a `HashSet` in stored order.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "implemented on TypeRegistry and tested")
    )]
    fn supertypes(&self, name: &str) -> GenericJavaHashSet<String>;
    /// `getPrimarySubTypes()`: `rep:primarySubtypes`.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "implemented on TypeRegistry and tested")
    )]
    fn primary_subtypes(&self, name: &str) -> GenericJavaHashSet<String>;
    /// `getMixinSubTypes()`: `rep:mixinSubtypes`.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "implemented on TypeRegistry and tested")
    )]
    fn mixin_subtypes(&self, name: &str) -> GenericJavaHashSet<String>;
    /// `getNamesSingleValuesProperties()`: `rep:namedSingleValuedProperties`
    /// in stored order — a selector's wildcard columns.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "implemented on TypeRegistry and tested")
    )]
    fn named_single_valued_properties(&self, name: &str) -> Vec<String>;
}

/// What evaluation, columns and results see of the current row: each
/// selector's path, properties and index columns (QE §4.5, §9; QL §12.2).
/// Selectors are numbered in `QueryImpl.selectors` order.
pub(crate) trait RowView {
    /// `currentPath()`: the selector's path, or `None` for the unmatched
    /// side of an outer join.
    fn selector_path(&self, selector: usize) -> Option<&str>;
    /// `currentOakProperty(relativePath)`: the property (or pseudo-property)
    /// of the selector's node.
    #[cfg(test)]
    fn property(
        &self,
        selector: usize,
        relative_path: &str,
    ) -> Result<Option<PropertyValue>, QueryError>;
    /// `currentRow.getValue(column)`: what the index row holds for a column
    /// ([`IndexRow::column`]).
    ///
    /// # Errors
    ///
    /// What the row throws when the column is read.
    fn index_column(
        &self,
        selector: usize,
        column: &str,
    ) -> Result<Option<&PropertyValue>, QueryError>;
    /// Whether the selector's index is a `FulltextQueryIndex` (QI §1): its
    /// rows already satisfy the full-text conditions.
    fn uses_full_text_index(&self, selector: usize) -> bool;
    /// Whether the selector's index is a `NativeQueryIndex`, the only kind
    /// whose rows `NativeFunctionImpl.evaluate` accepts. In the image every
    /// `NativeQueryIndex` is a `FulltextQueryIndex`, but compatVersion 1's
    /// `AggregateIndex` is a `FulltextQueryIndex` and no `NativeQueryIndex`:
    /// a view that can run it answers this itself (the driver's rows do).
    fn uses_native_query_index(&self, selector: usize) -> bool {
        self.uses_full_text_index(selector)
    }
}

/// What an index reads while it plans and answers: the store, the query's
/// root state, the settings, the registry and the data store binaries are
/// read from.
#[derive(Clone, Copy)]
pub(crate) struct QueryContext<'a> {
    /// The segment provider the store is read through.
    pub(crate) provider: &'a dyn SegmentProvider,
    /// The repository root (`rootState`).
    pub(crate) root: NodeState<'a>,
    /// The image's settings.
    pub(crate) settings: &'a Settings,
    /// The node-type registry.
    #[expect(
        dead_code,
        reason = "carried on QueryContext to match Oak QueryIndex API"
    )]
    pub(crate) node_types: &'a dyn NodeTypeInfo,
    /// A `FileDataStore` directory for binaries held by identifier.
    pub(crate) data_store: Option<&'a Path>,
}

/// `QueryIndex.OrderEntry`: one ordering an index is asked to serve
/// (QE §5.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OrderEntry {
    /// `propertyName`; `function*…` for a function operand. A Java
    /// string: a name an `XPath` escape made can hold an unpaired
    /// surrogate.
    pub(crate) property_name: crate::query::model::values::JavaText,
    /// `propertyType`: `None` for `Type.UNDEFINED`, which
    /// `PropertyValueImpl.getOrderEntry` gives a property; a function gives
    /// `STRING`.
    pub(crate) property_type: Option<PropertyType>,
    /// `Order.DESCENDING`.
    pub(crate) descending: bool,
}

/// `QueryIndex.IndexPlan`, as `IndexPlan.Builder` builds it (QI §1).
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors `IndexPlan.Builder`'s fields one to one"
)]
#[derive(Clone)]
pub(crate) struct IndexPlan {
    /// `getCost(filter, root)` of a simple index; `None` for an advanced
    /// plan, whose cost is computed from the fields below (QE §5.2).
    pub(crate) simple_cost: Option<f64>,
    /// `costPerExecution`; builder default 1.0.
    pub(crate) cost_per_execution: f64,
    /// `costPerEntry`; builder default 1.0.
    pub(crate) cost_per_entry: f64,
    /// `estimatedEntryCount`; builder default 1 000 000.
    pub(crate) estimated_entry_count: i64,
    /// `sortOrder`: the orderings the plan serves, or `None`.
    pub(crate) sort_order: Option<Vec<OrderEntry>>,
    /// `planName` (the index path for Lucene): breaks equal-cost ties
    /// between advanced plans (QE §5.2). `""` stands for Java's `null`, the
    /// name of a compatVersion 1 `LuceneIndex` plan, on which that
    /// tie-break throws.
    pub(crate) plan_name: String,
    /// `pathPrefix`; builder default `/`.
    pub(crate) path_prefix: String,
    /// `supportsPathRestriction`: the entry count is scaled by the path's
    /// share of the tree (QE §5.2).
    pub(crate) supports_path_restriction: bool,
    /// `isFulltextIndex`.
    pub(crate) is_fulltext_index: bool,
    /// `isDelayed`: the index is asynchronous.
    pub(crate) is_delayed: bool,
    /// `includesNodeData`.
    pub(crate) includes_node_data: bool,
    /// `isDeprecated`.
    pub(crate) is_deprecated: bool,
    /// `getPropertyRestriction()`: the restriction the plan was made for.
    pub(crate) property_restriction: Option<PropertyRestriction>,
    /// `getFilter()` / `setFilter`: the preparing filter while planning,
    /// the executing one when the selector runs it (QE §4.5).
    pub(crate) filter: Filter,
    /// What the index keeps for itself (`getDefinition()`, attributes):
    /// only the index that made the plan reads it. Shared, so that the
    /// selector can hand the index a copy of its kept plan with the
    /// executing filter set (`p.setFilter(createFilter(false))`, QE §4.5).
    pub(crate) private_data: Option<Rc<dyn Any>>,
}

impl IndexPlan {
    /// `new IndexPlan.Builder().setPlanName(name).setFilter(filter)` with
    /// every other field at the builder's default (QI §1).
    pub(crate) fn new(plan_name: String, filter: Filter) -> Self {
        Self {
            simple_cost: None,
            cost_per_execution: 1.0,
            cost_per_entry: 1.0,
            estimated_entry_count: 1_000_000,
            sort_order: None,
            plan_name,
            path_prefix: "/".to_owned(),
            supports_path_restriction: false,
            is_fulltext_index: false,
            is_delayed: false,
            includes_node_data: false,
            is_deprecated: false,
            property_restriction: None,
            filter,
            private_data: None,
        }
    }
}

/// `IndexRow`: one row a cursor yields (QI §1, QE §9).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct IndexRow {
    /// `getPath()`, absolute.
    pub(crate) path: String,
    /// `getValue(column)` for the columns the index answers (`jcr:score`,
    /// `rep:excerpt…`, `rep:facet(…)`, …), in the order the index set them;
    /// a column not listed reads as null.
    pub(crate) columns: Vec<(String, Option<PropertyValue>)>,
    /// `isVirtualRow()`: a spellcheck or suggest row, accepted without an
    /// existence or type check (QE §4.5).
    pub(crate) is_virtual: bool,
    /// The columns whose `getValue(column)` throws: what Oak's row computes
    /// only when the column is read, and fails on there (`FulltextIndex`'s
    /// `IndexResultRow.getValue`: a score explanation, suggestion or
    /// excerpt map that is `null`, a facet count that fails). The engine
    /// raises the error where it reads the column ([`IndexRow::column`]);
    /// a row whose column is never read never raises it.
    ///
    /// **Extension** of the frozen 1306 interface (plan 0013, the engine
    /// follow-up to task 1338): Oak's `IndexRow` is an interface whose
    /// `getValue` may throw, which a list of values cannot express. Set it
    /// with [`IndexRow::fail_column`] and [`IndexRow::fail_columns_with_prefix`].
    pub(crate) failing_columns: Vec<(FailingColumn, QueryError)>,
}

/// Which columns of an [`IndexRow`] throw when read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FailingColumn {
    /// The column of this name.
    Named(String),
    /// Every column whose name starts with this (`columnName.startsWith`,
    /// as Oak tests `rep:excerpt…` and `rep:facet…`).
    Prefixed(String),
}

impl FailingColumn {
    /// Whether reading `column` throws.
    fn matches(&self, column: &str) -> bool {
        match self {
            Self::Named(name) => name == column,
            Self::Prefixed(prefix) => column.starts_with(prefix.as_str()),
        }
    }
}

impl IndexRow {
    /// A row at `path` with no columns.
    pub(crate) fn new(path: String) -> Self {
        Self {
            path,
            columns: Vec::new(),
            is_virtual: false,
            failing_columns: Vec::new(),
        }
    }

    /// `getValue(column)`: the error of a failing column (the first that
    /// matches), else the value the index set (`None`, a null, when it set
    /// none).
    ///
    /// # Errors
    ///
    /// The exception Oak's row throws when the column is read.
    pub(crate) fn column(&self, name: &str) -> Result<Option<&PropertyValue>, QueryError> {
        if let Some((_, error)) = self
            .failing_columns
            .iter()
            .find(|(failing, _)| failing.matches(name))
        {
            return Err(error.clone());
        }
        Ok(self
            .columns
            .iter()
            .find(|(column, _)| column == name)
            .and_then(|(_, value)| value.as_ref()))
    }

    /// Makes reading `column` throw `error`.
    pub(crate) fn fail_column(&mut self, column: impl Into<String>, error: QueryError) {
        self.failing_columns
            .push((FailingColumn::Named(column.into()), error));
    }

    /// Makes reading any column whose name starts with `prefix` throw
    /// `error`.
    pub(crate) fn fail_columns_with_prefix(
        &mut self,
        prefix: impl Into<String>,
        error: QueryError,
    ) {
        self.failing_columns
            .push((FailingColumn::Prefixed(prefix.into()), error));
    }
}

/// `Cursor`: the rows of one executed plan, in the index's order.
pub(crate) trait Cursor {
    /// The next row, or `None` at the end. An error is raised where Oak's
    /// `next()` raises it, after the rows before it (QL §13.1).
    fn next_row(&mut self) -> Result<Option<IndexRow>, QueryError>;
    /// The nodes read so far, for the read limit and `MEASURE` (QL §13.1,
    /// §12.5).
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "implemented by cursors and read in tests")
    )]
    fn read_count(&self) -> u64;
}

/// `QueryIndex` and `AdvancedQueryIndex` (QE §5, QI §1).
pub(crate) trait QueryIndex {
    /// `getIndexName()`.
    fn index_name(&self) -> &'static str;
    /// `instanceof FulltextQueryIndex`: the full-text, spellcheck, suggest
    /// and similar conditions of the selector trust this index's rows
    /// (`FullTextSearchImpl.evaluate` and `evaluateStop`; QE §4.5, QI §1).
    /// In the image `AggregateIndex` and `LucenePropertyIndex` are.
    fn is_full_text_query_index(&self) -> bool {
        false
    }
    /// `instanceof NativeQueryIndex`: `NativeFunctionImpl.evaluate` trusts
    /// this index's rows. In the image only `LucenePropertyIndex` is;
    /// `AggregateIndex` is not, so a native condition fails on its rows.
    fn is_native_query_index(&self) -> bool {
        false
    }
    /// `getMinimumCost()`: the indexes are tried in ascending order of it
    /// and the loop stops past the best cost (QE §5.1).
    fn minimum_cost(&self) -> f64;
    /// The plans for `filter`: `getPlans(filter, sortOrder, root)`, or the
    /// one plan carrying `getCost` of a simple index.
    fn plans(
        &self,
        filter: &Filter,
        sort: &[OrderEntry],
        cx: &QueryContext<'_>,
    ) -> Result<Vec<IndexPlan>, QueryError>;
    /// `getPlanDescription(plan, root)` / `getPlan(filter, root)`: the plan
    /// text `EXPLAIN` prints (QE §10), a Java string: it can quote a name,
    /// a value or a query that holds an unpaired surrogate.
    fn plan_description(
        &self,
        plan: &IndexPlan,
        cx: &QueryContext<'_>,
    ) -> Result<JavaText, QueryError>;
    /// The cost details `EXPLAIN` and the logs print for a plan.
    fn cost_info(&self, plan: &IndexPlan) -> String;
    /// `query(plan, root)` / `query(filter, root)`: the plan's rows.
    fn query<'a>(
        &self,
        plan: &IndexPlan,
        cx: &QueryContext<'a>,
    ) -> Result<Box<dyn Cursor + 'a>, QueryError>;
}
