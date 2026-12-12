//! The key types froe stores in Java hash collections, with the
//! `hashCode` and `compareTo` their Java classes document (spec §2).
//!
//! Spec: docs/clean-room/spec-java-hash-collections.md §2.
//! References: Javadoc of `String#hashCode`, `String#compareTo`,
//! `Long#hashCode`, `Integer#hashCode`.
//! Written clean-room; no JDK or prior-port source consulted.

use std::borrow::Borrow;
use std::cmp::Ordering;

/// A key as Java hashes and orders it.
pub(crate) trait JavaKey: Eq {
    /// `hashCode()`.
    fn hash_code(&self) -> i32;
    /// `compareTo(other)`.
    fn compare_to(&self, other: &Self) -> Ordering;
}

/// A key a collection stores, looked up and iterated through its
/// [`JavaKey`] view (`String` through `str`).
pub(crate) trait StoredKey: Borrow<Self::View> {
    /// What lookups take and iteration yields.
    type View: JavaKey + ?Sized;

    /// The key's view.
    fn view(&self) -> &Self::View {
        self.borrow()
    }
}

/// A tree name: `String.hashCode` / `compareTo` over the UTF-16 units of
/// the Java string it stands for, Java-only names included
/// ([`crate::java_name`]).
impl JavaKey for str {
    fn hash_code(&self) -> i32 {
        crate::hashing::java_name_hash(self)
    }

    fn compare_to(&self, other: &Self) -> Ordering {
        crate::hashing::compare_utf16_strings(self, other)
    }
}

/// A key as a Java hash collection sees it: `hashCode`, `equals`, and
/// `compareTo` when its class is `Comparable` to itself (spec §2, §4).
///
/// Every [`JavaKey`] is one; other keys (Oak's constraints, static
/// operands, property values) implement it themselves.
pub(crate) trait JavaHashed {
    /// `hashCode()`.
    fn java_hash_code(&self) -> i32;
    /// `equals(other)`.
    fn java_equals(&self, other: &Self) -> bool;
    /// `compareTo(other)`, or `None` when the key's class is not
    /// `Comparable` to itself. A tree slot orders two keys of equal hash by
    /// it; without it (or when it returns `Equal` for unequal keys) the
    /// image's order is not specified (spec §4.6) and the collection
    /// reports it ([`super::GenericJavaHashMap::order_is_determined`]).
    fn java_compare_to(&self, _other: &Self) -> Option<Ordering> {
        None
    }
}

impl<T: JavaKey + ?Sized> JavaHashed for T {
    fn java_hash_code(&self) -> i32 {
        self.hash_code()
    }

    fn java_equals(&self, other: &Self) -> bool {
        self == other
    }

    fn java_compare_to(&self, other: &Self) -> Option<Ordering> {
        Some(self.compare_to(other))
    }
}

/// `String`: as [`str`].
impl JavaHashed for String {
    fn java_hash_code(&self) -> i32 {
        self.as_str().hash_code()
    }

    fn java_equals(&self, other: &Self) -> bool {
        self == other
    }

    fn java_compare_to(&self, other: &Self) -> Option<Ordering> {
        Some(self.as_str().compare_to(other))
    }
}

/// `String` as a Java string, which may hold an unpaired surrogate.
impl JavaHashed for crate::java_text::JavaText {
    fn java_hash_code(&self) -> i32 {
        self.hash_code()
    }

    fn java_equals(&self, other: &Self) -> bool {
        self == other
    }

    fn java_compare_to(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// What the `HashMap` model stores: a key and the [`JavaHashed`] view it is
/// looked up and ordered by. Every [`StoredKey`] is one; the generic
/// collections wrap their keys.
pub(crate) trait TableKey {
    /// What lookups take.
    type View: JavaHashed + ?Sized;

    /// The key's view.
    fn table_view(&self) -> &Self::View;
}

impl<K: StoredKey> TableKey for K {
    type View = K::View;

    fn table_view(&self) -> &K::View {
        self.view()
    }
}

impl StoredKey for String {
    type View = str;
}

impl StoredKey for &str {
    type View = str;
}

/// A Java string as raw UTF-16 units, lone surrogates allowed.
impl JavaKey for [u16] {
    fn hash_code(&self) -> i32 {
        self.iter().fold(0i32, |hash, unit| {
            hash.wrapping_mul(31).wrapping_add(i32::from(*unit))
        })
    }

    fn compare_to(&self, other: &Self) -> Ordering {
        self.cmp(other)
    }
}

impl StoredKey for Vec<u16> {
    type View = [u16];
}

/// `Long`: the value's two halves combined with exclusive or.
impl JavaKey for i64 {
    fn hash_code(&self) -> i32 {
        (*self ^ ((*self as u64) >> 32) as i64) as i32
    }

    fn compare_to(&self, other: &Self) -> Ordering {
        self.cmp(other)
    }
}

impl StoredKey for i64 {
    type View = Self;
}

/// `Integer`: the value.
impl JavaKey for i32 {
    fn hash_code(&self) -> i32 {
        *self
    }

    fn compare_to(&self, other: &Self) -> Ordering {
        self.cmp(other)
    }
}

impl StoredKey for i32 {
    type View = Self;
}

#[cfg(test)]
mod tests {
    use super::JavaKey;

    #[test]
    fn string_hashes_follow_the_javadoc_formula() {
        let hashes: Vec<i32> = ["", "a", "hello", "jcr:primaryType", "\u{1D54A}"]
            .into_iter()
            .map(str::hash_code)
            .collect();
        assert_eq!(hashes, [0, 97, 99_162_322, 1_317_115_067, 1_772_469]);
        assert_eq!("Aa".hash_code(), "BB".hash_code());
    }

    #[test]
    fn long_hashes_fold_the_halves() {
        let hashes: Vec<i32> = [-1i64, 1 << 32, 0xFFFF_FFFF, i64::MIN, (7 << 32) | 7]
            .iter()
            .map(JavaKey::hash_code)
            .collect();
        assert_eq!(hashes, [0, 1, -1, i32::MIN, 0]);
    }

    #[test]
    fn strings_compare_by_utf16_units() {
        assert!("\u{1D54A}".compare_to("\u{FF21}").is_lt());
        assert!("ab".compare_to("abc").is_lt());
    }
}
