//! The iteration order of a `java.util.HashMap<String, V>` built with the
//! default capacity and load factor by a run of `put`s, as JDK 21 keeps it.

/// `HashMap.TREEIFY_THRESHOLD`.
const TREEIFY_THRESHOLD: usize = 8;
/// `HashMap.MIN_TREEIFY_CAPACITY`.
const MIN_TREEIFY_CAPACITY: usize = 64;

/// The buckets of a `HashMap`, each holding indices of the entries in the
/// caller's own list, in chain order.
#[derive(Debug, Default)]
pub(crate) struct HashMapOrder {
    table: Vec<Vec<(i32, usize)>>,
    size: usize,
    /// A bin turned into a tree, whose order froe does not model.
    treeified: bool,
}

impl HashMapOrder {
    /// `put(key, …)` of the entry the caller keeps at `index`; answers the
    /// index of the entry with an equal key it replaces, if any.
    /// `equal(other)` compares `key` with the caller's entry `other`.
    pub(crate) fn put(
        &mut self,
        key: &[u16],
        index: usize,
        equal: impl Fn(usize) -> bool,
    ) -> Option<usize> {
        let hash = spread(string_hash(key));
        if self.table.is_empty() {
            self.table = vec![Vec::new(); 16];
        }
        let bucket = bucket_of(hash, self.table.len());
        if let Some(&(_, found)) = self.table[bucket]
            .iter()
            .find(|&&(entry_hash, other)| entry_hash == hash && equal(other))
        {
            return Some(found);
        }
        let chain_before = self.table[bucket].len();
        self.table[bucket].push((hash, index));
        if chain_before >= TREEIFY_THRESHOLD {
            if self.table.len() < MIN_TREEIFY_CAPACITY {
                self.resize();
            } else {
                self.treeified = true;
            }
        }
        self.size += 1;
        if self.size > self.table.len() * 3 / 4 {
            self.resize();
        }
        None
    }

    /// The caller's entry indices in iteration order; `None` once a bin
    /// became a tree.
    pub(crate) fn order(&self) -> Option<Vec<usize>> {
        if self.treeified {
            return None;
        }
        Some(
            self.table
                .iter()
                .flatten()
                .map(|&(_, index)| index)
                .collect(),
        )
    }

    /// `resize`: doubles the table, splitting each chain in order.
    fn resize(&mut self) {
        let capacity = self.table.len() * 2;
        let mut table = vec![Vec::new(); capacity];
        for chain in self.table.drain(..) {
            for entry in chain {
                table[bucket_of(entry.0, capacity)].push(entry);
            }
        }
        self.table = table;
    }
}

/// `String.hashCode` over UTF-16 units.
fn string_hash(key: &[u16]) -> i32 {
    key.iter().fold(0i32, |hash, &unit| {
        hash.wrapping_mul(31).wrapping_add(i32::from(unit))
    })
}

/// `HashMap.hash`.
fn spread(hash: i32) -> i32 {
    hash ^ ((hash as u32) >> 16) as i32
}

/// The bucket of `hash` in a table of `capacity` (a power of two).
fn bucket_of(hash: i32, capacity: usize) -> usize {
    (hash as u32 as usize) & (capacity - 1)
}

#[cfg(test)]
mod tests {
    use super::HashMapOrder;

    #[test]
    fn keys_iterate_in_bucket_order() {
        let keys = ["width", "height", "duration", "framerate", "a", "b"];
        let units: Vec<Vec<u16>> = keys
            .iter()
            .map(|key| key.encode_utf16().collect())
            .collect();
        let mut map = HashMapOrder::default();
        for (index, key) in units.iter().enumerate() {
            assert_eq!(map.put(key, index, |other| units[other] == *key), None);
        }
        // What `new HashMap<>()` with these keys iterates as in the image's
        // JDK 21.
        let order: Vec<&str> = map
            .order()
            .unwrap()
            .iter()
            .map(|&index| keys[index])
            .collect();
        assert_eq!(
            order,
            ["duration", "a", "b", "framerate", "width", "height"]
        );
    }

    #[test]
    fn resizes_keep_java_order() {
        let keys: Vec<String> = (0..40).map(|i| format!("k{}", i * 7919 % 1000)).collect();
        let units: Vec<Vec<u16>> = keys
            .iter()
            .map(|key| key.encode_utf16().collect())
            .collect();
        let mut map = HashMapOrder::default();
        for (index, key) in units.iter().enumerate() {
            map.put(key, index, |other| units[other] == *key);
        }
        let order: Vec<&str> = map
            .order()
            .unwrap()
            .iter()
            .map(|&index| keys[index].as_str())
            .collect();
        let java = "k947, k408, k704, k190, k56, k380, k165, k461, k785, k246, k542, k489, k841, \
                    k866, k327, k623, k109, k922, k838, k0, k84, k919, k3, k271, k28, k570, k352, \
                    k299, k651, k595, k433, k894, k732, k676, k137, k514, k975, k813, k757, k218";
        assert_eq!(order.join(", "), java);
    }
}
