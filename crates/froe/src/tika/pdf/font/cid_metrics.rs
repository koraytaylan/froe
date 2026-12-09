//! A `PDCIDFont`'s metrics: `readWidths` (`W`) and
//! `readVerticalDisplacements` (`DW2`, `W2`).
//!
//! `PDFBox` puts every CID of a range into a `HashMap` one by one; the port
//! keeps a large range as one entry ([`RangeMap`]) and answers the same
//! lookups (the last put wins). What it cannot answer is decided by the
//! JVM rather than the input: a range ending at `Integer.MAX_VALUE` never
//! ends (`i <= last` stays true as `i` wraps), and a map of millions of
//! boxed entries outgrows the heap at a size the heap decides; those the
//! port refuses (past [`LOAD_LIMIT`] distinct CIDs). Summing the widths
//! for the average (`widths.values()` in `HashMap` order) simulates the
//! map, up to [`ORDER_LIMIT`] CIDs.

use std::collections::{HashMap, HashSet};

use super::java_hash::{JavaHashOrder, integer_hash};
use super::values::{element, int_value, lookup};
use crate::tika::pdf::cos::{Dictionary, Object, Objects, PdfError, PdfResult};

/// The most distinct CIDs a map may hold before the port refuses: about
/// 300 MB of `HashMap` entries in `PDFBox`, which a small heap may not
/// hold.
const LOAD_LIMIT: u64 = 1 << 22;

/// The most CIDs whose `HashMap` order the port simulates for the
/// average width.
const ORDER_LIMIT: u64 = 1 << 20;

/// A range at most this long is stored CID by CID.
const EXPAND_LIMIT: i64 = 64;

/// A range kept as one entry.
#[derive(Clone, Debug)]
struct Range<V> {
    /// The first CID.
    first: i32,
    /// The last CID.
    last: i32,
    /// The value of each CID.
    value: V,
    /// When it was put.
    sequence: usize,
}

/// A `HashMap<Integer, V>` filled by `put` and by ranges of `put`s.
#[derive(Clone, Debug)]
pub(crate) struct RangeMap<V> {
    /// Single CIDs and short ranges: value and when it was put.
    singles: HashMap<i32, (V, usize)>,
    /// Long ranges, in the order they were put.
    ranges: Vec<Range<V>>,
    /// Every put (a single CID is a one-CID range), in order.
    puts: Vec<(i32, i32)>,
    /// The CIDs of all puts, repeats included (a bound on the distinct
    /// count).
    total: u64,
}

impl<V: Copy> RangeMap<V> {
    /// An empty map.
    fn new() -> Self {
        Self {
            singles: HashMap::new(),
            ranges: Vec::new(),
            puts: Vec::new(),
            total: 0,
        }
    }

    /// `put(cid, value)`.
    fn put(&mut self, cid: i32, value: V) {
        let sequence = self.puts.len();
        self.puts.push((cid, cid));
        self.total += 1;
        self.singles.insert(cid, (value, sequence));
    }

    /// `for (int cid = first; cid <= last; cid++) put(cid, value)`: a range
    /// ending at `Integer.MAX_VALUE` never ends, and one that grows the map
    /// past [`LOAD_LIMIT`] is refused.
    fn put_range(&mut self, first: i32, last: i32, value: V) -> PdfResult<()> {
        if first > last {
            return Ok(());
        }
        if last == i32::MAX {
            return Err(PdfError::Undecidable(
                crate::tika::Undecidable::Hang,
                "a CID range ending at Integer.MAX_VALUE (PDFBox never ends it)".to_owned(),
            ));
        }
        let sequence = self.puts.len();
        self.puts.push((first, last));
        self.total += u64::try_from(i64::from(last) - i64::from(first) + 1).unwrap_or(u64::MAX);
        if self.total > LOAD_LIMIT && self.distinct() > LOAD_LIMIT {
            return Err(PdfError::Undecidable(
                crate::tika::Undecidable::Heap,
                "CID ranges too large for the port to be sure the heap holds them".to_owned(),
            ));
        }
        if i64::from(last) - i64::from(first) < EXPAND_LIMIT {
            for cid in first..=last {
                self.singles.insert(cid, (value, sequence));
            }
        } else {
            self.ranges.push(Range {
                first,
                last,
                value,
                sequence,
            });
        }
        Ok(())
    }

    /// `get(cid)`: the value of the last put that covered the CID.
    pub(crate) fn get(&self, cid: i32) -> Option<V> {
        let single = self.singles.get(&cid).copied();
        for range in self.ranges.iter().rev() {
            if single.is_some_and(|(_, sequence)| sequence > range.sequence) {
                break;
            }
            if (range.first..=range.last).contains(&cid) {
                return Some(range.value);
            }
        }
        single.map(|(value, _)| value)
    }

    /// `size()`: the CIDs the puts cover.
    fn distinct(&self) -> u64 {
        let mut intervals = self.puts.clone();
        intervals.sort_unstable();
        let mut count = 0_u64;
        let mut current: Option<(i64, i64)> = None;
        for (first, last) in intervals {
            let (first, last) = (i64::from(first), i64::from(last));
            match current {
                Some((start, end)) if first <= end + 1 => current = Some((start, end.max(last))),
                _ => {
                    if let Some((start, end)) = current {
                        count += u64::try_from(end - start + 1).unwrap_or(0);
                    }
                    current = Some((first, last));
                }
            }
        }
        if let Some((start, end)) = current {
            count += u64::try_from(end - start + 1).unwrap_or(0);
        }
        count
    }

    /// The keys in the order `keySet()` (and `values()`) iterates them.
    pub(crate) fn hash_order(&self) -> PdfResult<Vec<i32>> {
        if self.total > ORDER_LIMIT && self.distinct() > ORDER_LIMIT {
            return Err(PdfError::Unsupported(
                "the HashMap order of more CID widths than the port simulates".to_owned(),
            ));
        }
        let mut seen = HashSet::new();
        let mut order = JavaHashOrder::new();
        for &(first, last) in &self.puts {
            for cid in first..=last {
                if seen.insert(cid) {
                    order.put(cid, integer_hash(cid))?;
                }
            }
        }
        Ok(order.keys().copied().collect())
    }
}

/// A number operand cast `(COSNumber)`: `null` stays `null`, anything
/// else throws `ClassCastException`.
fn cast_number(object: Option<Object>) -> PdfResult<Option<Object>> {
    match object {
        None => Ok(None),
        Some(object @ (Object::Integer(_) | Object::Real(_))) => Ok(Some(object)),
        Some(_) => Err(PdfError::Runtime(
            "ClassCastException: not a COSNumber".to_owned(),
        )),
    }
}

/// `number.intValue()` on a cast operand (`null` throws).
fn int_of(number: Option<&Object>) -> PdfResult<i32> {
    let Some(number) = number else {
        return Err(PdfError::Runtime(
            "NullPointerException: null number".to_owned(),
        ));
    };
    int_value(number)
        .ok_or_else(|| PdfError::Runtime("ClassCastException: not a COSNumber".to_owned()))
}

/// `number.floatValue()` on a cast operand (`null` throws).
fn float_of(number: Option<&Object>) -> PdfResult<f32> {
    number
        .and_then(Object::as_f32)
        .ok_or_else(|| PdfError::Runtime("NullPointerException: null number".to_owned()))
}

/// `readWidths`: the `W` widths.
pub(crate) fn read_widths(dictionary: &Dictionary, objects: &Objects) -> PdfResult<RangeMap<f32>> {
    let mut widths = RangeMap::new();
    let Some(Object::Array(array)) = lookup(objects, dictionary, "W")? else {
        return Ok(widths);
    };
    let size = array.len();
    let mut counter = 0;
    while counter + 1 < size {
        let first = element(objects, &array, counter)?;
        counter += 1;
        let Some(first @ (Object::Integer(_) | Object::Real(_))) = first else {
            continue;
        };
        let next = element(objects, &array, counter)?;
        counter += 1;
        if let Some(Object::Array(inner)) = next {
            let start = int_of(Some(&first))?;
            for index in 0..inner.len() {
                if let Some(width) =
                    element(objects, &inner, index)?.and_then(|width| width.as_f32())
                {
                    let offset = i32::try_from(index).unwrap_or(i32::MAX);
                    widths.put(start.wrapping_add(offset), width);
                }
            }
            continue;
        }
        if counter >= size {
            break;
        }
        let range_width = element(objects, &array, counter)?;
        counter += 1;
        let (
            Some(second @ (Object::Integer(_) | Object::Real(_))),
            Some(Object::Integer(_) | Object::Real(_)),
        ) = (&next, &range_width)
        else {
            continue;
        };
        let start = int_of(Some(&first))?;
        let end = int_of(Some(second))?;
        let width = float_of(range_width.as_ref())?;
        widths.put_range(start, end, width)?;
    }
    Ok(widths)
}

/// The vertical metrics `readVerticalDisplacements` reads.
#[derive(Clone, Debug)]
pub(crate) struct Vertical {
    /// `dw2`.
    pub(crate) dw2: [f32; 2],
    /// `verticalDisplacementY`.
    pub(crate) displacements: RangeMap<f32>,
    /// `positionVectors`.
    pub(crate) positions: RangeMap<(f32, f32)>,
}

/// `readVerticalDisplacements`.
pub(crate) fn read_vertical(dictionary: &Dictionary, objects: &Objects) -> PdfResult<Vertical> {
    let mut vertical = Vertical {
        dw2: [880.0, -1000.0],
        displacements: RangeMap::new(),
        positions: RangeMap::new(),
    };
    if let Some(Object::Array(array)) = lookup(objects, dictionary, "DW2")? {
        let first = element(objects, &array, 0)?;
        let second = element(objects, &array, 1)?;
        if let (Some(first), Some(second)) = (
            first.as_ref().and_then(Object::as_f32),
            second.as_ref().and_then(Object::as_f32),
        ) {
            vertical.dw2 = [first, second];
        }
    }
    let Some(Object::Array(array)) = lookup(objects, dictionary, "W2")? else {
        return Ok(vertical);
    };
    let mut index = 0;
    while index < array.len() {
        let code = cast_number(element(objects, &array, index)?)?;
        index += 1;
        let next = element(objects, &array, index)?;
        if let Some(Object::Array(inner)) = &next {
            read_vertical_array(objects, inner, code.as_ref(), &mut vertical)?;
        } else {
            let first = int_of(code.as_ref())?;
            let last = int_of(cast_number(next)?.as_ref())?;
            let operand = |index: &mut usize| -> PdfResult<Option<Object>> {
                *index += 1;
                cast_number(element(objects, &array, *index)?)
            };
            let w1y = operand(&mut index)?;
            let v1x = operand(&mut index)?;
            let v1y = operand(&mut index)?;
            if first <= last {
                // The loop's first pass converts the operands (a `null`
                // throws there), then puts every CID.
                let displacement = float_of(w1y.as_ref())?;
                let position = (float_of(v1x.as_ref())?, float_of(v1y.as_ref())?);
                vertical
                    .displacements
                    .put_range(first, last, displacement)?;
                vertical.positions.put_range(first, last, position)?;
            }
        }
        index += 1;
    }
    Ok(vertical)
}

/// The `[w1y v1x v1y …]` form of a `W2` entry.
fn read_vertical_array(
    objects: &Objects,
    inner: &[Object],
    code: Option<&Object>,
    vertical: &mut Vertical,
) -> PdfResult<()> {
    let mut index = 0;
    while index < inner.len() {
        let cid = int_of(code)?.wrapping_add(i32::try_from(index / 3).unwrap_or(i32::MAX));
        let w1y = cast_number(element(objects, inner, index)?)?;
        index += 1;
        let v1x = cast_number(element(objects, inner, index)?)?;
        index += 1;
        let v1y = cast_number(element(objects, inner, index)?)?;
        vertical.displacements.put(cid, float_of(w1y.as_ref())?);
        vertical
            .positions
            .put(cid, (float_of(v1x.as_ref())?, float_of(v1y.as_ref())?));
        index += 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::RangeMap;
    use crate::tika::pdf::cos::PdfError;

    #[test]
    fn last_put_wins_across_ranges() {
        let mut map = RangeMap::new();
        map.put_range(0, 1_000_000, 1.0).unwrap();
        map.put(5, 2.0);
        map.put_range(3, 10, 3.0).unwrap();
        map.put_range(500, 900_000, 4.0).unwrap();
        map.put(600, 5.0);
        assert_eq!(map.get(5), Some(3.0));
        assert_eq!(map.get(2), Some(1.0));
        assert_eq!(map.get(600), Some(5.0));
        assert_eq!(map.get(601), Some(4.0));
        assert_eq!(map.get(-1), None);
        assert_eq!(map.distinct(), 1_000_001);
        assert!(matches!(
            map.put_range(7, i32::MAX, 1.0),
            Err(PdfError::Undecidable(crate::tika::Undecidable::Hang, _))
        ));
        assert!(matches!(
            map.put_range(i32::MIN, 0, 1.0),
            Err(PdfError::Undecidable(crate::tika::Undecidable::Heap, _))
        ));
        let mut small = RangeMap::new();
        small.put_range(20, 21, 1.0).unwrap();
        small.put(3, 1.0);
        assert_eq!(small.hash_order().unwrap(), vec![3, 20, 21]);
    }
}
