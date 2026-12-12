//! Distinct rows: `ResultRowImpl.hashCode`/`equals` and
//! `FilterIterators.DistinctIterator` (QE §7.1 step 1, §7.4; QL §12.1).
//!
//! The iterator keeps a `java.util.HashSet` of the rows it returned and
//! returns a row only when `add` accepts it. `HashSet.add` treats a row as
//! present only when an earlier row has the **same `hashCode`** and is
//! `equals` to it, so rows whose values are equal by `compareTo` but hash
//! apart (DATEs in different zones, DECIMALs of different scales) are both
//! kept, as the image does (task 1318, `compare_equal_values`). froe keeps
//! the rows by hash and compares `equals` only within one hash, in the
//! order they were added, the new row the receiver — a bucket's list
//! order. A bucket the JDK turns into a tree asks only rows of the same
//! hash too, but in an order that changes from run to run for a class that
//! is not `Comparable`, as `ResultRowImpl` is not; insertion order is one
//! of those orders (probed: `java_hash/tree_bin_equals_tests.rs`), so
//! froe's is an Oak outcome even when an `equals` throws (a short stored
//! DATE). The set's own iteration order is never observed.

use std::collections::HashMap;

use super::{ResultRow, RowStream, Rows, check_memory_limit, value_error};
use crate::hashing::utf16_string_hash;
use crate::query::QueryError;
use crate::query::model::values::compare::{equal, hash_code};
use crate::query::model::values::conversion::BinaryContent;

/// `ResultRowImpl.hashCode()`: `31 × (31 + Arrays.hashCode(paths)) +
/// hashCodeOfValues()`, where `hashCodeOfValues` folds `31 × h + v` from
/// 1 over the distinct columns (`v` the value's `hashCode`, 0 for null),
/// in Java's wrapping `int` arithmetic.
pub(crate) fn row_hash(row: &ResultRow, binaries: &dyn BinaryContent) -> Result<i32, QueryError> {
    let paths = row.paths.iter().fold(1i32, |hash, path| {
        hash.wrapping_mul(31)
            .wrapping_add(path.as_deref().map_or(0, utf16_string_hash))
    });
    let mut values = 1i32;
    for (index, value) in row.values.iter().enumerate() {
        if compared(row, index) {
            let hash = match value {
                Some(value) => hash_code(value, binaries).map_err(value_error)?,
                None => 0,
            };
            values = values.wrapping_mul(31).wrapping_add(hash);
        }
    }
    Ok(31i32
        .wrapping_add(paths)
        .wrapping_mul(31)
        .wrapping_add(values))
}

/// `first.equals(second)`: equal path arrays, equal `distinctValues`
/// flags, and every distinct column equal (`null` only to `null`, values
/// by `PropertyStateValue.equals`, i.e. `compareTo == 0`).
///
/// Rows with equal flags have as many values (one query's columns); a
/// shorter `second` would make Java index out of bounds, and is unequal
/// here.
pub(crate) fn rows_equal(
    first: &ResultRow,
    second: &ResultRow,
    binaries: &dyn BinaryContent,
) -> Result<bool, QueryError> {
    if first.paths != second.paths || first.distinct_values != second.distinct_values {
        return Ok(false);
    }
    for (index, value) in first.values.iter().enumerate() {
        if !compared(first, index) {
            continue;
        }
        let Some(other) = second.values.get(index) else {
            return Ok(false);
        };
        let same = match (value, other) {
            (None, None) => true,
            (Some(value), Some(other)) => equal(value, other, binaries).map_err(value_error)?,
            _ => false,
        };
        if !same {
            return Ok(false);
        }
    }
    Ok(true)
}

/// `distinctValues == null || distinctValues[index]`.
fn compared(row: &ResultRow, index: usize) -> bool {
    row.distinct_values
        .as_ref()
        .is_none_or(|flags| flags.get(index).copied().unwrap_or(false))
}

/// `FilterIterators.DistinctIterator`: pulls until a row the set accepts,
/// then checks the memory limit against the set's size (QL §13.1).
pub(crate) struct DistinctRows<'a> {
    /// The source.
    source: Rows<'a>,
    /// The rows returned, by `hashCode`, in the order added.
    set: HashMap<i32, Vec<ResultRow>>,
    /// `distinctSet.size()`.
    size: u64,
    /// `settings.getLimitInMemory()`.
    limit_in_memory: u64,
    /// The stored binaries a value's hash or comparison reads.
    binaries: &'a dyn BinaryContent,
    /// `end`: the source is exhausted.
    end: bool,
}

impl<'a> DistinctRows<'a> {
    /// The distinct rows of `source`.
    #[must_use]
    pub(crate) fn new(
        source: Rows<'a>,
        limit_in_memory: u64,
        binaries: &'a dyn BinaryContent,
    ) -> Self {
        Self {
            source,
            set: HashMap::new(),
            size: 0,
            limit_in_memory,
            binaries,
            end: false,
        }
    }

    /// `distinctSet.add(row)`: `hash(key)` once, then `key.equals(k)`
    /// against each earlier row of that hash.
    fn add(&mut self, row: &ResultRow) -> Result<bool, QueryError> {
        let hash = row_hash(row, self.binaries)?;
        let bucket = self.set.entry(hash).or_default();
        for earlier in bucket.iter() {
            if rows_equal(row, earlier, self.binaries)? {
                return Ok(false);
            }
        }
        bucket.push(row.clone());
        Ok(true)
    }
}

impl RowStream for DistinctRows<'_> {
    fn next_row(&mut self) -> Result<Option<ResultRow>, QueryError> {
        if self.end {
            return Ok(None);
        }
        while let Some(row) = self.source.next_row()? {
            if self.add(&row)? {
                self.size += 1;
                check_memory_limit(self.size, self.limit_in_memory)?;
                return Ok(Some(row));
            }
        }
        self.end = true;
        Ok(None)
    }
}
