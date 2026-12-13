//! The terms a `NumericRangeQuery` accepts: the prefix-coded sub-ranges
//! `NumericUtils.splitLongRange` and `splitIntRange` cut the bounds into,
//! over every precision of the trie.
//!
//! Ported from the Apache-licensed `search/NumericRangeQuery.java` and
//! `util/NumericUtils.java` that `oak-lucene` 1.90.0 vendors (QI §5.6.2).
//! The documents matched equal those whose full-precision term lies in the
//! bounds, but the terms enumerated — and so the auto rewrite's cut-off
//! and the scoring rewrite's clauses — are the sub-ranges' terms at every
//! shift, which froe reproduces exactly.

use std::cmp::Ordering;

use crate::index::lucene::search::api::NumericBounds;

/// `NumericUtils.SHIFT_START_LONG`.
const SHIFT_START_LONG: u8 = 0x20;

/// `NumericUtils.SHIFT_START_INT`.
const SHIFT_START_INT: u8 = 0x60;

/// One sub-range: every term from `lower` to `upper`, both included.
pub(crate) type TermRange = (Vec<u8>, Vec<u8>);

/// The value width a range splits over.
#[derive(Clone, Copy)]
enum Width {
    Long,
    Int,
}

/// `NumericRangeTermsEnum`'s `rangeBounds`: the sub-ranges in ascending
/// term order, empty when the query matches nothing.
///
/// `precision_step` is the query's, at least 1.
pub(crate) fn term_ranges(
    bounds: NumericBounds,
    precision_step: u32,
    min_inclusive: bool,
    max_inclusive: bool,
) -> Vec<TermRange> {
    if is_inverted(bounds) {
        // `getTermsEnum` answers `TermsEnum.EMPTY`.
        return Vec::new();
    }
    // A missing bound is the type's extreme (`LONG_NEGATIVE_INFINITY` and
    // `LONG_POSITIVE_INFINITY` for doubles) and is never made exclusive.
    let (minimum, maximum, width) = match bounds {
        NumericBounds::Long { min, max } => (min, max, Width::Long),
        NumericBounds::Double { min, max } => (
            min.map(double_to_sortable_long),
            max.map(double_to_sortable_long),
            Width::Long,
        ),
        NumericBounds::Int { min, max } => (min.map(i64::from), max.map(i64::from), Width::Int),
    };
    let (type_minimum, type_maximum, open_minimum, open_maximum) = match bounds {
        NumericBounds::Long { .. } => (i64::MIN, i64::MAX, i64::MIN, i64::MAX),
        NumericBounds::Double { .. } => (
            i64::MIN,
            i64::MAX,
            double_to_sortable_long(f64::NEG_INFINITY),
            double_to_sortable_long(f64::INFINITY),
        ),
        NumericBounds::Int { .. } => {
            let (low, high) = (i64::from(i32::MIN), i64::from(i32::MAX));
            (low, high, low, high)
        }
    };
    let has_min = minimum.is_some();
    let has_max = maximum.is_some();
    let mut minimum = minimum.unwrap_or(open_minimum);
    let mut maximum = maximum.unwrap_or(open_maximum);
    if !min_inclusive && has_min {
        // At the type's largest value the constructor `break`s before
        // splitting: no range at all.
        if minimum == type_maximum {
            return Vec::new();
        }
        minimum += 1;
    }
    if !max_inclusive && has_max {
        if maximum == type_minimum {
            return Vec::new();
        }
        maximum -= 1;
    }
    split_range(width, precision_step, minimum, maximum)
}

/// `(Comparable) min.compareTo(max) > 0`, with `Double.compareTo`'s order
/// (`-0.0 < 0.0`, NaN above everything and equal to itself).
fn is_inverted(bounds: NumericBounds) -> bool {
    match bounds {
        NumericBounds::Long {
            min: Some(min),
            max: Some(max),
        } => min > max,
        NumericBounds::Int {
            min: Some(min),
            max: Some(max),
        } => min > max,
        NumericBounds::Double {
            min: Some(min),
            max: Some(max),
        } => java_double_compare(min, max) == Ordering::Greater,
        _ => false,
    }
}

/// `Double.compare`.
fn java_double_compare(first: f64, second: f64) -> Ordering {
    if first < second {
        return Ordering::Less;
    }
    if first > second {
        return Ordering::Greater;
    }
    double_to_long_bits(first).cmp(&double_to_long_bits(second))
}

/// `Double.doubleToLongBits`: the raw bits with every NaN canonical.
fn double_to_long_bits(value: f64) -> i64 {
    let bits = if value.is_nan() {
        0x7FF8_0000_0000_0000
    } else {
        value.to_bits()
    };
    bits as i64
}

/// `NumericUtils.doubleToSortableLong`.
fn double_to_sortable_long(value: f64) -> i64 {
    let bits = double_to_long_bits(value);
    if bits < 0 { bits ^ i64::MAX } else { bits }
}

/// `NumericUtils.splitRange`: the sub-ranges, each prefix-coded at its
/// shift.
fn split_range(width: Width, precision_step: u32, minimum: i64, maximum: i64) -> Vec<TermRange> {
    let value_size = match width {
        Width::Long => 64,
        Width::Int => 32,
    };
    let mut ranges = Vec::new();
    let (mut minimum, mut maximum) = (minimum, maximum);
    if minimum > maximum {
        return ranges;
    }
    let mut shift = 0u32;
    loop {
        let difference = 1i64.wrapping_shl(shift + precision_step);
        let mask = (1i64.wrapping_shl(precision_step) - 1).wrapping_shl(shift);
        let has_lower = minimum & mask != 0;
        let has_upper = maximum & mask != mask;
        let next_minimum = (if has_lower {
            minimum.wrapping_add(difference)
        } else {
            minimum
        }) & !mask;
        let next_maximum = (if has_upper {
            maximum.wrapping_sub(difference)
        } else {
            maximum
        }) & !mask;
        let lower_wrapped = next_minimum < minimum;
        let upper_wrapped = next_maximum > maximum;
        if shift + precision_step >= value_size
            || next_minimum > next_maximum
            || lower_wrapped
            || upper_wrapped
        {
            ranges.push(add_range(width, minimum, maximum, shift));
            break;
        }
        if has_lower {
            ranges.push(add_range(width, minimum, minimum | mask, shift));
        }
        if has_upper {
            ranges.push(add_range(width, maximum & !mask, maximum, shift));
        }
        minimum = next_minimum;
        maximum = next_maximum;
        shift += precision_step;
    }
    ranges
}

/// `NumericUtils.addRange`: the upper bound's shifted-out bits set, then
/// both bounds prefix-coded (an int range through `(int)` casts).
fn add_range(width: Width, minimum: i64, maximum: i64, shift: u32) -> TermRange {
    let maximum = maximum | (1i64.wrapping_shl(shift) - 1);
    match width {
        Width::Long => (
            long_prefix_coded(minimum, shift),
            long_prefix_coded(maximum, shift),
        ),
        Width::Int => (
            int_prefix_coded(minimum as i32, shift),
            int_prefix_coded(maximum as i32, shift),
        ),
    }
}

/// `NumericUtils.longToPrefixCodedBytes`.
fn long_prefix_coded(value: i64, shift: u32) -> Vec<u8> {
    prefix_coded(SHIFT_START_LONG, 63, (value as u64) ^ (1 << 63), shift)
}

/// `NumericUtils.intToPrefixCodedBytes`.
fn int_prefix_coded(value: i32, shift: u32) -> Vec<u8> {
    prefix_coded(
        SHIFT_START_INT,
        31,
        u64::from((value as u32) ^ (1 << 31)),
        shift,
    )
}

/// The shift byte, then the sortable bits above `shift` in seven-bit
/// groups, most significant first: `((highest_bit - shift) * 37 >> 8) + 1`
/// groups, which is `(highest_bit - shift) / 7 + 1` for every shift.
fn prefix_coded(shift_start: u8, highest_bit: u32, sortable: u64, shift: u32) -> Vec<u8> {
    let groups = ((highest_bit - shift) / 7 + 1) as usize;
    let mut bytes = vec![0u8; groups + 1];
    bytes[0] = shift_start + shift as u8;
    let mut remaining = sortable >> shift;
    for byte in bytes[1..].iter_mut().rev() {
        *byte = (remaining & 0x7F) as u8;
        remaining >>= 7;
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::lucene::analysis::numeric::{integer_terms, long_terms};

    fn accepts(ranges: &[TermRange], term: &[u8]) -> bool {
        ranges
            .iter()
            .any(|(lower, upper)| lower.as_slice() <= term && term <= upper.as_slice())
    }

    #[test]
    fn prefix_coding_matches_the_indexed_trie_terms() {
        let indexed = long_terms(-12_345);
        for (shift, term) in (0..64).step_by(4).zip(&indexed) {
            assert_eq!(long_prefix_coded(-12_345, shift), term.bytes);
        }
        let indexed = integer_terms(77);
        for (shift, term) in (0..32).step_by(4).zip(&indexed) {
            assert_eq!(int_prefix_coded(77, shift), term.bytes);
        }
    }

    #[test]
    fn the_split_covers_exactly_the_bounds_at_full_precision() {
        let ranges = term_ranges(
            NumericBounds::Long {
                min: Some(17),
                max: Some(4095),
            },
            4,
            true,
            false,
        );
        for value in [16, 17, 4094, 4095, 70_000] {
            let full_precision = &long_terms(value)[0].bytes;
            assert_eq!(
                accepts(&ranges, full_precision),
                (17..4095).contains(&value),
                "{value}"
            );
        }
        let ascending = ranges.windows(2).all(|pair| pair[0].1 < pair[1].0);
        assert!(ascending);
    }

    #[test]
    fn inverted_or_unsatisfiable_bounds_take_no_term() {
        assert_eq!(
            term_ranges(
                NumericBounds::Long {
                    min: Some(5),
                    max: Some(3)
                },
                4,
                true,
                true
            ),
            Vec::new()
        );
        assert_eq!(
            term_ranges(
                NumericBounds::Long {
                    min: Some(i64::MAX),
                    max: None
                },
                4,
                false,
                true
            ),
            Vec::new()
        );
        assert_eq!(
            term_ranges(
                NumericBounds::Double {
                    min: Some(0.0),
                    max: Some(-0.0)
                },
                4,
                true,
                true
            ),
            Vec::new()
        );
        assert_ne!(
            term_ranges(
                NumericBounds::Double {
                    min: Some(f64::NAN),
                    max: Some(f64::NAN)
                },
                4,
                true,
                true
            ),
            Vec::new()
        );
    }
}
