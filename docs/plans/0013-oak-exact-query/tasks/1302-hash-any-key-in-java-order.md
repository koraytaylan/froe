---
id: hash-any-key-in-java-order
title: Hash Any Key In Java Order
workstream: "0013"
kind: task
depends_on: []
gated: false
touches:
  - crates/froe/src/java_hash.rs
  - crates/froe/src/java_hash/generic.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib java_hash'
status: done
merged_as: "f2ee207b"
---
# Hash Any Key In Java Order

QL §15 and QE §2.2 need Java `HashSet`/`HashMap`/`LinkedHashSet` iteration order over keys that are not strings — constraints hashed by `toString().hashCode()`, static operands and `PropertyValue`s by their own `hashCode` — and commons-collections' `ArrayListValuedHashMap`. Generalise `java_hash` without changing its `String` behaviour.

**Steps:**

1. Add `JavaHashed` (`java_hash_code() -> i32` and Java `equals`) implemented for `str`/`String` with `String.hashCode`.
2. Add `GenericJavaHashMap<K, V>` and `GenericJavaHashSet<K>` reproducing JDK 21 `HashMap` spread, resize, bucket and tree-bin order, sharing the existing table code.
3. Add `JavaLinkedHashSet<K>` and `JavaListValuedHashMap<K, V>` (`HashMap` of `ArrayList`).
4. Test: over `String` keys the generic map iterates as `JavaHashMap` on the existing vectors; colliding and treeified custom keys iterate in JDK order.

- **Done when:** `cargo +stable test -p froe --lib java_hash` passes with the generic map equal to `JavaHashMap` on every existing vector and the new collision cases.
