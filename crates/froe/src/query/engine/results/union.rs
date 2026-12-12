//! Union execution: `UnionQueryImpl.getRows` (QE §7.5–§7.6, QL §12.4).
//!
//! Each side is a whole query pipeline already built by the caller, left
//! first, as `FacetMerger` calls `left.getRows()` and then
//! `right.getRows()` (each forcing its own sort, QE §3.3 step 5). The
//! sides ran with the union's `limit + offset` as their limit
//! ([`super::side_limit`]) and with the union's orderings. Then:
//!
//! 1. the facet merger ([`super::facet_merge`]);
//! 2. without `ORDER BY`, the left rows then the right rows
//!    (`IteratorUtils.chainedIterator`; `sortUnionQueryByScore` is off in
//!    the image, QE §1.3); with it, `IteratorUtils.mergeSorted` (below);
//! 3. `newCombinedFilter(it, !unionAll, limit, offset, null)`.
//!
//! # The merge
//!
//! `mergeSorted` keeps a `java.util.PriorityQueue` of peeking iterators.
//! Its constructor adds each side that `hasNext()`, left then right; the
//! second goes before the first only if its head is **strictly** smaller.
//! `next()` removes the root, takes its row, and when that side
//! `hasNext()` adds it back, again ahead of the other only when strictly
//! smaller. So on equal heads the side that did **not** supply the
//! previous row goes next, and at the start the left side does — the
//! rule observed in the image (task 1318, `union_ties`, QL §12.4). The
//! side's `hasNext()` runs inside `next()`, before the row is returned: an
//! exception it throws loses that row, as in Oak.

use std::cmp::Ordering;

use super::facet_merge::merge_facets;
use super::{ResultRow, RowOrder, RowStream, Rows, combined_filter};
use crate::query::QueryError;
use crate::query::model::settings::Settings;
use crate::query::model::values::conversion::BinaryContent;

/// One side of a union: its rows and the column names of its query
/// (`getColumns()`; for a union, its left side's).
pub(crate) struct UnionSide<'a> {
    /// `ColumnImpl.getColumnName()` of the side's columns, in order.
    pub(crate) column_names: Vec<crate::query::model::values::JavaText>,
    /// The side's rows (`getRows()`).
    pub(crate) rows: Rows<'a>,
}

/// The parameters of one `UnionQueryImpl`.
pub(crate) struct Union<'a> {
    /// `unionAll`: `UNION ALL` keeps duplicates.
    pub(crate) all: bool,
    /// The union's comparator; `None` without `ORDER BY`.
    pub(crate) order_by: Option<RowOrder<'a>>,
    /// `limit`; `None` when unset.
    pub(crate) limit: Option<i64>,
    /// `offset`; `None` when unset.
    pub(crate) offset: Option<i64>,
}

/// `UnionQueryImpl.getRows()` (not `EXPLAIN` or `MEASURE`): the rows of
/// `left` and `right` merged, distinct unless `UNION ALL`, then offset
/// and limit. The facet merger and the merge's constructor pull the
/// sides here, so this can already fail.
pub(crate) fn union_rows<'a>(
    union: Union<'a>,
    left: UnionSide<'a>,
    right: UnionSide<'a>,
    settings: &Settings,
    binaries: &'a dyn BinaryContent,
) -> Result<Rows<'a>, QueryError> {
    let (left_rows, right_rows) =
        merge_facets(&left.column_names, left.rows, right.rows, binaries)?;
    let merged: Rows<'a> = match union.order_by {
        None => Box::new(ChainedRows {
            sides: [Some(left_rows), Some(right_rows)],
        }),
        Some(order) => Box::new(MergedRows::new(left_rows, right_rows, order)?),
    };
    Ok(combined_filter(
        merged,
        !union.all,
        union.limit.unwrap_or(i64::MAX),
        union.offset.unwrap_or(0),
        None,
        settings,
        binaries,
    ))
}

/// `IteratorUtils.chainedIterator(left, right)`: each side to its end.
struct ChainedRows<'a> {
    /// The sides not yet exhausted.
    sides: [Option<Rows<'a>>; 2],
}

impl RowStream for ChainedRows<'_> {
    fn next_row(&mut self) -> Result<Option<ResultRow>, QueryError> {
        for side in &mut self.sides {
            if let Some(rows) = side {
                if let Some(row) = rows.next_row()? {
                    return Ok(Some(row));
                }
                *side = None;
            }
        }
        Ok(None)
    }
}

/// One side in the merge's queue, with its head.
struct Head<'a> {
    /// The side's remaining rows.
    rows: Rows<'a>,
    /// The row `peek()` shows.
    row: ResultRow,
}

/// `IteratorUtils.mergeSorted([left, right], orderBy)` (module docs).
struct MergedRows<'a> {
    /// The queue, root first: at most two sides.
    queue: Vec<Head<'a>>,
    /// The comparator.
    order: RowOrder<'a>,
}

impl<'a> MergedRows<'a> {
    /// The constructor: each side that has a row, left then right.
    fn new(left: Rows<'a>, right: Rows<'a>, order: RowOrder<'a>) -> Result<Self, QueryError> {
        let mut merged = Self {
            queue: Vec::with_capacity(2),
            order,
        };
        for mut rows in [left, right] {
            if let Some(row) = rows.next_row()? {
                merged.add(Head { rows, row })?;
            }
        }
        Ok(merged)
    }

    /// `queue.add(side)`: behind the other side unless strictly smaller.
    fn add(&mut self, head: Head<'a>) -> Result<(), QueryError> {
        let first = match self.queue.first() {
            Some(root) => self.order.compare(&head.row, &root.row)? == Ordering::Less,
            None => true,
        };
        if first {
            self.queue.insert(0, head);
        } else {
            self.queue.push(head);
        }
        Ok(())
    }
}

impl RowStream for MergedRows<'_> {
    fn next_row(&mut self) -> Result<Option<ResultRow>, QueryError> {
        if self.queue.is_empty() {
            return Ok(None);
        }
        let Head { mut rows, row } = self.queue.remove(0);
        if let Some(next) = rows.next_row()? {
            self.add(Head { rows, row: next })?;
        }
        Ok(Some(row))
    }
}

#[cfg(test)]
mod tests {
    //! QE §14 #38–#39, the tie rule observed in the image (QL §12.4,
    //! task 1318 `union_ties`) and equal values that hash apart (QE §7.4,
    //! task 1318 `compare_equal_values`).

    use std::rc::Rc;

    use super::super::RowColumns;
    use super::super::fixtures::{Scripted, columns, drain, long, longs, names, row, string};
    use super::*;
    use crate::query::model::values::conversion::NO_STORE;
    use crate::query::model::values::{JavaBigDecimal, PropertyType, PropertyValue, Value};

    /// A side of rows `(name, k)` at `/u/<name>`, ordered by `k`.
    fn side(columns: &Rc<RowColumns>, rows: &[(&str, i64)]) -> UnionSide<'static> {
        let rows = rows
            .iter()
            .map(|&(name, key)| {
                let key = Some(long(key));
                row(columns, &format!("/u/{name}"), vec![key.clone()], vec![key])
            })
            .collect();
        UnionSide {
            column_names: columns.names.clone(),
            rows: Box::new(Scripted::new(rows)),
        }
    }

    /// The union's parameters: ordered when `order` says which way.
    fn plan(
        union_all: bool,
        order: Option<bool>,
        limit: Option<i64>,
        offset: Option<i64>,
    ) -> Union<'static> {
        Union {
            all: union_all,
            order_by: order.map(|descending| RowOrder::new(vec![descending], NO_STORE)),
            limit,
            offset,
        }
    }

    /// The names of the rows of the union of `left` and `right`.
    fn run(
        union: Union<'static>,
        left: UnionSide<'static>,
        right: UnionSide<'static>,
    ) -> Vec<String> {
        let mut rows = union_rows(union, left, right, &Settings::IMAGE, NO_STORE).expect("union");
        names(&drain(&mut *rows).expect("rows"))
    }

    /// Task 1318 `union_ties`: `l` = a4 (k 0), a2, a3, a1 (k 1) and `r` =
    /// b2, b3, b1 (k 1), b4 (k 2), each side sorted by itself.
    #[test]
    fn equal_heads_alternate_from_the_left() {
        let columns = columns(&["k"]);
        let left = [("a2", 1), ("a3", 1), ("a1", 1)];
        let right = [("b2", 1), ("b3", 1), ("b1", 1)];
        assert_eq!(
            run(
                plan(false, Some(false), None, None),
                side(&columns, &left),
                side(&columns, &right)
            ),
            ["a2", "b2", "a3", "b3", "a1", "b1"]
        );
        let left = [("a4", 0), ("a2", 1), ("a3", 1), ("a1", 1)];
        let right = [("b2", 1), ("b3", 1), ("b1", 1), ("b4", 2)];
        assert_eq!(
            run(
                plan(false, Some(false), None, None),
                side(&columns, &left),
                side(&columns, &right)
            ),
            ["a4", "b2", "a2", "b3", "a3", "b1", "a1", "b4"]
        );
        let left = [("a2", 1), ("a3", 1), ("a1", 1), ("a4", 0)];
        let right = [("b4", 2), ("b2", 1), ("b3", 1), ("b1", 1)];
        assert_eq!(
            run(
                plan(false, Some(true), None, None),
                side(&columns, &left),
                side(&columns, &right)
            ),
            ["b4", "a2", "b2", "a3", "b3", "a1", "b1", "a4"]
        );
    }

    /// F2's rows `nNN` with `num` (`n05` `'5'`, `n07` none, `n09` `[1, 2]`,
    /// `n10` `[1]`) for `indexes`, in that order.
    fn f2_side(columns: &Rc<RowColumns>, indexes: &[i64]) -> UnionSide<'static> {
        let rows = indexes
            .iter()
            .map(|&index| {
                let num = match index {
                    5 => Some(string("5")),
                    7 => None,
                    9 => Some(longs(&[1, 2])),
                    10 => Some(longs(&[1])),
                    _ => Some(long(index)),
                };
                let path = format!("/content/qe/p/n{index:02}");
                row(columns, &path, vec![num.clone()], vec![num])
            })
            .collect();
        UnionSide {
            column_names: columns.names.clone(),
            rows: Box::new(Scripted::new(rows)),
        }
    }

    /// `n00`, `n01`, … for `indexes`.
    fn n(indexes: impl IntoIterator<Item = i64>) -> Vec<String> {
        indexes
            .into_iter()
            .map(|index| format!("n{index:02}"))
            .collect()
    }

    /// #38: `[kind] = 'x' UNION [num] = 3` (no `ORDER BY`): the left rows,
    /// then the right; a row both sides return comes once unless
    /// `UNION ALL`; offset and limit apply to the union's rows.
    #[test]
    fn explicit_union_concatenates() {
        let columns = columns(&["num"]);
        let evens: Vec<i64> = (0..30).step_by(2).collect();
        let union = |union: Union<'static>, right: &[i64]| {
            run(union, f2_side(&columns, &evens), f2_side(&columns, right))
        };
        let mut expected = n(evens.clone());
        expected.extend(n([3]));
        assert_eq!(union(plan(false, None, None, None), &[3]), expected);
        // `[kind] = 'x' UNION [num] = 2`: `n02` is on both sides.
        assert_eq!(union(plan(false, None, None, None), &[2]), n(evens.clone()));
        let mut all = n(evens.clone());
        all.extend(n([2]));
        assert_eq!(union(plan(true, None, None, None), &[2]), all);
        assert_eq!(
            union(plan(false, None, Some(3), Some(14)), &[3]),
            n([28, 3])
        );
    }

    /// #39: the same union `ORDER BY [num]`: each side sorted, then merged.
    /// `n00` ties `n00` (left first); `[1, 2]` sorts before `1` and `[1]`;
    /// then `n10` (`[1]`) ties the right side's `n01` and goes first, the
    /// right side having supplied the previous row (`n09`).
    #[test]
    fn ordered_union_merges() {
        let columns = columns(&["num"]);
        // `[kind] = 'x'` by `num`: n00, n10, n02, n04, …, n28.
        let mut left = vec![0, 10];
        left.extend((2..30).step_by(2).filter(|&index| index != 10));
        // `[num] <= 1` by `num`: n00, n09, n01.
        let right = [0, 9, 1];
        let mut expected = n([0, 0, 9, 10, 1, 2]);
        expected.extend(n((4..30).step_by(2).filter(|&index| index != 10)));
        assert_eq!(
            run(
                plan(true, Some(false), None, None),
                f2_side(&columns, &left),
                f2_side(&columns, &right)
            ),
            expected
        );
        expected.remove(1);
        assert_eq!(
            run(
                plan(false, Some(false), None, None),
                f2_side(&columns, &left),
                f2_side(&columns, &right)
            ),
            expected
        );
    }

    /// One node's single-column row with `value`.
    fn single(columns: &Rc<RowColumns>, value: PropertyValue) -> UnionSide<'static> {
        UnionSide {
            column_names: columns.names.clone(),
            rows: Box::new(Scripted::new(vec![row(
                columns,
                "/z",
                vec![Some(value)],
                vec![],
            )])),
        }
    }

    /// Task 1318 `compare_equal_values`: DATEs of one instant in two zones,
    /// and DECIMALs `1.0` and `1.00`, are equal by `compareTo` but hash
    /// apart, so the union keeps both rows; one value twice collapses.
    #[test]
    fn equal_values_that_hash_apart_are_both_kept() {
        let columns = columns(&["v"]);
        let date = |text: &str| PropertyValue::single(PropertyType::Date, Value::Date(text.into()));
        let decimal = |text: &str| {
            let value = JavaBigDecimal::parse(text).expect("a decimal");
            PropertyValue::single(PropertyType::Decimal, Value::Decimal(value))
        };
        let rows = |left: PropertyValue, right: PropertyValue| {
            run(
                plan(false, None, None, None),
                single(&columns, left),
                single(&columns, right),
            )
            .len()
        };
        let utc = "2020-01-01T00:00:00.000Z";
        assert_eq!(rows(date(utc), date("2020-01-01T01:00:00.000+01:00")), 2);
        assert_eq!(rows(decimal("1.0"), decimal("1.00")), 2);
        assert_eq!(rows(date(utc), date(utc)), 1);
    }

    /// The merge pulls a side again before returning its row: an exception
    /// there loses the row, as `mergeSorted`'s `next()` does.
    #[test]
    fn a_side_exception_inside_the_merge_loses_the_row() {
        let columns = columns(&["k"]);
        let error =
            QueryError::new("java.lang.UnsupportedOperationException", "read").while_iterating();
        let key = Some(long(0));
        let left = UnionSide {
            column_names: columns.names.clone(),
            rows: Box::new(Scripted::failing(
                vec![row(&columns, "/u/a", vec![key.clone()], vec![key])],
                error.clone(),
            )),
        };
        let right = side(&columns, &[("b", 1)]);
        let union = plan(true, Some(false), None, None);
        let mut rows = union_rows(union, left, right, &Settings::IMAGE, NO_STORE).expect("union");
        assert_eq!(rows.next_row(), Err(error));
    }
}
