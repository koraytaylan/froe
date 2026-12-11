---
id: convert-and-compare-values
title: Convert And Compare Values
workstream: "0013"
kind: task
depends_on: [define-the-query-model, settle-the-open-questions-against-oak]
gated: false
touches:
  - crates/froe/src/query/model/values.rs
  - crates/froe/src/query/model/values/conversion.rs
  - crates/froe/src/query/model/values/compare.rs
  - crates/froe/src/query/model/values/decimal.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::model::values'
status: done
merged_as: "25de06fb"
---
# Convert And Compare Values

Oak's `ValueConverter`, `Conversions` and `PropertyValue.compareTo`/`equals`/`hashCode` (QL §11.2–§11.3), Java `BigDecimal` for DECIMAL literals and `cast`, and the image JDK's exception texts as the open-questions task recorded them.

**Steps:**

1. `decimal.rs`: Java `BigDecimal` parse, `toString`, `negate`, `compareTo`, `equals`, `hashCode` — the subset QL §4.9 and §11 use.
2. `conversion.rs`: every conversion of QL §11.2 with Oak's refusals and the JDK texts; dates through `java::iso8601`, doubles through `java::floating`.
3. `compare.rs`: `compare` (type order, multi-value prefix rule, UTF-16 strings), `equals`, `JavaHashed` for `PropertyValue` (QE §7.2, §7.4).
4. Tests for every conversion pair and the QL §14 #8–#11, QE §14 #17–#19 shapes.

- **Done when:** `cargo +stable test -p froe --lib query::model::values` passes with every conversion pair of QL §11.2 covered.
