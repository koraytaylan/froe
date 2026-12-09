//! `java.util.Set.copyOf` over a `HashSet<String>`, iterating as JDK 21's
//! `ImmutableCollections` does.
//!
//! `Set.copyOf(coll)` is `Set.of(new HashSet<>(coll).toArray())` (an empty
//! collection gives `Set.of()`): the elements in the iteration order of a
//! fresh `HashSet` presized by `HashMap.newHashMap(max(size, 12))`, handed
//! to `Set12` (one or two elements) or `SetN` (three or more). Their
//! iteration order is **salted per JVM**: `ImmutableCollections`'s static
//! initializer draws `SALT32L` from `System.nanoTime()`, and `REVERSE` is
//! its lowest bit being zero.
//!
//! * `Set12(e0, e1)` iterates `e1, e0` when `REVERSE`, else `e0, e1`.
//! * `SetN` stores its elements in a table twice their number, each at
//!   `floorMod(hashCode, length)` with linear probing, in array order; its
//!   iterator starts at `(SALT32L * length) >>> 32` and steps up when
//!   `REVERSE` (wrapping to 0), down otherwise, skipping empty slots.
//!
//! So an order Oak derives from such a set is not one order but one per
//! salt, every one of them an outcome Oak can produce. froe reproduces the
//! JVM whose `SALT32L` is **0** — `REVERSE` true, the iterator starting at
//! slot 0 — which is a run Oak can have like any other: the iteration is
//! slots 1, 2, …, length − 1, then 0.

use super::JavaHashSet;
use crate::hashing::utf16_string_hash;

/// `ImmutableCollections.EXPAND_FACTOR`.
const EXPAND_FACTOR: usize = 2;

/// `Set.copyOf(source)` for a `HashSet<String>` `source`, in the iteration
/// order of the immutable set the salt-0 JVM builds.
#[must_use]
pub(crate) fn copy_of(source: &JavaHashSet) -> Vec<String> {
    if source.len() == 0 {
        return Vec::new();
    }
    // `new HashSet<>(c)`: `HashMap.newHashMap(Math.max(c.size(), 12))`,
    // whose capacity is `(int) Math.ceil(n / 0.75)`.
    let expected = source.len().max(12);
    let capacity = expected.saturating_mul(4).div_ceil(3);
    let mut copy = JavaHashSet::with_initial_capacity(capacity);
    for key in source.iter() {
        copy.insert(key.to_owned());
    }
    set_of(copy.iter().map(str::to_owned).collect())
}

/// `Set.of(elements)`, distinct elements, iterated with `SALT32L == 0`.
fn set_of(mut elements: Vec<String>) -> Vec<String> {
    match elements.len() {
        0 | 1 => elements,
        2 => {
            // `REVERSE`: `e1` first.
            elements.swap(0, 1);
            elements
        }
        count => {
            let length = count * EXPAND_FACTOR;
            let mut table: Vec<Option<String>> = vec![None; length];
            for element in elements {
                let hash = i64::from(utf16_string_hash(&element));
                let mut slot = usize::try_from(hash.rem_euclid(length as i64)).unwrap_or(0);
                while table[slot].is_some() {
                    slot = (slot + 1) % length;
                }
                table[slot] = Some(element);
            }
            // Start at `(0 * length) >>> 32 == 0`, step up before reading.
            (1..length)
                .chain(std::iter::once(0))
                .filter_map(|slot| table[slot].take())
                .collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash_set(keys: &[&str]) -> JavaHashSet {
        let mut set = JavaHashSet::new();
        for key in keys {
            set.insert((*key).to_owned());
        }
        set
    }

    #[test]
    fn one_and_two_elements() {
        assert_eq!(copy_of(&hash_set(&[])), Vec::<String>::new());
        assert_eq!(copy_of(&hash_set(&["a"])), vec!["a"]);
        // HashSet order is a, b (hashes 97, 98); REVERSE yields b, a.
        assert_eq!(copy_of(&hash_set(&["b", "a"])), vec!["b", "a"]);
    }

    #[test]
    fn three_elements_follow_the_probe_table() {
        // Hashes 97, 98, 99 in a table of six land in slots 1, 2, 3; the
        // walk from slot 1 upward reads them in that order.
        assert_eq!(copy_of(&hash_set(&["c", "a", "b"])), vec!["a", "b", "c"]);
        // "f" (102) lands in slot 0 of six and is read last.
        assert_eq!(copy_of(&hash_set(&["f", "a", "b"])), vec!["a", "b", "f"]);
        // 96 % 6 == 0: "`" is last too.
        assert_eq!(copy_of(&hash_set(&["`", "a", "b"])), vec!["a", "b", "`"]);
    }
}
