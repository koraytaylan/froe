//! In-memory ordering: `ResultRowImpl.getComparator(orderings)` and
//! `FilterIterators.SortIterator` (QE §7.1 step 2, §7.2; QL §12.3).
//!
//! # The sort
//!
//! Oak sorts with `Collections.sort`, the JDK's stable `TimSort`. For a
//! comparator that is a total preorder every stable sort gives the same
//! order, so froe merges stably (a bottom-up merge sort that never
//! panics, whatever the comparator answers). `PropertyStateValue.compareTo`
//! is a total preorder over the values a store holds; it can fail to be
//! one only for DATE texts that are not `ISO8601.format` output (a
//! comparison by text against one by instant), and it throws only for a
//! DATE text shorter than 23 characters or an unreadable stored binary.
//! In those cases the comparisons `TimSort` makes, and so the order or the
//! exception, can differ from froe's; Oak never stores such a DATE, and an
//! unreadable binary is a corrupt store. (Open question for 1375: a
//! clean-room `TimSort` would close it.)

use std::cmp::Ordering;

use super::{ResultRow, RowStream, Rows, check_memory_limit, value_error};
use crate::query::QueryError;
use crate::query::model::values::compare::compare;
use crate::query::model::values::conversion::BinaryContent;

/// `ResultRowImpl.getComparator(orderings)`: for each ordering in turn,
/// both values null are equal, a null sorts before a value, two values
/// compare by `PropertyStateValue.compareTo`; the first difference
/// decides, reversed for `DESC` (QE §7.2).
#[derive(Clone)]
pub(crate) struct RowOrder<'a> {
    /// `orderings[i].isDescending()`, in ordering order.
    descending: Vec<bool>,
    /// The stored binaries a BINARY comparison reads.
    binaries: &'a dyn BinaryContent,
}

impl<'a> RowOrder<'a> {
    /// The comparator of orderings whose `DESC` flags are `descending`.
    #[must_use]
    pub(crate) fn new(descending: Vec<bool>, binaries: &'a dyn BinaryContent) -> Self {
        Self {
            descending,
            binaries,
        }
    }

    /// `compare(o1, o2)` over the rows' `orderValues`.
    pub(crate) fn compare(
        &self,
        first: &ResultRow,
        second: &ResultRow,
    ) -> Result<Ordering, QueryError> {
        for (index, &descending) in self.descending.iter().enumerate() {
            let a = first.order_values.get(index).and_then(Option::as_ref);
            let b = second.order_values.get(index).and_then(Option::as_ref);
            let order = match (a, b) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Less,
                (Some(_), None) => Ordering::Greater,
                (Some(a), Some(b)) => compare(a, b, self.binaries).map_err(value_error)?,
            };
            if order != Ordering::Equal {
                return Ok(if descending { order.reverse() } else { order });
            }
        }
        Ok(Ordering::Equal)
    }

    /// `Collections.sort(list, orderBy)`: stable (module docs). The first
    /// comparison that throws ends the sort with its exception.
    pub(crate) fn sort(&self, rows: &mut Vec<ResultRow>) -> Result<(), QueryError> {
        let length = rows.len();
        if length < 2 {
            return Ok(());
        }
        let mut order: Vec<usize> = (0..length).collect();
        let mut merged: Vec<usize> = Vec::with_capacity(length);
        let mut width = 1;
        while width < length {
            merged.clear();
            let mut start = 0;
            while start < length {
                let middle = (start + width).min(length);
                let end = (start + 2 * width).min(length);
                let (mut left, mut right) = (start, middle);
                while left < middle && right < end {
                    // The right row goes first only when strictly smaller.
                    if self.compare(&rows[order[right]], &rows[order[left]])? == Ordering::Less {
                        merged.push(order[right]);
                        right += 1;
                    } else {
                        merged.push(order[left]);
                        left += 1;
                    }
                }
                merged.extend_from_slice(&order[left..middle]);
                merged.extend_from_slice(&order[right..end]);
                start = end;
            }
            std::mem::swap(&mut order, &mut merged);
            width *= 2;
        }
        let mut taken: Vec<Option<ResultRow>> = rows.drain(..).map(Some).collect();
        rows.extend(order.iter().filter_map(|&index| taken[index].take()));
        Ok(())
    }
}

/// `FilterIterators.SortIterator`: on the first `hasNext()`, reads every
/// row, checking the memory limit after each; whenever the list holds more
/// than `2 × max` rows it is sorted and cut to the first `max`; at the end
/// it is sorted and cut once more (QE §7.1).
pub(crate) struct SortRows<'a> {
    /// The source, until it is read.
    source: Rows<'a>,
    /// The comparator.
    order: RowOrder<'a>,
    /// `max`: `min(MAX_INT, offset) + min(MAX_INT, limit)`, at most
    /// `MAX_INT`.
    max: i64,
    /// `settings.getLimitInMemory()`.
    limit_in_memory: u64,
    /// The sorted rows not yet returned, reversed; `None` until read.
    sorted: Option<Vec<ResultRow>>,
}

impl<'a> SortRows<'a> {
    /// The sort of `source` by `order`, keeping `max` rows.
    #[must_use]
    pub(crate) fn new(
        source: Rows<'a>,
        order: RowOrder<'a>,
        max: i64,
        limit_in_memory: u64,
    ) -> Self {
        Self {
            source,
            order,
            max,
            limit_in_memory,
            sorted: None,
        }
    }

    /// `init()`.
    fn read(&mut self) -> Result<Vec<ResultRow>, QueryError> {
        let keep = usize::try_from(self.max).unwrap_or(usize::MAX);
        let mut list = Vec::new();
        while let Some(row) = self.source.next_row()? {
            list.push(row);
            check_memory_limit(list.len() as u64, self.limit_in_memory)?;
            // `list.size() > (long) max * 2`.
            if list.len() as u64 > (self.max as u64) * 2 {
                self.order.sort(&mut list)?;
                list.truncate(keep);
            }
        }
        self.order.sort(&mut list)?;
        list.truncate(keep);
        list.reverse();
        Ok(list)
    }
}

impl RowStream for SortRows<'_> {
    fn next_row(&mut self) -> Result<Option<ResultRow>, QueryError> {
        if self.sorted.is_none() {
            self.sorted = Some(self.read()?);
        }
        Ok(self.sorted.as_mut().and_then(Vec::pop))
    }
}
