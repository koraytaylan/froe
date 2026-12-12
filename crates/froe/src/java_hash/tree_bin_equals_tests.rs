//! The order in which a `HashMap` tree bin calls `equals`, probed in the
//! image (`tests/fixtures/clean-room/q13-tree-bin-equals/`), and why froe
//! need not reproduce it (plan 0013, the `TimSort` follow-up).
//!
//! froe's tree slot ([`super::tree_slot`]) looks a key up through its
//! search tree, then scans the slot; the image walks its own tree. The
//! order of the `equals` calls differs, and so does the receiver: the
//! image calls `lookup.equals(stored)` (the `Objects.equals(key, k)` of
//! `HashMap.containsKey`'s Javadoc), froe `stored.java_equals(lookup)`.
//! Neither can show in a query, for these reasons, each pinned here or
//! cited:
//!
//! 1. **Only keys of the lookup's hash are asked** (`same-hash-only`), and
//!    every lookup is exhaustive (`found`; froe's `TreeSlot::find` falls
//!    back to a scan of the slot). The answer is therefore "some stored
//!    key of that hash that `equals` the lookup", whatever the order.
//! 2. **No `equals` of a `java_hash` key throws or has an effect.**
//!    [`super::JavaHashed::java_equals`] returns a plain `bool`. Oak's
//!    `equals` could throw only for a `PropertyStateValue` comparing a
//!    DATE text shorter than 23 units or an unreadable stored binary
//!    (`query/model/values/compare.rs`, `compare_as_date`, `zone`); the
//!    values that reach a hash collection are literals and bind values
//!    (`InImpl`'s `HashSet`, `simplify`'s `LinkedHashSet`s): a CAST DATE is
//!    `ISO8601.format` output (`conversion.rs`, `to_date`), a bound DATE
//!    passed `ISO8601.parse` (`froe-cli` `query.rs`, `bind_value`), whose
//!    fields are fixed-width (`java/iso8601.rs`, `parse_with_offset`), and
//!    a literal binary is in memory.
//! 3. **Where two stored keys could both equal the lookup, the collection
//!    is a set.** Every key type's `equals` is symmetric, so the receiver
//!    cannot matter; all but `PropertyValue` (through `StaticOperand`)
//!    are equivalence relations (string, text or structural equality), so
//!    at most one stored key matches. A DATE compared by text in one zone
//!    and by instant across zones is not transitive, but such values only
//!    key sets (`ast.rs` `Constraint::In`, `filter.rs`, `text.rs`
//!    `hash_sets_equal`, `normalise`), whose `add`/`contains` answer only
//!    whether *some* key matches.
//! 4. **The image has no fixed order to port**: for keys that are not
//!    `Comparable` in their own class — Oak's constraints, operands, and
//!    `PropertyStateValue`, which is `Comparable` only through its
//!    interface (`compare-to=false`: `compareTo` is never called) — the
//!    call sequence changes from run to run (`sequences=many`, the JVM's
//!    identity hashes). The one deterministic case, a class `Comparable` in
//!    itself (`String` in froe's queries), has a pure `equals`.
//!
//! The one query collection whose `equals` can throw, `DISTINCT`'s
//! `HashSet` of rows over stored values, is not a `java_hash` collection:
//! `query/engine/results/distinct.rs` asks the earlier rows of the new
//! row's hash in the order they were added, the new row the receiver. That
//! is a plain bin's order; in a tree bin `ResultRowImpl` (not `Comparable`)
//! has no fixed order (point 4), and asking in insertion order is one the
//! image takes (`insertion-order=seen`), so froe's is a real Oak outcome.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use crate::clean_room::{self, Outcome};

/// The probe's `key=value` fields of one scenario.
fn fields(identifier: &str) -> Vec<(String, String)> {
    let file = clean_room::load("q13-tree-bin-equals/tree-bin-equals.tsv");
    let case = file
        .cases
        .iter()
        .find(|case| case.identifier == identifier)
        .unwrap_or_else(|| panic!("no case {identifier}"));
    let Outcome::Returned { result } = &case.expected else {
        panic!("{identifier} threw");
    };
    result
        .split(';')
        .map(|field| {
            let (key, value) = field.split_once('=').expect("key=value");
            (key.to_owned(), value.to_owned())
        })
        .collect()
}

fn field<'a>(fields: &'a [(String, String)], key: &str) -> &'a str {
    &fields
        .iter()
        .find(|(name, _)| name == key)
        .unwrap_or_else(|| panic!("no field {key}"))
        .1
}

#[test]
fn tree_bins_ask_only_same_hash_keys_with_the_lookup_as_receiver() {
    for kind in ["plain", "interface", "direct"] {
        let fields = fields(&format!("tree-bin/{kind}"));
        assert_eq!(field(&fields, "same-hash-only"), "true", "{kind}");
        assert_eq!(field(&fields, "query-receiver"), "true", "{kind}");
        assert_eq!(field(&fields, "found"), "true", "{kind}");
    }
}

#[test]
fn tree_bin_order_is_fixed_only_for_classes_comparable_in_themselves() {
    for kind in ["plain", "interface"] {
        let fields = fields(&format!("tree-bin/{kind}"));
        assert_eq!(field(&fields, "compare-to"), "false", "{kind}");
        assert_eq!(field(&fields, "sequences"), "many", "{kind}");
        assert_eq!(field(&fields, "insertion-order"), "seen", "{kind}");
    }
    let direct = fields("tree-bin/direct");
    assert_eq!(field(&direct, "compare-to"), "true");
    assert_eq!(field(&direct, "sequences"), "1");
}
