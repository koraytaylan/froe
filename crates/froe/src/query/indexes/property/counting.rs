//! The counting both strategies' `count` does (QI §2.3.3, §2.4.2):
//! `ContentMirrorStoreStrategy.CountingNodeVisitor`,
//! `ApproximateCounter.getCountSync`, and the `getValue(Type.LONG)` reads
//! of `entryCount`, `keyCount` and the `:count_*` properties, each with the
//! exception Oak throws where the stored value does not convert.
//!
//! Everything here runs while the query is planned, so an exception is
//! raised before any row.

use std::collections::HashMap;

use crate::content::node::PropertyValues;
use crate::content::property::PropertyValue;
use crate::content::{NodeState, PropertyState};
use crate::query::QueryError;
use crate::segment::record::RecordIdentifier;

use super::{
    ILLEGAL_STATE_EXCEPTION, NULL_POINTER_EXCEPTION, NUMBER_FORMAT_EXCEPTION,
    STORE_UNREADABLE_RULE, stored, unreadable,
};

/// The refusal past the depth the image's stack answers.
const STACK_DEPTH_RULE: &str = "R-query-stack-depth";

/// `ApproximateCounter.COUNT_PROPERTY_PREFIX`.
const COUNT_PROPERTY_PREFIX: &str = ":count_";

/// `java.lang.ArithmeticException`.
const ARITHMETIC_EXCEPTION: &str = "java.lang.ArithmeticException";

/// The helpful `NullPointerException` text of `getValue(Type.LONG)` on a
/// `DATE` that `ISO8601.parse` rejects, observed in the pinned image
/// (task 1318, `oracle.rs` `property_conversions`; QI §2.3.3).
const UNPARSABLE_DATE: &str = "Cannot invoke \"java.util.Calendar.getTimeInMillis()\" because the \
     return value of \"org.apache.jackrabbit.oak.plugins.value.Conversions$5.toCalendar()\" is null";

/// `property.getValue(Type.LONG)` of a segment-store property (the
/// conversions of `SegmentPropertyState.getValue` and `Conversions`, as
/// froe's Lucene document maker reads them): a `LONG` as stored, the
/// `(long)` cast of a `DOUBLE`, `BigDecimal.longValue` of a `DECIMAL`,
/// the epoch milliseconds of a `DATE` (`NullPointerException` where
/// `ISO8601.parse` answers `null`), and `Long.parseLong` of every other
/// value's `readString` text (`NumberFormatException`,
/// `For input string: "…"`): an inline binary's bytes decoded as UTF-8
/// with replacement, and an external binary's `IllegalStateException`
/// ([`stored::stored_text`]). A multi-valued property, even of one value
/// or none, fails `Validate.checkState` with an `IllegalStateException`
/// that has no message. Each case was observed in the pinned image
/// (`tests/fixtures/query-exact/out/cases.tsv`, `counter/content/*`).
pub(crate) fn long_value(
    node: &NodeState<'_>,
    property: &PropertyState,
) -> Result<i64, QueryError> {
    let PropertyValues::Single(value) = &property.values else {
        return Err(QueryError::java(ILLEGAL_STATE_EXCEPTION, None));
    };
    match value {
        PropertyValue::Long(number) => Ok(*number),
        // Java's `(long)` cast saturates and maps NaN to 0, as `as` does.
        PropertyValue::Double(number) => Ok(*number as i64),
        PropertyValue::Decimal(text) => crate::java::big_decimal_long_value(text)
            .ok_or_else(|| QueryError::new(NUMBER_FORMAT_EXCEPTION, String::new())),
        PropertyValue::Date(text) => crate::java::parse_epoch_milliseconds(text)
            .ok_or_else(|| QueryError::new(NULL_POINTER_EXCEPTION, UNPARSABLE_DATE)),
        other => parse_long(&stored::stored_text(node, other)?),
    }
}

/// `Long.parseLong(text)`.
fn parse_long(text: &str) -> Result<i64, QueryError> {
    crate::java_number::parse_long_str(text, 10).map_err(|error| {
        QueryError::java(
            NUMBER_FORMAT_EXCEPTION,
            error
                .message_units()
                .map(crate::query::model::values::JavaText::from_units),
        )
    })
}

/// `ApproximateCounter.getCountSync(node)`: `-1` when the node carries no
/// `:count_*` property, else `max(added / 2, added - removed)` over their
/// `getValue(Type.LONG)` values in property order, in Java's wrapping
/// `long` arithmetic (`index-property-storage.md` §11). A node that does
/// not exist (`None`) has no properties.
///
/// Unlike [`crate::index::counter::approximate_count_sync`], which reads an
/// unconvertible value as 0, this throws where Oak's conversion throws.
pub(crate) fn count_sync(node: Option<&NodeState<'_>>) -> Result<i64, QueryError> {
    let Some(node) = node else {
        return Ok(-1);
    };
    let mut found = false;
    let mut added = 0i64;
    let mut removed = 0i64;
    for property in node.properties().map_err(|error| unreadable(&error))? {
        if !property.name.starts_with(COUNT_PROPERTY_PREFIX) {
            continue;
        }
        found = true;
        let value = long_value(node, &property)?;
        if value > 0 {
            added = added.wrapping_add(value);
        } else {
            removed = removed.wrapping_sub(value);
        }
    }
    Ok(if found {
        (added / 2).max(added.wrapping_sub(removed))
    } else {
        -1
    })
}

/// `NodeCounterEditor.COUNT_HASH_PROPERTY_NAME`.
const COUNT_HASH_PROPERTY_NAME: &str = ":cnt";

/// `NodeCounterEditor.COUNT_PROPERTY_NAME`, the old counter's.
const COUNT_PROPERTY_NAME: &str = ":count";

/// `ApproximateCounter.COUNT_RESOLUTION`.
const COUNT_RESOLUTION: i64 = 100;

/// `NodeCounter.getEstimatedNodeCount(root, path, true)`, the maximum
/// bound every query caller asks for: the property index's `ALL_CHILDREN`
/// scaling, the traversal cost and `QueryImpl.scaleEntryCount` (QE §5.6,
/// QI §2.7). The steps are `index-property-storage.md` §10's, which
/// [`crate::index::counter::estimated_node_count`] reports, but each count
/// is read as Oak reads it: `getCombinedCountIfAvailable` takes `:cnt` and
/// then `:count` through `getValue(Type.LONG)`, so a value that does not
/// convert throws ([`long_value`]) where the report reads it loosely
/// (`tests/fixtures/query-exact/out/cases.tsv`, `counter/*`).
///
/// `0` when the node at `path` does not exist; its own combined count
/// plus 100 when it has one; `-1` without a `counter` definition with a
/// data node; else the data nodes' counts for `path` summed in stored
/// order (Java's wrapping `long`): `2000` for a sum of `0`, the sum plus
/// 100 otherwise.
///
/// # Errors
///
/// What a count's `getValue(Type.LONG)` throws, at the first count Oak
/// reads, or a record that cannot be read.
pub(crate) fn estimated_node_count(root: &NodeState<'_>, path: &str) -> Result<i64, QueryError> {
    let Some(target) = descend(root, path)? else {
        return Ok(0);
    };
    if let Some(count) = combined_count(&target)? {
        return Ok(count.wrapping_add(COUNT_RESOLUTION));
    }
    let Some(counter) = descend(root, "/oak:index/counter")? else {
        return Ok(-1);
    };
    let data_nodes: Vec<NodeState<'_>> = counter
        .child_node_entries()
        .map_err(|error| unreadable(&error))?
        .into_iter()
        .filter(|(name, _)| is_data_node_name(name))
        .map(|(_, node)| node)
        .collect();
    if data_nodes.is_empty() {
        return Ok(-1);
    }
    let mut sum = 0i64;
    for data_node in &data_nodes {
        if let Some(node) = descend(data_node, path)?
            && let Some(count) = combined_count(&node)?
        {
            sum = sum.wrapping_add(count);
        }
    }
    Ok(if sum == 0 {
        COUNT_RESOLUTION * 20
    } else {
        sum.wrapping_add(COUNT_RESOLUTION)
    })
}

/// `NodeCounter.getCombinedCountIfAvailable`: `:cnt`, then `:count` added
/// to it, each through `getValue(Type.LONG)`; `None` (Oak's `null`) when
/// the node has neither.
fn combined_count(node: &NodeState<'_>) -> Result<Option<i64>, QueryError> {
    let mut found = false;
    let mut count = 0i64;
    for name in [COUNT_HASH_PROPERTY_NAME, COUNT_PROPERTY_NAME] {
        if let Some(property) = node.property(name).map_err(|error| unreadable(&error))? {
            found = true;
            count = count.wrapping_add(long_value(node, &property)?);
        }
    }
    Ok(found.then_some(count))
}

/// `NodeCounter.isDataNodeName`: `:index`, or a hidden name ending in
/// `-index` (a mount's data node).
fn is_data_node_name(name: &str) -> bool {
    name == super::INDEX_CONTENT_NODE_NAME || (name.starts_with(':') && name.ends_with("-index"))
}

/// `NodeCounter.child(n, PathUtils.elements(path))`: `getChildNode` for
/// each element, `None` once a node does not exist.
fn descend<'p>(node: &NodeState<'p>, path: &str) -> Result<Option<NodeState<'p>>, QueryError> {
    let mut current = *node;
    for element in path.split('/').filter(|element| !element.is_empty()) {
        match current
            .child_node(element)
            .map_err(|error| unreadable(&error))?
        {
            Some(child) => current = child,
            None => return Ok(None),
        }
    }
    Ok(Some(current))
}

/// `ContentMirrorStoreStrategy.CountingNodeVisitor(maxCount)`: counts the
/// nodes having a `match` property of any type, pre-order, children in
/// stored order, with **no** hidden-name check, until `maxCount` are
/// found (QI §2.3.3).
///
/// Oak recurses; this walks an explicit stack to the same order, and
/// refuses a node-record cycle only where Oak recurses forever
/// ([`CountingNodeVisitor::visit`]).
pub(crate) struct CountingNodeVisitor {
    max_count: i32,
    count: i32,
    depth_total: i64,
}

/// One node whose children the visitor is iterating.
struct Frame<'p> {
    children: std::vec::IntoIter<(String, NodeState<'p>)>,
    record: RecordIdentifier,
}

impl CountingNodeVisitor {
    /// `new CountingNodeVisitor(maxCount)`.
    pub(crate) fn new(max_count: i32) -> Self {
        Self {
            max_count,
            count: 0,
            depth_total: 0,
        }
    }

    /// `visit(state)`. A node that does not exist (`None`) has neither
    /// properties nor children.
    ///
    /// A node record met again below itself (a record cycle, which no
    /// store Oak writes has) is walked as Oak recurses into it: the lap
    /// from its first visit to its second repeats exactly from the second,
    /// so when that lap counted a `match`, Oak keeps counting until
    /// `maxCount` stops it, and so does this walk; when it counted none,
    /// Oak recurses until its stack overflows (`StackOverflowError`),
    /// refused as `R-query-stack-depth`.
    pub(crate) fn visit(&mut self, state: Option<&NodeState<'_>>) -> Result<(), QueryError> {
        let Some(state) = state else {
            return Ok(());
        };
        let mut stack: Vec<Frame<'_>> = Vec::new();
        let mut on_path: HashMap<RecordIdentifier, Vec<i32>> = HashMap::new();
        let before = self.count;
        if self.enter(state, 0)? {
            Self::push(&mut stack, &mut on_path, state, before)?;
        }
        while let Some(frame) = stack.last_mut() {
            if self.count >= self.max_count {
                break;
            }
            let Some((_, child)) = frame.children.next() else {
                let frame = stack.pop().expect("the last frame");
                if let Some(counts) = on_path.get_mut(&frame.record) {
                    counts.pop();
                }
                continue;
            };
            let depth = i32::try_from(stack.len()).unwrap_or(i32::MAX);
            let before = self.count;
            if self.enter(&child, depth)? {
                Self::push(&mut stack, &mut on_path, &child, before)?;
            }
        }
        Ok(())
    }

    /// The visit of one node before its children: count it when it has
    /// `match`, and answer whether `visit` descends (`count < maxCount`).
    fn enter(&mut self, state: &NodeState<'_>, depth: i32) -> Result<bool, QueryError> {
        if state
            .property("match")
            .map_err(|error| unreadable(&error))?
            .is_some()
        {
            self.count = self.count.wrapping_add(1);
            self.depth_total = self.depth_total.wrapping_add(i64::from(depth));
        }
        Ok(self.count < self.max_count)
    }

    /// Descends into `state`, entered when the count was `before`.
    fn push<'p>(
        stack: &mut Vec<Frame<'p>>,
        on_path: &mut HashMap<RecordIdentifier, Vec<i32>>,
        state: &NodeState<'p>,
        before: i32,
    ) -> Result<(), QueryError> {
        let record = state.record_identifier();
        let counts = on_path.entry(record).or_default();
        if counts.last() == Some(&before) {
            return Err(endless_cycle(record));
        }
        counts.push(before);
        let children = state
            .child_node_entries()
            .map_err(|error| unreadable(&error))?;
        stack.push(Frame {
            children: children.into_iter(),
            record,
        });
        Ok(())
    }

    /// `getCount()`.
    pub(crate) fn count(&self) -> i32 {
        self.count
    }

    /// `getEstimatedCount()`: the count below `maxCount`; at it,
    /// `max(count, (int) min((long) (count * Math.pow(1.1, averageDepth)),
    /// Integer.MAX_VALUE))` with `averageDepth = (double) (int) (depthTotal
    /// / count)`.
    pub(crate) fn estimated_count(&self) -> Result<i32, QueryError> {
        if self.count < self.max_count {
            return Ok(self.count);
        }
        if self.count == 0 {
            return Err(QueryError::new(ARITHMETIC_EXCEPTION, "/ by zero"));
        }
        let average_depth = (self.depth_total / i64::from(self.count)) as i32;
        let estimated_nodes = (f64::from(self.count) * math_pow_1_1(average_depth)?) as i64;
        let estimated_nodes = estimated_nodes.min(i64::from(i32::MAX));
        Ok(self.count.max(estimated_nodes as i32))
    }
}

/// The refusal of a record cycle whose every lap counts no `match`: Oak's
/// recursive `CountingNodeVisitor` overflows its stack.
fn endless_cycle(record: RecordIdentifier) -> QueryError {
    QueryError::refused(
        STACK_DEPTH_RULE,
        format!(
            "node record {record} lies in its own subtree below an index node and no node of \
             the cycle has match: the image's recursive count overflows its stack"
        ),
    )
}

/// The refusal of a node record that is its own ancestor.
pub(crate) fn cycle(record: crate::segment::record::RecordIdentifier) -> QueryError {
    QueryError::refused(
        STORE_UNREADABLE_RULE,
        format!(
            "node record {record} lies in its own subtree below an index node; the node records \
             form a cycle"
        ),
    )
}

/// `1.1` as a double: `0x1.199999999999ap0`, that is `N · 2^-51` with the
/// odd `N` below.
const ODD_MANTISSA_OF_1_1: u64 = 0x8_CCCC_CCCC_CCCD;

/// The exponents whose `Math.pow(1.1, k)` the image's JVM does not round
/// correctly, with the bits it gives (one unit in the last place off).
/// `tests/fixtures/clean-room/q13-math-pow/math-pow.tsv` holds the probe
/// of every `k` from 0 to 7500.
const MATH_POW_1_1_EXCEPTIONS: [(i32, u64); 3] = [
    (317, 0x42a8_0f95_501c_acbe),
    (630, 0x4558_b69f_8af3_358f),
    (5308, 0x6d8d_3762_bc3a_c5c6),
];

/// `Math.pow(1.1, k)` as the image's JVM (Temurin 21.0.10, `x86_64`)
/// computes it for an `int` `k`, bit for bit (QI §2.3.3, §8.1 #11).
///
/// Probing every `k` from 0 to 7500 shows the `HotSpot` intrinsic gives the
/// correctly rounded power except at three exponents, and infinity from
/// 7448 on. So this rounds the exact power to nearest-even and replaces
/// those three. A negative `k` — an average depth past `Integer.MAX_VALUE`
/// wrapped by Oak's `(int)` cast — cannot come from a store froe can walk,
/// and is refused.
pub(crate) fn math_pow_1_1(k: i32) -> Result<f64, QueryError> {
    let Ok(exponent) = u32::try_from(k) else {
        return Err(QueryError::refused(
            STORE_UNREADABLE_RULE,
            format!("an index's average entry depth wrapped to {k}"),
        ));
    };
    if let Some((_, bits)) = MATH_POW_1_1_EXCEPTIONS.iter().find(|(at, _)| *at == k) {
        return Ok(f64::from_bits(*bits));
    }
    let mut power = ExactPower::new();
    for _ in 0..exponent {
        power.multiply();
        if power.overflows() {
            return Ok(f64::INFINITY);
        }
    }
    Ok(power.rounded())
}

/// `N^k`, exactly, as little-endian 64-bit limbs; the power of 1.1 is
/// `N^k · 2^(-51k)`.
struct ExactPower {
    limbs: Vec<u64>,
    exponent: u32,
}

impl ExactPower {
    fn new() -> Self {
        Self {
            limbs: vec![1],
            exponent: 0,
        }
    }

    fn multiply(&mut self) {
        let mut carry = 0u128;
        for limb in &mut self.limbs {
            let product = u128::from(*limb) * u128::from(ODD_MANTISSA_OF_1_1) + carry;
            *limb = product as u64;
            carry = product >> 64;
        }
        if carry != 0 {
            self.limbs.push(carry as u64);
        }
        self.exponent += 1;
    }

    fn bit_length(&self) -> u64 {
        let top = *self.limbs.last().expect("at least one limb");
        (self.limbs.len() as u64 - 1) * 64 + u64::from(64 - top.leading_zeros())
    }

    fn bit(&self, index: u64) -> bool {
        (self.limbs[(index / 64) as usize] >> (index % 64)) & 1 == 1
    }

    fn any_below(&self, index: u64) -> bool {
        let whole = (index / 64) as usize;
        self.limbs[..whole].iter().any(|limb| *limb != 0)
            || (!index.is_multiple_of(64) && self.limbs[whole] & ((1u64 << (index % 64)) - 1) != 0)
    }

    /// The top 53 bits as an integer, shifted down by `shift`.
    fn shifted(&self, shift: u64) -> u64 {
        let mut value = 0u64;
        for offset in (0..53u64).rev() {
            let index = shift + offset;
            if index < self.bit_length() && self.bit(index) {
                value |= 1 << offset;
            }
        }
        value
    }

    /// The unbiased binary exponent of the power once rounded: the bit
    /// length less one, less `51k`, plus one when rounding carries.
    fn unbiased_exponent(&self) -> i64 {
        self.bit_length() as i64 - 1 - 51 * i64::from(self.exponent)
    }

    /// Whether the power is at least `2^1024`, past `Double.MAX_VALUE`
    /// whatever the rounding.
    fn overflows(&self) -> bool {
        self.unbiased_exponent() >= 1024
    }

    /// The power rounded to the nearest double, ties to even.
    fn rounded(&self) -> f64 {
        let length = self.bit_length();
        let mut exponent = self.unbiased_exponent();
        let mut mantissa = if length <= 53 {
            self.shifted(0) << (53 - length)
        } else {
            let shift = length - 53;
            let mut mantissa = self.shifted(shift);
            let round = self.bit(shift - 1);
            let sticky = self.any_below(shift - 1);
            if round && (sticky || mantissa & 1 == 1) {
                mantissa += 1;
            }
            mantissa
        };
        if mantissa == 1 << 53 {
            mantissa >>= 1;
            exponent += 1;
        }
        if exponent > 1023 {
            return f64::INFINITY;
        }
        // 1.1^k >= 1, so the exponent is never below zero.
        let biased = (exponent + 1023) as u64;
        f64::from_bits((biased << 52) | (mantissa & ((1 << 52) - 1)))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CountingNodeVisitor, ExactPower, MATH_POW_1_1_EXCEPTIONS, UNPARSABLE_DATE, count_sync,
        estimated_node_count, math_pow_1_1,
    };
    use crate::content::node::NodeState;
    use crate::content::property::PropertyType;
    use crate::query::indexes::property::test_support::{
        ImageOutcome, as_outcome, image_outcome, with_cyclic_index, with_cyclic_index_matching,
    };
    use crate::writer::content_edit::fixture::{self, Node};

    fn with_root(root: &Node, check: impl FnOnce(&NodeState<'_>)) {
        let mut writer = fixture::writer();
        let record = fixture::write(&mut writer, root);
        let store = writer.finish().expect("segments");
        check(&NodeState::new(&store, record));
    }

    /// Every `k` of the image probe, against the rounding plus exceptions.
    #[test]
    fn math_pow_matches_the_image_jvm_for_every_exponent() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/clean-room/q13-math-pow/math-pow.tsv"
        );
        let text = std::fs::read_to_string(path).expect("the probe output");
        let mut expected = Vec::new();
        for line in text.lines() {
            if line.starts_with('#') || line.starts_with("case_id") {
                continue;
            }
            let fields: Vec<&str> = line.split('\t').collect();
            let k: i32 = fields[1].parse().expect("an exponent");
            let bits = u64::from_str_radix(fields[2], 16).expect("hex bits");
            expected.push((k, bits));
        }
        assert_eq!(expected.len(), 7501);
        // One incremental power, so the walk is linear rather than cubic.
        let mut power = ExactPower::new();
        for (k, bits) in expected {
            assert_eq!(i64::from(k), i64::from(power.exponent));
            let computed =
                if let Some((_, bits)) = MATH_POW_1_1_EXCEPTIONS.iter().find(|(at, _)| *at == k) {
                    *bits
                } else if power.overflows() {
                    f64::INFINITY.to_bits()
                } else {
                    power.rounded().to_bits()
                };
            assert_eq!(computed, bits, "Math.pow(1.1, {k})");
            power.multiply();
        }
        assert_eq!(math_pow_1_1(0).expect("pow").to_bits(), 1.0f64.to_bits());
        assert_eq!(math_pow_1_1(1).expect("pow").to_bits(), 1.1f64.to_bits());
        assert_eq!(
            math_pow_1_1(317).expect("pow").to_bits(),
            0x42a8_0f95_501c_acbe
        );
        assert_eq!(
            math_pow_1_1(7448).expect("pow").to_bits(),
            f64::INFINITY.to_bits()
        );
        assert!(math_pow_1_1(-1).is_err());
    }

    fn matched() -> Node {
        Node::default().boolean("match", true)
    }

    #[test]
    fn the_visitor_counts_match_of_any_type_and_hidden_children() {
        let index = Node::default()
            .child(":", matched())
            .child(
                "x",
                Node::default()
                    .child("a", matched())
                    .child(":hidden", matched()),
            )
            .child(
                "y",
                Node::default().child("b", Node::default().string("match", "no")),
            );
        with_root(&index, |index| {
            let mut visitor = CountingNodeVisitor::new(100);
            visitor.visit(Some(index)).expect("readable");
            assert_eq!(visitor.count(), 4);
            assert_eq!(visitor.estimated_count().expect("estimate"), 4);
        });
    }

    #[test]
    fn the_estimate_at_the_maximum_scales_by_the_average_depth() {
        // Ten matches at depth 3 below a key: the visitor stops at the
        // tenth, averageDepth = 3, and 10 * 1.1^3 = 13.31... truncates to 13.
        let mut key = Node::default();
        for index in 0..12 {
            key = key.child(
                &format!("n{index}"),
                Node::default().child("a", Node::default().child("b", matched())),
            );
        }
        with_root(&key, |key| {
            let mut visitor = CountingNodeVisitor::new(10);
            visitor.visit(Some(key)).expect("readable");
            assert_eq!(visitor.count(), 10);
            assert_eq!(visitor.estimated_count().expect("estimate"), 13);
        });
        with_root(&Node::default(), |empty| {
            let mut visitor = CountingNodeVisitor::new(0);
            visitor.visit(Some(empty)).expect("readable");
            let error = visitor.estimated_count().expect_err("division by zero");
            assert_eq!(error.java_class, "java.lang.ArithmeticException");
        });
    }

    #[test]
    fn the_visitor_stops_descending_once_the_maximum_is_reached() {
        // The root matches; with a maximum of one nothing below is visited.
        let root = matched().child("a", matched());
        with_root(&root, |root| {
            let mut visitor = CountingNodeVisitor::new(1);
            visitor.visit(Some(root)).expect("readable");
            assert_eq!(visitor.count(), 1);
            // depthTotal 0, averageDepth 0: 1 * 1.0.
            assert_eq!(visitor.estimated_count().expect("estimate"), 1);
        });
    }

    #[test]
    fn count_sync_reads_the_count_properties_and_throws_where_oak_does() {
        let counted = Node::default()
            .prop(":count_1", PropertyType::Long, "300")
            .prop(":count_2", PropertyType::Long, "-100");
        with_root(&counted, |node| {
            assert_eq!(count_sync(Some(node)).expect("count"), 200);
        });
        with_root(&Node::default(), |node| {
            assert_eq!(count_sync(Some(node)).expect("count"), -1);
        });
        assert_eq!(count_sync(None).expect("count"), -1);
        let bad = Node::default().string(":count_1", "x");
        with_root(&bad, |node| {
            let error = count_sync(Some(node)).expect_err("not a long");
            assert_eq!(error.java_class, "java.lang.NumberFormatException");
            assert_eq!(error.message, "For input string: \"x\"");
        });
        // The image's helpful text for a DATE `ISO8601.parse` rejects.
        let date = Node::default().prop(":count_1", PropertyType::Date, "not-a-date");
        with_root(&date, |node| {
            let error = count_sync(Some(node)).expect_err("not a date");
            assert_eq!(error.java_class, "java.lang.NullPointerException");
            assert_eq!(error.message, UNPARSABLE_DATE);
        });
    }

    /// A store whose counter records 5000 below `/` and `data` below
    /// `/content`, `content` being the node itself: the image probe's
    /// (`counter/*`).
    fn counted(data: Node, content: Node) -> Node {
        let counter = Node::typed("oak:QueryIndexDefinition")
            .string("type", "counter")
            .child(
                ":index",
                Node::default()
                    .prop(":cnt", PropertyType::Long, "5000")
                    .child("content", data),
            );
        Node::default().child("content", content).child(
            "oak:index",
            Node::typed("nt:unstructured").child("counter", counter),
        )
    }

    /// The image's traversal estimate (`estimatedEntries` of the
    /// `EXPLAIN`), or its exception, for the case `id`.
    fn image_estimate(id: &str) -> ImageOutcome {
        match image_outcome(id) {
            ImageOutcome::Rows(plan) => {
                let entries = plan
                    .split("estimatedEntries: ")
                    .nth(1)
                    .and_then(|rest| rest.lines().next())
                    .expect("an estimate");
                ImageOutcome::Rows(entries.to_owned())
            }
            thrown @ ImageOutcome::Thrown(..) => thrown,
        }
    }

    /// froe's estimate as the traversal prints it.
    fn froe_estimate(root: &NodeState<'_>, path: &str) -> ImageOutcome {
        #[allow(
            clippy::cast_precision_loss,
            reason = "Java's long-to-double widening rounds the same way"
        )]
        as_outcome(&estimated_node_count(root, path), |count| {
            crate::java_number::double_to_string(*count as f64)
        })
    }

    /// `NodeCounter.getCombinedCountIfAvailable` reads `:cnt` and `:count`
    /// with `getValue(Type.LONG)`: each stored type the image probe wrote
    /// converts or throws as Oak's did.
    #[test]
    fn the_estimate_reads_counts_as_oaks_node_counter_does() {
        let external =
            "0100a09c0120cc17faaad36649c4603dda4d8ff97cb149722af0bcac0746305a2134ad2d0b97";
        let cases: Vec<(&str, Node)> = vec![
            ("string-abc", Node::default().string(":cnt", "abc")),
            ("string-space", Node::default().string(":cnt", " 5")),
            ("string-12", Node::default().string(":cnt", "12")),
            ("string-empty", Node::default().string(":cnt", "")),
            (
                "longs",
                Node::default().multiple(":cnt", PropertyType::Long, &["1", "2"]),
            ),
            (
                "longs-one",
                Node::default().multiple(":cnt", PropertyType::Long, &["7"]),
            ),
            (
                "longs-none",
                Node::default().multiple(":cnt", PropertyType::Long, &[]),
            ),
            (
                "double",
                Node::default().prop(":cnt", PropertyType::Double, "2.7"),
            ),
            (
                "decimal",
                Node::default().prop(":cnt", PropertyType::Decimal, "3.9"),
            ),
            (
                "date",
                Node::default().prop(":cnt", PropertyType::Date, "2020-01-01T00:00:00.000Z"),
            ),
            (
                "date-bad",
                Node::default().prop(":cnt", PropertyType::Date, "nope"),
            ),
            ("boolean", Node::default().boolean(":cnt", true)),
            (
                "name",
                Node::default().prop(":cnt", PropertyType::Name, "n"),
            ),
            (
                "binary-7",
                Node::default().prop(":cnt", PropertyType::Binary, "7"),
            ),
            (
                "binary-zz",
                Node::default().prop(":cnt", PropertyType::Binary, "z\u{e9}"),
            ),
            (
                "binary-external",
                Node::default().external(":cnt", &[external], false),
            ),
        ];
        for (name, data) in cases {
            with_root(&counted(data, Node::typed("nt:unstructured")), |root| {
                let id = format!("counter/content/{name}/0");
                assert_eq!(froe_estimate(root, "/content"), image_estimate(&id), "{id}");
            });
        }
    }

    /// `:count` (the old counter's) is read after `:cnt` and added; the
    /// target's own count before the counter's; the placeholders of an
    /// unknown and an unrecorded path.
    #[test]
    fn the_estimate_reads_in_oaks_order_with_oaks_placeholders() {
        // `:count` (the old counter's) read after `:cnt` and added.
        let old = Node::default()
            .prop(":cnt", PropertyType::Long, "1000")
            .string(":count", "old");
        with_root(&counted(old, Node::typed("nt:unstructured")), |root| {
            assert_eq!(
                froe_estimate(root, "/content"),
                image_estimate("counter/content/old-count")
            );
        });
        // The baseline: 1000 and 5000 recorded, each plus 100.
        let baseline = || Node::default().prop(":cnt", PropertyType::Long, "1000");
        with_root(
            &counted(baseline(), Node::typed("nt:unstructured")),
            |root| {
                assert_eq!(
                    froe_estimate(root, "/content"),
                    image_estimate("counter/baseline/traverse")
                );
                assert_eq!(
                    froe_estimate(root, "/"),
                    image_estimate("counter/baseline/whole")
                );
                assert_eq!(estimated_node_count(root, "/nowhere").expect("estimate"), 0);
            },
        );
        // The target's own `:cnt` is read before the counter's.
        let own = Node::typed("nt:unstructured").string(":cnt", "own");
        with_root(&counted(baseline(), own), |root| {
            assert_eq!(
                froe_estimate(root, "/content"),
                image_estimate("counter/target/string-abc")
            );
        });
        // No counter definition, or one without data: unknown. Nothing
        // recorded for the path: 2000.
        with_root(&Node::default().child("content", Node::default()), |root| {
            assert_eq!(
                estimated_node_count(root, "/content").expect("estimate"),
                -1
            );
        });
        let unindexed = Node::default().child(
            "oak:index",
            Node::default().child("counter", Node::default()),
        );
        with_root(&unindexed, |root| {
            assert_eq!(estimated_node_count(root, "/").expect("estimate"), -1);
        });
        let empty = Node::default().child(
            "oak:index",
            Node::default().child("counter", Node::default().child(":index", Node::default())),
        );
        with_root(&empty, |root| {
            assert_eq!(estimated_node_count(root, "/").expect("estimate"), 2000);
        });
    }

    /// Review finding F7c (task 1375): a node record that is its own child.
    /// With `match` on it, each lap counts, so Oak's recursive visitor stops
    /// at `maxCount` (count 5, depths 0..4, average 2: `5 * 1.1^2` = 6);
    /// without, Oak recurses until its stack overflows, refused by name.
    #[test]
    fn a_node_record_cycle_counts_until_max_count_or_is_refused() {
        with_cyclic_index(|meta| {
            let index = meta
                .child_node(":index")
                .expect("readable")
                .expect("present");
            let mut visitor = CountingNodeVisitor::new(5);
            visitor.visit(Some(&index)).expect("counted");
            assert_eq!(visitor.count(), 5);
            assert_eq!(visitor.estimated_count(), Ok(6));
        });
        with_cyclic_index_matching(false, |meta| {
            let index = meta
                .child_node(":index")
                .expect("readable")
                .expect("present");
            let mut visitor = CountingNodeVisitor::new(5);
            let error = visitor.visit(Some(&index)).expect_err("refused");
            assert_eq!(error.refusal, Some("R-query-stack-depth"), "{error}");
        });
    }
}
