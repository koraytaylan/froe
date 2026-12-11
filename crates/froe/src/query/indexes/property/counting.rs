//! The counting both strategies' `count` does (QI §2.3.3, §2.4.2):
//! `ContentMirrorStoreStrategy.CountingNodeVisitor`,
//! `ApproximateCounter.getCountSync`, and the `getValue(Type.LONG)` reads
//! of `entryCount`, `keyCount` and the `:count_*` properties, each with the
//! exception Oak throws where the stored value does not convert.
//!
//! Everything here runs while the query is planned, so an exception is
//! raised before any row.

use std::collections::HashSet;

use crate::content::node::PropertyValues;
use crate::content::property::PropertyValue;
use crate::content::{BinaryValue, NodeState, PropertyState};
use crate::query::QueryError;

use super::{
    ILLEGAL_STATE_EXCEPTION, NULL_POINTER_EXCEPTION, NUMBER_FORMAT_EXCEPTION,
    STORE_UNREADABLE_RULE, unreadable,
};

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
/// value's text (`NumberFormatException`, `For input string: "…"`). A
/// multi-valued property fails `Validate.checkState` with an
/// `IllegalStateException` that has no message, as does an external
/// binary read as text.
pub(crate) fn long_value(
    node: &NodeState<'_>,
    property: &PropertyState,
) -> Result<i64, QueryError> {
    let PropertyValues::Single(value) = &property.values else {
        return Err(QueryError::new(ILLEGAL_STATE_EXCEPTION, String::new()));
    };
    match value {
        PropertyValue::Long(number) => Ok(*number),
        // Java's `(long)` cast saturates and maps NaN to 0, as `as` does.
        PropertyValue::Double(number) => Ok(*number as i64),
        PropertyValue::Decimal(text) => crate::java::big_decimal_long_value(text)
            .ok_or_else(|| QueryError::new(NUMBER_FORMAT_EXCEPTION, String::new())),
        PropertyValue::Date(text) => crate::java::parse_epoch_milliseconds(text)
            .ok_or_else(|| QueryError::new(NULL_POINTER_EXCEPTION, UNPARSABLE_DATE)),
        PropertyValue::Binary(BinaryValue::Inline {
            record_identifier, ..
        }) => {
            let bytes =
                crate::content::value::read_binary_content(node.provider(), *record_identifier)
                    .map_err(|error| unreadable(&error))?;
            parse_long(&String::from_utf8_lossy(&bytes))
        }
        PropertyValue::Binary(BinaryValue::External { .. }) => {
            Err(QueryError::new(ILLEGAL_STATE_EXCEPTION, String::new()))
        }
        other => parse_long(&other.as_text().unwrap_or_default()),
    }
}

/// `Long.parseLong(text)`.
fn parse_long(text: &str) -> Result<i64, QueryError> {
    crate::java_number::parse_long_str(text, 10).map_err(|error| {
        QueryError::new(NUMBER_FORMAT_EXCEPTION, error.message().unwrap_or_default())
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

/// `ContentMirrorStoreStrategy.CountingNodeVisitor(maxCount)`: counts the
/// nodes having a `match` property of any type, pre-order, children in
/// stored order, with **no** hidden-name check, until `maxCount` are
/// found (QI §2.3.3).
///
/// Oak recurses; this walks an explicit stack to the same order, and
/// refuses a node-record cycle where Oak would recurse forever.
pub(crate) struct CountingNodeVisitor {
    max_count: i32,
    count: i32,
    depth_total: i64,
}

/// One node whose children the visitor is iterating.
struct Frame<'p> {
    children: std::vec::IntoIter<(String, NodeState<'p>)>,
    record: crate::segment::record::RecordIdentifier,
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
    pub(crate) fn visit(&mut self, state: Option<&NodeState<'_>>) -> Result<(), QueryError> {
        let Some(state) = state else {
            return Ok(());
        };
        let mut stack: Vec<Frame<'_>> = Vec::new();
        let mut on_path = HashSet::new();
        if self.enter(state, 0)? {
            Self::push(&mut stack, &mut on_path, state)?;
        }
        while let Some(frame) = stack.last_mut() {
            if self.count >= self.max_count {
                break;
            }
            let Some((_, child)) = frame.children.next() else {
                let frame = stack.pop().expect("the last frame");
                on_path.remove(&frame.record);
                continue;
            };
            let depth = i32::try_from(stack.len()).unwrap_or(i32::MAX);
            if self.enter(&child, depth)? {
                Self::push(&mut stack, &mut on_path, &child)?;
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

    fn push<'p>(
        stack: &mut Vec<Frame<'p>>,
        on_path: &mut HashSet<crate::segment::record::RecordIdentifier>,
        state: &NodeState<'p>,
    ) -> Result<(), QueryError> {
        let record = state.record_identifier();
        if !on_path.insert(record) {
            return Err(cycle(record));
        }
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
        math_pow_1_1,
    };
    use crate::content::node::NodeState;
    use crate::content::property::PropertyType;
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
}
