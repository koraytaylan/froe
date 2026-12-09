//! The iteration order of a `java.util.HashMap` (JDK 21), where `PDFBox`
//! iterates one and the order shows in a result: the sum of a CID font's
//! widths, the tables `TTFParser` reads, a TrueType built-in encoding.
//!
//! The simulation follows `putVal` and `resize`: buckets by the spread hash
//! (`h ^ h >>> 16`) masked to the capacity, appends at a bin's tail,
//! doubling past the 0.75 load factor with order-preserving splits, and the
//! resize `treeifyBin` does instead of treeifying a small table. A bin that
//! would become a red-black tree (nine entries, capacity 64 or more)
//! reorders its entries; the simulation reports that as unsupported.

use crate::tika::pdf::cos::{PdfError, PdfResult};

/// The capacity of `new HashMap()` on its first insertion.
const DEFAULT_CAPACITY: usize = 16;
/// `TREEIFY_THRESHOLD`.
const TREEIFY_THRESHOLD: usize = 8;
/// `MIN_TREEIFY_CAPACITY`.
const MIN_TREEIFY_CAPACITY: usize = 64;

/// `Integer.hashCode`.
pub(crate) fn integer_hash(value: i32) -> i32 {
    value
}

/// `String.hashCode` over UTF-16 code units.
pub(crate) fn string_hash(value: &str) -> i32 {
    value.encode_utf16().fold(0_i32, |hash, unit| {
        hash.wrapping_mul(31).wrapping_add(i32::from(unit))
    })
}

/// `HashMap.tableSizeFor`: the power of two at or above `capacity`.
fn table_size_for(capacity: usize) -> usize {
    capacity.max(1).next_power_of_two()
}

/// A `HashMap`'s keys, kept in the bins `HashMap` would keep them in.
#[derive(Clone, Debug)]
pub(crate) struct JavaHashOrder<K> {
    /// The bins; each holds (spread hash, key) in bin order.
    bins: Vec<Vec<(u32, K)>>,
    /// The number of entries.
    size: usize,
    /// The capacity the first insertion allocates.
    initial_capacity: usize,
}

impl<K: PartialEq> JavaHashOrder<K> {
    /// `new HashMap()`.
    pub(crate) fn new() -> Self {
        Self::with_capacity(DEFAULT_CAPACITY)
    }

    /// `new HashMap(initialCapacity)`.
    pub(crate) fn with_capacity(initial_capacity: usize) -> Self {
        Self {
            bins: Vec::new(),
            size: 0,
            initial_capacity: table_size_for(initial_capacity),
        }
    }

    /// `put`: a new key goes to its bin's tail; an existing key keeps its
    /// place (the value is the caller's to replace).
    pub(crate) fn put(&mut self, key: K, hash: i32) -> PdfResult<()> {
        if self.bins.is_empty() {
            self.bins = (0..self.initial_capacity).map(|_| Vec::new()).collect();
        }
        let spread = (hash ^ ((hash as u32) >> 16) as i32) as u32;
        let index = spread as usize & (self.bins.len() - 1);
        if self.bins[index]
            .iter()
            .any(|(_, existing)| *existing == key)
        {
            return Ok(());
        }
        let bin_count = self.bins[index].len();
        self.bins[index].push((spread, key));
        if bin_count >= TREEIFY_THRESHOLD {
            if self.bins.len() < MIN_TREEIFY_CAPACITY {
                self.resize();
            } else {
                return Err(PdfError::Unsupported(
                    "a java.util.HashMap bin that becomes a tree".to_owned(),
                ));
            }
        }
        self.size += 1;
        if self.size > self.bins.len() * 3 / 4 {
            self.resize();
        }
        Ok(())
    }

    /// `resize`: doubles the table, splitting each bin in order.
    fn resize(&mut self) {
        let capacity = self.bins.len() * 2;
        let mut bins: Vec<Vec<(u32, K)>> = (0..capacity).map(|_| Vec::new()).collect();
        for bin in std::mem::take(&mut self.bins) {
            for (spread, key) in bin {
                bins[spread as usize & (capacity - 1)].push((spread, key));
            }
        }
        self.bins = bins;
    }

    /// The keys in iteration order.
    pub(crate) fn keys(&self) -> impl Iterator<Item = &K> {
        self.bins.iter().flatten().map(|(_, key)| key)
    }
}

#[cfg(test)]
mod tests {
    use super::{JavaHashOrder, integer_hash, string_hash};

    #[test]
    fn small_integers_iterate_ascending_and_wrap_by_capacity() {
        let mut order = JavaHashOrder::new();
        for key in [20, 3, 16, 1] {
            order.put(key, integer_hash(key)).unwrap();
        }
        // Capacity 16: 16 → bin 0, 1, 3, 20 → bin 4.
        assert_eq!(
            order.keys().copied().collect::<Vec<_>>(),
            vec![16, 1, 3, 20]
        );
    }

    #[test]
    fn resizing_keeps_bin_order() {
        let mut order = JavaHashOrder::new();
        for key in (0..13).rev() {
            order.put(key * 16, integer_hash(key * 16)).unwrap();
        }
        // 13 entries exceed 12: the table doubles to 32 and every key is in
        // bin 0 or 16, each bin keeping insertion order.
        let keys: Vec<i32> = order.keys().copied().collect();
        assert_eq!(keys[0], 192);
        assert_eq!(keys.len(), 13);
    }

    #[test]
    fn string_hash_matches_java() {
        assert_eq!(string_hash("head"), 3_198_432);
        assert_eq!(string_hash("cmap"), 3_057_177);
    }
}
