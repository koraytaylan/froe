//! The selectors' current rows together with what kind of index each
//! selector runs: `selector.getIndex() instanceof FulltextQueryIndex` and
//! `instanceof NativeQueryIndex`, the type tests `FullTextSearchImpl`,
//! `SpellcheckImpl`, `SuggestImpl`, `SimilarImpl` and `NativeFunctionImpl`
//! make (QE §4.5).
//!
//! [`StoreRow`] carries the full-text answer in each [`SelectorRow`]
//! (`SelectorRow::full_text_index`); [`KindedRow`] adds the native one,
//! which only compatVersion 1's `AggregateIndex` (a `FulltextQueryIndex`
//! and no `NativeQueryIndex`) tells apart.
//!
//! [`SelectorRow`]: crate::query::engine::selection::row::SelectorRow

use crate::query::QueryError;
use crate::query::engine::evaluate::operands::RowNodes;
use crate::query::engine::selection::row::StoreRow;
use crate::query::model::index_api::{NodeTypeInfo, RowView};
use crate::query::model::values::PropertyValue;

/// [`StoreRow`] with each selector's `instanceof NativeQueryIndex`.
pub(super) struct KindedRow<'v, 'r, 'a> {
    /// The rows over the store.
    pub(super) row: &'v StoreRow<'r, 'a>,
    /// Whether each selector's index is a `NativeQueryIndex`, in
    /// `QueryImpl.selectors` order.
    pub(super) native: &'v [bool],
}

impl RowView for KindedRow<'_, '_, '_> {
    fn selector_path(&self, selector: usize) -> Option<&str> {
        self.row.selector_path(selector)
    }

    fn property(
        &self,
        selector: usize,
        relative_path: &str,
    ) -> Result<Option<PropertyValue>, QueryError> {
        self.row.property(selector, relative_path)
    }

    fn index_column(
        &self,
        selector: usize,
        column: &str,
    ) -> Result<Option<&PropertyValue>, QueryError> {
        self.row.index_column(selector, column)
    }

    fn uses_full_text_index(&self, selector: usize) -> bool {
        self.row.uses_full_text_index(selector)
    }

    fn uses_native_query_index(&self, selector: usize) -> bool {
        self.native.get(selector).copied().unwrap_or(false)
    }

    fn node_types(&self) -> &dyn NodeTypeInfo {
        self.row.node_types()
    }
}

impl RowNodes for KindedRow<'_, '_, '_> {
    fn is_virtual_row(&self, selector: usize) -> bool {
        self.row.is_virtual_row(selector)
    }

    fn node_exists(&self, path: &str) -> Result<bool, QueryError> {
        self.row.node_exists(path)
    }

    fn node_property(&self, path: &str, name: &str) -> Result<Option<PropertyValue>, QueryError> {
        self.row.node_property(path, name)
    }

    fn node_properties(&self, path: &str) -> Result<Vec<PropertyValue>, QueryError> {
        self.row.node_properties(path)
    }

    fn child_paths(&self, path: &str) -> Result<Vec<String>, QueryError> {
        self.row.child_paths(path)
    }
}
