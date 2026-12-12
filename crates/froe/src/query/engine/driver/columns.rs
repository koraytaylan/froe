//! The columns of a result and the values of each row (QL §12.2, §12.9):
//! `QueryImpl.currentRow`, `ResultImpl.getColumnNames`,
//! `getColumnSelectorNames` and `getSelectorNames`, `ResultRowImpl.getPath`
//! and `getValue` with its `jcr:path` and OAK-318 excerpt fallbacks, and
//! the JCR row's path (`oak-jcr` `QueryResultImpl.getRows`, `RowImpl`).
//!
//! Ports `oak-core` `query/QueryImpl.java`, `ResultImpl.java`,
//! `ResultRowImpl.java` and `oak-jcr` `jcr/query/QueryResultImpl.java` of
//! Apache Jackrabbit Oak 1.90.0 (read at the tag).
//!
//! **Origins.** A column's values are read as Oak holds them, row by row,
//! from the property state each came from (`currentProperty`): a stored
//! property of the node as a segment value; the path, a pseudo-property
//! an index answers (`jcr:score`, `rep:…`, `oak:…`), a facet and the
//! `*` aggregate in memory (plan 0013 STATUS, 1319's `Origin` note).

use std::rc::Rc;

use crate::content::NodeState;
use crate::query::QueryError;
use crate::query::engine::evaluate::operands::is_hidden_path;
use crate::query::engine::results::{ResultRow, RowColumns};
use crate::query::engine::selection::row::stored_value;
use crate::query::indexes::property::unreadable;
use crate::query::language::fulltext::excerpt::{ExcerptTree, unselected_excerpt};
use crate::query::model::ast::{Column, Constraint};
use crate::query::model::settings::Settings;
use crate::query::model::values::conversion::{ILLEGAL_ARGUMENT, Origin};
use crate::query::model::values::{PropertyType, PropertyValue, Value};
use crate::query::{QueryColumns, RowValues};

use super::selector::QuerySelectors;

/// `QueryConstants.JCR_PATH`.
const JCR_PATH: &str = "jcr:path";
/// `QueryConstants.REP_EXCERPT`.
const REP_EXCERPT: &str = "rep:excerpt";

/// The row columns of a query.
pub(super) fn row_columns(columns: &[Column]) -> Rc<RowColumns> {
    Rc::new(RowColumns {
        names: columns
            .iter()
            .map(|column| column.column_name.clone())
            .collect(),
    })
}

/// What `QueryResult` reports of the columns (QL §12.9): the column names,
/// the selectors reversed (`QueryImpl.getSelectorNames`) and each
/// column's selector once, in column order.
pub(super) fn query_columns(columns: &[Column], selector_names: &[String]) -> QueryColumns {
    let mut column_selector_names: Vec<String> = Vec::new();
    for column in columns {
        if !column_selector_names.contains(&column.selector_name) {
            column_selector_names.push(column.selector_name.clone());
        }
    }
    QueryColumns {
        column_names: columns
            .iter()
            .map(|column| column.column_name.clone())
            .collect(),
        selector_names: selector_names.iter().rev().cloned().collect(),
        column_selector_names,
    }
}

/// `QueryImpl.currentRow()`: each selector's tree path (none for a null
/// side or a hidden path), each column's `currentProperty()`, each
/// ordering's operand value.
///
/// # Errors
///
/// What reading a value raises.
pub(super) fn current_row(
    selectors: &QuerySelectors<'_, '_>,
    columns: &Rc<RowColumns>,
    distinct_columns: &[bool],
) -> Result<ResultRow, QueryError> {
    selectors.with_row(|evaluator, row| {
        let paths = selectors
            .rows
            .iter()
            .map(|current| {
                current
                    .row
                    .as_ref()
                    .map(|row| row.path.clone())
                    .filter(|path| !is_hidden_path(path))
            })
            .collect();
        let mut values = Vec::with_capacity(selectors.parts.columns.len());
        let mut origins = Vec::with_capacity(selectors.parts.columns.len());
        for column in &selectors.parts.columns {
            let selector = evaluator.selector(&column.selector_name)?;
            let value =
                evaluator.current_named_property(row, selector, &column.property_name, None)?;
            // The property state the value came from decides its reads.
            origins.push(
                value
                    .as_ref()
                    .map_or(Origin::Memory, |current| current.origin),
            );
            values.push(value.map(|current| current.value));
        }
        let mut order_values = Vec::with_capacity(selectors.parts.orderings.len());
        for ordering in &selectors.parts.orderings {
            let value = evaluator.current_property(&ordering.operand, row)?;
            order_values.push(value.map(|current| current.value));
        }
        Ok(ResultRow {
            columns: Rc::clone(columns),
            paths,
            values,
            origins,
            distinct_values: Some(distinct_columns.to_vec()),
            order_values,
        })
    })
}

/// The selectors of the query that made a row, for its paths.
pub(super) struct RowOrigin {
    /// The query's row columns (the row's [`ResultRow::columns`]).
    pub(super) columns: Rc<RowColumns>,
    /// The query's selector names, in `selectors` order.
    pub(super) selector_names: Vec<String>,
    /// The query's constraint (`ResultRowImpl.query.getConstraint()`),
    /// which the excerpt fallback reads.
    pub(super) constraint: Option<Constraint>,
}

/// `Row.getValue` of a delivered row ([`row_value`]), with Oak's
/// `RepositoryException` wrapping.
pub(super) struct DeliveredRow<'r, 'p> {
    /// The row.
    pub(super) row: &'r ResultRow,
    /// The session's root.
    pub(super) root: &'r NodeState<'p>,
    /// The queries of the result.
    pub(super) origins: &'r [RowOrigin],
    /// The image's settings.
    pub(super) settings: &'r Settings,
}

impl RowValues for DeliveredRow<'_, '_> {
    fn value(&self, column: &str) -> Result<Option<PropertyValue>, QueryError> {
        let constraint = self
            .origins
            .iter()
            .find(|origin| Rc::ptr_eq(&origin.columns, &self.row.columns))
            .and_then(|origin| origin.constraint.as_ref());
        row_value(self.row, column, self.root, constraint, self.settings)
            .map_err(QueryError::from_row_access)
    }
}

/// `RowImpl.getPath()` as the JCR result reads it: `getPath(pathSelector)`
/// with `pathSelector` the single column selector, or `getPath(null)`
/// without one; `None` where Oak's answer is `null` or an exception.
pub(super) fn row_path(
    row: &ResultRow,
    path_selector: Option<&str>,
    origins: &[RowOrigin],
) -> Option<String> {
    match path_selector {
        Some(name) => {
            let origin = origins
                .iter()
                .find(|origin| Rc::ptr_eq(&origin.columns, &row.columns))?;
            let index = origin
                .selector_names
                .iter()
                .position(|known| known == name)?;
            row.paths.get(index).cloned().flatten()
        }
        None if row.paths.len() == 1 => row.paths[0].clone(),
        None => None,
    }
}

/// `ResultRowImpl.getPath(null)`.
///
/// # Errors
///
/// `IllegalArgumentException` for a row of several selectors or of none.
pub(super) fn single_path(row: &ResultRow) -> Result<Option<String>, QueryError> {
    match row.paths.len() {
        1 => Ok(row.paths[0].clone()),
        0 => Err(QueryError::new(
            ILLEGAL_ARGUMENT,
            "This query does not have a selector",
        )),
        _ => Err(QueryError::new(ILLEGAL_ARGUMENT, "More than one selector")),
    }
}

/// `ResultRowImpl.getValue(columnName)` (QL §12.2): the column's value; for
/// `jcr:path` not selected, the row's path; for a `rep:excerpt…` column not
/// selected, the OAK-318 fallback over the session tree.
///
/// # Errors
///
/// `IllegalArgumentException("Column not found: …")`, what `getPath()` or
/// the excerpt raises, or a store read error.
pub(super) fn row_value(
    row: &ResultRow,
    column: &str,
    root: &NodeState<'_>,
    constraint: Option<&Constraint>,
    settings: &Settings,
) -> Result<Option<PropertyValue>, QueryError> {
    if let Some(index) = row.columns.index_of(column) {
        return Ok(row.values[index].clone());
    }
    if column == JCR_PATH {
        let path = single_path(row)?;
        return Ok(path
            .map(|path| PropertyValue::single(PropertyType::String, Value::String(path.into()))));
    }
    if column.starts_with(REP_EXCERPT) {
        let selected = row
            .columns
            .index_of(REP_EXCERPT)
            .and_then(|index| row.values[index].as_ref());
        let path = single_path(row)?.unwrap_or_default();
        let tree = session_tree(root, &path)?;
        return unselected_excerpt(column, &path, tree.as_ref(), selected, constraint, settings)
            .map(Some);
    }
    Err(QueryError::new(
        ILLEGAL_ARGUMENT,
        format!("Column not found: {column}"),
    ))
}

/// `query.getTree(path)` when it exists: `None` for a hidden or missing
/// node.
fn session_tree<'p>(root: &NodeState<'p>, path: &str) -> Result<Option<StoreTree<'p>>, QueryError> {
    if is_hidden_path(path) {
        return Ok(None);
    }
    let mut node = *root;
    for name in path.split('/').filter(|name| !name.is_empty()) {
        match node.child_node(name).map_err(|error| unreadable(&error))? {
            Some(child) => node = child,
            None => return Ok(None),
        }
    }
    Ok(Some(StoreTree(node)))
}

/// A session `Tree` over a stored node, as the excerpt reads it.
pub(super) struct StoreTree<'p>(NodeState<'p>);

impl ExcerptTree for StoreTree<'_> {
    fn string_properties(&self) -> Result<Vec<(String, Vec<String>)>, QueryError> {
        let mut out = Vec::new();
        for state in self.0.properties().map_err(|error| unreadable(&error))? {
            if state.name.starts_with(':') {
                continue;
            }
            let value = stored_value(&state)?;
            if value.property_type != PropertyType::String {
                continue;
            }
            let texts = value
                .values
                .into_iter()
                .filter_map(|value| match value {
                    // A stored string, exact as Rust text.
                    Value::String(text) => Some(text.into_lossy()),
                    _ => None,
                })
                .collect();
            out.push((state.name, texts));
        }
        Ok(out)
    }

    fn child(&self, name: &str) -> Result<Option<Self>, QueryError> {
        if name.starts_with(':') {
            return Ok(None);
        }
        Ok(self
            .0
            .child_node(name)
            .map_err(|error| unreadable(&error))?
            .map(StoreTree))
    }
}
