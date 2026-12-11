---
id: build-selector-filters
title: Build Selector Filters
workstream: "0013"
kind: task
depends_on: [convert-and-compare-values]
gated: false
touches:
  - crates/froe/src/query/model/filter.rs
  - crates/froe/src/query/model/filter/restrict.rs
  - crates/froe/src/query/model/filter/text.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::model::filter'
status: done
merged_as: "ce86c2cf"
---
# Build Selector Filters

`FilterImpl` behaviour (QE §4.3): property restrictions in an `ArrayListValuedHashMap`, range intersection, `IN` lists, the path-restriction intersection table, the full-text constraint, `alwaysFalse`, the fake restrictions auxiliary columns add (QI §6.1), and the string forms indexes print.

**Steps:**

1. `restrict_property`, `restrict_property_as_list`, `restrict_path`, `restrict_fulltext_condition`, `set_always_false`, comparing through `values::compare`.
2. Auxiliary-column restrictions (QI §6.1).
3. `Display` for `Filter`, `PropertyRestriction`, `PathRestriction`.
4. Tests for every intersection and combination of QE §4.3.

- **Done when:** `cargo +stable test -p froe --lib query::model::filter` passes with every path-restriction intersection of QE §4.3 covered.
