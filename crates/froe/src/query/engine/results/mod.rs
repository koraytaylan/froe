//! Result handling after evaluation: the combined filter iterator,
//! in-memory ordering, distinct, offset and limit under the memory limit,
//! explicit and alternative unions, and facet merging across a union.
//!
//! QE §7 (§7.1–§7.6), QL §12.1–§12.4 and QI §6.3.3 specify it, from
//! `oak-core` `query/FilterIterators.java`, `ResultRowImpl.java`,
//! `UnionQueryImpl.java`, `oak-query-spi` `query/facet/FacetResult.java`
//! and `oak-commons` `collections/IteratorUtils.java` and
//! `json/JsopTokenizer.java` (Apache Jackrabbit Oak 1.90.0, read at the
//! tag).
//!
//! # The pull model
//!
//! Oak chains `java.util.Iterator`s. Every one here does its work in
//! `hasNext()`, and `next()` after a `true` only hands over the row it
//! holds, so one [`RowStream::next_row`] stands for one `hasNext()`
//! followed by `next()`, and the streams pull their sources exactly when
//! Oak's iterators do: an exception surfaces after the same rows. Where
//! Oak calls `hasNext()` ahead of `next()` (`QueryImpl.getRows` forcing a
//! sorted result, the facet merger, the merge of a union), a [`Peeked`]
//! holds the row pulled early.
//!
//! Every exception raised here is raised while iterating
//! ([`QueryError::while_iterating`]): `getRows()` runs after `execute`
//! (QL §1.3).
//!
//! Children:
//!
//! * `sort` — `ResultRowImpl.getComparator` and `FilterIterators.SortIterator`;
//! * `distinct` — `ResultRowImpl.hashCode`/`equals` and
//!   `FilterIterators.DistinctIterator`;
//! * `union` — `UnionQueryImpl.getRows`: concatenation or
//!   `IteratorUtils.mergeSorted`, then the union's own combined filter;
//! * `facet_merge` — `UnionQueryImpl.FacetMerger` and `FacetResult`.
//!
//! Task 1333 `sort-distinct-page-and-merge-unions` of plan 0013 fills this
//! module; `run-the-engine` (1338) builds the rows and calls it.

use std::rc::Rc;

use crate::query::QueryError;
use crate::query::model::settings::Settings;
use crate::query::model::values::conversion::{BinaryContent, Origin, ValueError};
use crate::query::model::values::{JavaText, PropertyValue};

#[allow(
    dead_code,
    reason = "run-the-engine (1338) distincts query and union rows"
)]
pub(crate) mod distinct;
#[allow(
    dead_code,
    reason = "run-the-engine (1338) merges the facets of a union"
)]
pub(crate) mod facet_merge;
#[allow(dead_code, reason = "run-the-engine (1338) sorts query and union rows")]
pub(crate) mod sort;
#[allow(dead_code, reason = "run-the-engine (1338) executes unions")]
pub(crate) mod union;

pub(crate) use sort::RowOrder;

/// `java.lang.UnsupportedOperationException`.
const UNSUPPORTED_OPERATION: &str = "java.lang.UnsupportedOperationException";

/// The columns of the query that made a row (`ResultRowImpl.query`):
/// `getColumnIndex` and the facet merger look names up here, and a row of
/// a union keeps its own branch's columns.
#[allow(dead_code, reason = "run-the-engine (1338) builds the rows")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RowColumns {
    /// `ColumnImpl.getColumnName()`, in column order.
    pub(crate) names: Vec<JavaText>,
}

impl RowColumns {
    /// `QueryImpl.getColumnIndex(columnName)`: the first column of that
    /// name.
    #[must_use]
    pub(crate) fn index_of(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|column| *column == name)
    }
}

/// One `ResultRowImpl`: what sort, distinct, the union and the facet merger
/// read of a row.
#[allow(dead_code, reason = "run-the-engine (1338) builds the rows")]
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ResultRow {
    /// The columns of the query that made the row.
    pub(crate) columns: Rc<RowColumns>,
    /// `trees[i].getPath()` per selector, in `selectors` order; `None` for
    /// the unmatched side of an outer join.
    pub(crate) paths: Vec<Option<String>>,
    /// The column values, in column order.
    pub(crate) values: Vec<Option<PropertyValue>>,
    /// How each value reads (`getValue(Type)`), from the property state
    /// it came from: `Segment` for a stored property of the node,
    /// `Memory` for the path, an index column, a pseudo-property, a null
    /// (plan 0013 STATUS, 1319's `Origin` note).
    pub(crate) origins: Vec<Origin>,
    /// `distinctValues`: which columns distinct compares
    /// ([`distinct_column`]); `None` only for an `EXPLAIN` row.
    pub(crate) distinct_values: Option<Vec<bool>>,
    /// `orderValues`: each ordering's operand value, in ordering order.
    pub(crate) order_values: Vec<Option<PropertyValue>>,
}

/// `QueryImpl.init`: whether distinct compares the column whose property
/// is `property_name` — every column except `jcr:score` and
/// `rep:facet(…)` (QE §3.1 step 4, §7.4).
#[allow(dead_code, reason = "run-the-engine (1338) builds the rows")]
#[must_use]
pub(crate) fn distinct_column(property_name: &str) -> bool {
    property_name != "jcr:score" && !property_name.starts_with("rep:facet(")
}

/// A source of rows: a `java.util.Iterator<ResultRowImpl>`.
pub(crate) trait RowStream {
    /// `hasNext()`, then `next()` when it is true: the next row, or `None`
    /// at the end. A stream is not pulled again after `None` or an error.
    fn next_row(&mut self) -> Result<Option<ResultRow>, QueryError>;
}

/// A boxed [`RowStream`].
pub(crate) type Rows<'a> = Box<dyn RowStream + 'a>;

/// Rows already in memory, in order (tests, `EXPLAIN` rows).
#[allow(dead_code, reason = "run-the-engine (1338) returns the explain row")]
pub(crate) struct RowList {
    /// The rows not yet returned, reversed.
    rows: Vec<ResultRow>,
}

#[allow(dead_code, reason = "run-the-engine (1338) returns the explain row")]
impl RowList {
    /// The rows, returned in this order.
    #[must_use]
    pub(crate) fn new(mut rows: Vec<ResultRow>) -> Self {
        rows.reverse();
        Self { rows }
    }
}

impl RowStream for RowList {
    fn next_row(&mut self) -> Result<Option<ResultRow>, QueryError> {
        Ok(self.rows.pop())
    }
}

/// A stream whose `hasNext()` may be called ahead of `next()`, holding
/// the row it pulled: `QueryImpl.getRows` forcing a sorted result
/// (QE §3.3 step 5), commons-collections' `PeekingIterator` in the facet
/// merger.
pub(crate) struct Peeked<'a> {
    /// The source.
    source: Rows<'a>,
    /// Whether an early `hasNext()` pulled the source.
    pulled: bool,
    /// What it pulled: the row, or `None` at the end.
    held: Option<ResultRow>,
}

impl<'a> Peeked<'a> {
    /// `source`, nothing pulled yet.
    #[must_use]
    pub(crate) fn new(source: Rows<'a>) -> Self {
        Self {
            source,
            pulled: false,
            held: None,
        }
    }

    /// `hasNext()`: pulls the source once and holds what it gave.
    pub(crate) fn has_next(&mut self) -> Result<bool, QueryError> {
        Ok(self.peek()?.is_some())
    }

    /// `peek()`: the next row, pulled once and held.
    pub(crate) fn peek(&mut self) -> Result<Option<&ResultRow>, QueryError> {
        if !self.pulled {
            self.held = self.source.next_row()?;
            self.pulled = true;
        }
        Ok(self.held.as_ref())
    }
}

impl RowStream for Peeked<'_> {
    fn next_row(&mut self) -> Result<Option<ResultRow>, QueryError> {
        if self.pulled {
            self.pulled = false;
            return Ok(self.held.take());
        }
        self.source.next_row()
    }
}

/// `FilterIterators.newCombinedFilter(it, distinct, limit, offset,
/// orderBy, settings)` (QE §7.1, QL §12.1): distinct, then the sort, then
/// offset, then limit — each only when it applies. `limit` is
/// `Long.MAX_VALUE` for none, `offset` 0 for none; both are non-negative
/// (`setLimit`/`setOffset` refuse negatives).
#[allow(dead_code, reason = "run-the-engine (1338) filters query rows")]
pub(crate) fn combined_filter<'a>(
    source: Rows<'a>,
    distinct: bool,
    limit: i64,
    offset: i64,
    order_by: Option<RowOrder<'a>>,
    settings: &Settings,
    binaries: &'a dyn BinaryContent,
) -> Rows<'a> {
    let mut rows = source;
    if distinct {
        rows = Box::new(distinct::DistinctRows::new(
            rows,
            settings.limit_in_memory,
            binaries,
        ));
    }
    if let Some(order_by) = order_by {
        // `(int) min(MAX_INT, min(MAX_INT, offset) + min(MAX_INT, limit))`.
        let max = (offset.min(i64::from(i32::MAX)) + limit.min(i64::from(i32::MAX)))
            .min(i64::from(i32::MAX));
        rows = Box::new(sort::SortRows::new(
            rows,
            order_by,
            max,
            settings.limit_in_memory,
        ));
    }
    if offset != 0 {
        rows = Box::new(OffsetRows {
            source: rows,
            offset,
            skipped: false,
        });
    }
    if limit < i64::MAX {
        rows = Box::new(LimitRows {
            source: rows,
            limit,
            count: 0,
        });
    }
    rows
}

/// `QueryImpl.saturatedAdd(limit, offset)`: the limit each side of a
/// union runs with (`UnionQueryImpl.applyLimitOffset`, QE §2.4), from the
/// union's limit (`Long.MAX_VALUE` when unset) and offset (0 when unset).
#[allow(
    dead_code,
    reason = "run-the-engine (1338) limits the sides of a union"
)]
#[must_use]
pub(crate) fn side_limit(limit: Option<i64>, offset: Option<i64>) -> i64 {
    limit
        .unwrap_or(i64::MAX)
        .saturating_add(offset.unwrap_or(0))
}

/// `FilterIterators.checkMemoryLimit(count, settings)` (QL §13.1).
pub(crate) fn check_memory_limit(count: u64, limit_in_memory: u64) -> Result<(), QueryError> {
    if count > limit_in_memory {
        return Err(QueryError::new(
            UNSUPPORTED_OPERATION,
            format!(
                "The query read more than {limit_in_memory} nodes in memory. \
                 To avoid running out of memory, processing was stopped."
            ),
        )
        .while_iterating());
    }
    Ok(())
}

/// A value operation's exception, thrown while iterating.
pub(crate) fn value_error(error: ValueError) -> QueryError {
    error.into_query_error().while_iterating()
}

/// `FilterIterators.OffsetIterator`: on the first `hasNext()`, skips
/// `offset` rows or to the end.
struct OffsetRows<'a> {
    /// The source.
    source: Rows<'a>,
    /// The rows to skip.
    offset: i64,
    /// Whether they were skipped.
    skipped: bool,
}

impl RowStream for OffsetRows<'_> {
    fn next_row(&mut self) -> Result<Option<ResultRow>, QueryError> {
        if !self.skipped {
            self.skipped = true;
            // `for (int i = 0; i < offset && source.hasNext(); i++)
            // source.next();` — past 2^31 the `int` wraps and stays below
            // `offset`, so the loop ends only at the source's end, which
            // the read limit reaches first; counting in `i64` reads the
            // same rows.
            let mut skipped = 0;
            while skipped < self.offset {
                if self.source.next_row()?.is_none() {
                    return Ok(None);
                }
                skipped += 1;
            }
        }
        self.source.next_row()
    }
}

/// `FilterIterators.LimitIterator`: `count < limit && source.hasNext()`,
/// so the source is not pulled once `limit` rows were returned.
struct LimitRows<'a> {
    /// The source.
    source: Rows<'a>,
    /// The most rows returned.
    limit: i64,
    /// The rows returned.
    count: i64,
}

impl RowStream for LimitRows<'_> {
    fn next_row(&mut self) -> Result<Option<ResultRow>, QueryError> {
        if self.count >= self.limit {
            return Ok(None);
        }
        let row = self.source.next_row()?;
        if row.is_some() {
            self.count += 1;
        }
        Ok(row)
    }
}

#[cfg(test)]
pub(super) mod fixtures {
    //! Synthetic rows for the tests of this module and its children.

    use std::cell::Cell;
    use std::rc::Rc;

    use super::{ResultRow, RowColumns, RowStream};
    use crate::query::QueryError;
    use crate::query::model::values::conversion::Origin;
    use crate::query::model::values::{PropertyType, PropertyValue, Value};

    /// Columns named `names`, every one read from memory.
    pub(crate) fn columns(names: &[&str]) -> Rc<RowColumns> {
        Rc::new(RowColumns {
            names: names.iter().map(|&name| name.into()).collect(),
        })
    }

    /// A LONG.
    pub(crate) fn long(value: i64) -> PropertyValue {
        PropertyValue::single(PropertyType::Long, Value::Long(value))
    }

    /// A LONG array.
    pub(crate) fn longs(values: &[i64]) -> PropertyValue {
        PropertyValue::array(
            PropertyType::Long,
            values.iter().map(|&value| Value::Long(value)).collect(),
        )
    }

    /// A STRING.
    pub(crate) fn string(text: &str) -> PropertyValue {
        PropertyValue::single(PropertyType::String, Value::String(text.into()))
    }

    /// A row of one selector at `path` with `values`, every column
    /// distinct, ordered by `order`.
    pub(crate) fn row(
        columns: &Rc<RowColumns>,
        path: &str,
        values: Vec<Option<PropertyValue>>,
        order: Vec<Option<PropertyValue>>,
    ) -> ResultRow {
        ResultRow {
            columns: Rc::clone(columns),
            paths: vec![Some(path.to_owned())],
            distinct_values: Some(vec![true; values.len()]),
            origins: vec![Origin::Memory; values.len()],
            values,
            order_values: order,
        }
    }

    /// The last path element of each row's first path.
    pub(crate) fn names(rows: &[ResultRow]) -> Vec<String> {
        rows.iter()
            .map(|row| {
                row.paths[0]
                    .as_deref()
                    .and_then(|path| path.rsplit('/').next())
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect()
    }

    /// Every row of `rows`, or the first error.
    pub(crate) fn drain(rows: &mut dyn RowStream) -> Result<Vec<ResultRow>, QueryError> {
        let mut all = Vec::new();
        while let Some(row) = rows.next_row()? {
            all.push(row);
        }
        Ok(all)
    }

    /// Rows given one by one, then an error if one is set; counts the
    /// pulls.
    pub(crate) struct Scripted {
        /// The rows, reversed.
        rows: Vec<ResultRow>,
        /// The error after the rows.
        fail: Option<QueryError>,
        /// The pulls so far, shared with the test.
        pub(crate) pulls: Rc<Cell<usize>>,
    }

    impl Scripted {
        /// `rows` in order, then the end.
        pub(crate) fn new(mut rows: Vec<ResultRow>) -> Self {
            rows.reverse();
            Self {
                rows,
                fail: None,
                pulls: Rc::default(),
            }
        }

        /// `rows` in order, then `error`.
        pub(crate) fn failing(rows: Vec<ResultRow>, error: QueryError) -> Self {
            Self {
                fail: Some(error),
                ..Self::new(rows)
            }
        }
    }

    impl RowStream for Scripted {
        fn next_row(&mut self) -> Result<Option<ResultRow>, QueryError> {
            self.pulls.set(self.pulls.get() + 1);
            if let Some(row) = self.rows.pop() {
                return Ok(Some(row));
            }
            match self.fail.take() {
                Some(error) => Err(error),
                None => Ok(None),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    //! QE §14 #17–#23 over the F2 fixture's rows, and the memory limit.

    use std::rc::Rc;

    use super::fixtures::{Scripted, columns, drain, long, longs, names, row, string};
    use super::*;
    use crate::query::ErrorPhase;
    use crate::query::model::values::conversion::NO_STORE;

    /// The F2 property an ordering reads.
    #[derive(Clone, Copy)]
    enum Key {
        Num,
        Title,
        Path,
        Kind,
    }

    /// F2 (QE §14): `/content/qe/p/n00…n29`, `kind` `'x'` for even and
    /// `'y'` for odd, `num` LONG = index except `n05` STRING `'5'`, `n07`
    /// none, `n09` `[1, 2]`, `n10` `[1]`; `title` cycling `'b'`, `'B'`,
    /// `'a'`, `'é'`, `'z'`. Columns `[kind]`, `[num]`; ordered by `keys`.
    fn f2(keys: &[Key]) -> Vec<ResultRow> {
        let columns = columns(&["kind", "num"]);
        (0..30)
            .map(|index: i64| {
                let path = format!("/content/qe/p/n{index:02}");
                let kind = string(if index % 2 == 0 { "x" } else { "y" });
                let num = match index {
                    5 => Some(string("5")),
                    7 => None,
                    9 => Some(longs(&[1, 2])),
                    10 => Some(longs(&[1])),
                    _ => Some(long(index)),
                };
                let title = string(["b", "B", "a", "é", "z"][(index % 5) as usize]);
                let order = keys
                    .iter()
                    .map(|key| match key {
                        Key::Num => num.clone(),
                        Key::Title => Some(title.clone()),
                        Key::Path => Some(string(&path)),
                        Key::Kind => Some(kind.clone()),
                    })
                    .collect();
                row(&columns, &path, vec![Some(kind), num], order)
            })
            .collect()
    }

    /// `newCombinedFilter` over F2 ordered by `keys` (`DESC` per flag).
    fn filtered(keys: &[(Key, bool)], distinct: bool, limit: i64, offset: i64) -> Vec<String> {
        let rows = f2(&keys.iter().map(|&(key, _)| key).collect::<Vec<_>>());
        let order = (!keys.is_empty()).then(|| {
            RowOrder::new(
                keys.iter().map(|&(_, descending)| descending).collect(),
                NO_STORE,
            )
        });
        let mut filtered = combined_filter(
            Box::new(RowList::new(rows)),
            distinct,
            limit,
            offset,
            order,
            &Settings::IMAGE,
            NO_STORE,
        );
        names(&drain(&mut *filtered).expect("rows"))
    }

    /// `n00`, `n01`, … for `indexes`.
    fn n(indexes: impl IntoIterator<Item = usize>) -> Vec<String> {
        indexes
            .into_iter()
            .map(|index| format!("n{index:02}"))
            .collect()
    }

    /// #17: null first, the array `[1, 2]` before `1` and `[1]` (a list
    /// that runs out first sorts after), every LONG before the STRING.
    #[test]
    fn order_by_mixed_types_ascending() {
        let mut expected = n([7, 0, 9, 1, 10, 2, 3, 4, 6, 8]);
        expected.extend(n(11..30));
        expected.extend(n([5]));
        assert_eq!(filtered(&[(Key::Num, false)], false, i64::MAX, 0), expected);
    }

    /// #18: reversed, ties (`n01`, `n10`) still in arrival order, null last.
    #[test]
    fn order_by_mixed_types_descending() {
        let mut expected = n([5]);
        expected.extend(n((11..30).rev()));
        expected.extend(n([8, 6, 4, 3, 2, 1, 10, 9, 0, 7]));
        assert_eq!(filtered(&[(Key::Num, true)], false, i64::MAX, 0), expected);
    }

    /// #19: `String.compareTo`, case-sensitive: `B` < `a` < `b` < `z` < `é`.
    #[test]
    fn order_by_title_is_utf16_order() {
        let expected: Vec<String> = [1, 2, 0, 4, 3]
            .iter()
            .flat_map(|&group| n((0..30).filter(move |index| index % 5 == group)))
            .collect();
        assert_eq!(
            filtered(&[(Key::Title, false)], false, i64::MAX, 0),
            expected
        );
    }

    /// #20: the path as a STRING, descending.
    #[test]
    fn order_by_path_descending() {
        assert_eq!(
            filtered(&[(Key::Path, true)], false, i64::MAX, 0),
            n((0..30).rev())
        );
    }

    /// #21: `kind` ascending, then `num` descending within a kind.
    #[test]
    fn order_by_two_keys() {
        let mut expected = n((12..30).rev().filter(|index| index % 2 == 0));
        expected.extend(n([8, 6, 4, 2, 10, 0, 5]));
        expected.extend(n((11..30).rev().filter(|index| index % 2 == 1)));
        expected.extend(n([3, 1, 9, 7]));
        assert_eq!(
            filtered(&[(Key::Kind, false), (Key::Num, true)], false, i64::MAX, 0),
            expected
        );
    }

    /// #22: distinct compares the paths too, so per-row paths never
    /// collapse; a repeated row does.
    #[test]
    fn distinct_includes_the_paths() {
        assert_eq!(filtered(&[], true, i64::MAX, 0), n(0..30));
        let rows = f2(&[]);
        let mut repeated = rows.clone();
        repeated.extend(rows);
        let mut distinct = combined_filter(
            Box::new(RowList::new(repeated)),
            true,
            i64::MAX,
            0,
            None,
            &Settings::IMAGE,
            NO_STORE,
        );
        assert_eq!(names(&drain(&mut *distinct).expect("rows")), n(0..30));
    }

    /// #23: `OPTION(LIMIT 5, OFFSET 3)`, without and with `ORDER BY [num]`.
    #[test]
    fn offset_and_limit_after_the_sort() {
        assert_eq!(filtered(&[], false, 5, 3), n([3, 4, 5, 6, 7]));
        assert_eq!(
            filtered(&[(Key::Num, false)], false, 5, 3),
            n([1, 10, 2, 3, 4])
        );
    }

    /// The sort keeps `max` rows, trimming whenever it holds more than
    /// `2 × max`, and stays stable across the trims.
    #[test]
    fn the_truncating_sort_stays_stable() {
        let columns = columns(&[]);
        let rows: Vec<ResultRow> = (0..30)
            .map(|index| {
                let key = Some(long(i64::from(index % 3 != 0)));
                row(&columns, &format!("/r{index:02}"), vec![], vec![key])
            })
            .collect();
        let mut sorted = combined_filter(
            Box::new(RowList::new(rows)),
            false,
            4,
            0,
            Some(RowOrder::new(vec![false], NO_STORE)),
            &Settings::IMAGE,
            NO_STORE,
        );
        assert_eq!(
            names(&drain(&mut *sorted).expect("rows")),
            ["r00", "r03", "r06", "r09"]
        );
    }

    /// `LimitIterator` stops pulling once `limit` rows were returned, and
    /// `OffsetIterator` pulls the skipped rows first.
    #[test]
    fn the_limit_stops_pulling() {
        let source = Scripted::new(f2(&[]));
        let pulls = Rc::clone(&source.pulls);
        let mut rows = combined_filter(
            Box::new(source),
            false,
            5,
            3,
            None,
            &Settings::IMAGE,
            NO_STORE,
        );
        assert_eq!(drain(&mut *rows).expect("rows").len(), 5);
        assert_eq!(pulls.get(), 8);

        let source = Scripted::new(f2(&[]));
        let pulls = Rc::clone(&source.pulls);
        let mut rows = combined_filter(
            Box::new(source),
            false,
            0,
            0,
            Some(RowOrder::new(vec![false], NO_STORE)),
            &Settings::IMAGE,
            NO_STORE,
        );
        assert!(rows.next_row().expect("no row").is_none());
        assert_eq!(pulls.get(), 0);
    }

    /// An exception from the source ends the rows after the same rows.
    #[test]
    fn a_source_exception_passes_through() {
        let error = QueryError::new("java.lang.IllegalStateException", "boom").while_iterating();
        let rows = f2(&[]).into_iter().take(2).collect();
        let mut filtered = combined_filter(
            Box::new(Scripted::failing(rows, error.clone())),
            true,
            i64::MAX,
            0,
            None,
            &Settings::IMAGE,
            NO_STORE,
        );
        assert!(filtered.next_row().expect("a row").is_some());
        assert!(filtered.next_row().expect("a row").is_some());
        assert_eq!(filtered.next_row(), Err(error));
    }

    /// `count` distinct rows, generated as they are pulled.
    struct Generated {
        next: usize,
        count: usize,
        columns: Rc<RowColumns>,
    }

    impl RowStream for Generated {
        fn next_row(&mut self) -> Result<Option<ResultRow>, QueryError> {
            if self.next == self.count {
                return Ok(None);
            }
            self.next += 1;
            Ok(Some(row(
                &self.columns,
                &format!("/g{}", self.next),
                vec![],
                vec![None],
            )))
        }
    }

    /// QL §13.1: the distinct set fails on its 500 001st row, after
    /// returning 500 000; the sort fails before returning any.
    #[test]
    fn the_memory_limit_fires_at_oaks_count() {
        let message = "The query read more than 500000 nodes in memory. \
                       To avoid running out of memory, processing was stopped.";
        let generated = |count| Generated {
            next: 0,
            count,
            columns: columns(&[]),
        };
        let mut distinct = combined_filter(
            Box::new(generated(500_001)),
            true,
            i64::MAX,
            0,
            None,
            &Settings::IMAGE,
            NO_STORE,
        );
        let mut returned = 0;
        let error = loop {
            match distinct.next_row() {
                Ok(Some(_)) => returned += 1,
                Ok(None) => panic!("no error after {returned} rows"),
                Err(error) => break error,
            }
        };
        assert_eq!(returned, 500_000);
        assert_eq!(error.java_class, "java.lang.UnsupportedOperationException");
        assert_eq!(error.message, message);
        assert_eq!(error.phase, ErrorPhase::WhileIterating);

        let mut sorted = combined_filter(
            Box::new(generated(500_001)),
            false,
            i64::MAX,
            0,
            Some(RowOrder::new(vec![false], NO_STORE)),
            &Settings::IMAGE,
            NO_STORE,
        );
        let error = sorted.next_row().expect_err("the sort fails at once");
        assert_eq!(error.message, message);

        let mut under = combined_filter(
            Box::new(generated(500_000)),
            true,
            i64::MAX,
            0,
            None,
            &Settings::IMAGE,
            NO_STORE,
        );
        assert_eq!(drain(&mut *under).expect("rows").len(), 500_000);
    }

    /// A union's sides run with the saturated `limit + offset`; distinct
    /// skips `jcr:score` and `rep:facet(…)` columns only.
    #[test]
    fn side_limits_saturate_and_distinct_columns() {
        assert_eq!(side_limit(None, None), i64::MAX);
        assert_eq!(side_limit(Some(5), Some(3)), 8);
        assert_eq!(side_limit(Some(i64::MAX), Some(3)), i64::MAX);
        assert!(distinct_column("kind"));
        assert!(!distinct_column("jcr:score"));
        assert!(!distinct_column("rep:facet(tags)"));
        assert!(distinct_column("rep:facet"));
    }
}
