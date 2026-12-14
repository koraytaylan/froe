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
//! map: the CIDs in the order they first went in, through
//! [`JavaHashSet`].

use std::collections::{BTreeMap, HashMap};

use super::values::{element, int_value, lookup};
use crate::java_hash::JavaHashSet;
use crate::tika::pdf::cos::{Dictionary, Object, Objects, PdfError, PdfResult};

/// The most distinct CIDs a map may hold before the port refuses: about
/// 300 MB of `HashMap` entries in `PDFBox`, which a small heap may not
/// hold.
const LOAD_LIMIT: u64 = 1 << 22;

/// A range at most this long is stored CID by CID.
const EXPAND_LIMIT: i64 = 64;

/// A range entry kept in [`RangeMap::ranges`], keyed by its `first` CID.
#[derive(Clone, Copy, Debug)]
struct RangeEntry<V> {
    /// The inclusive last CID of this disjoint interval.
    last: i32,
    /// The value of each CID in `first..=last`.
    value: V,
    /// When it was put.
    sequence: usize,
}

/// A `HashMap<Integer, V>` filled by `put` and by ranges of `put`s.
#[derive(Clone, Debug)]
pub(crate) struct RangeMap<V> {
    /// Single CIDs and short ranges: value and when it was put.
    singles: HashMap<i32, (V, usize)>,
    /// Long ranges as disjoint, non-empty intervals (`first → RangeEntry`).
    ranges: BTreeMap<i32, RangeEntry<V>>,
    /// The number of puts so far.
    puts: usize,
    /// The CIDs put so far, as disjoint, non-adjacent runs (first → last).
    covered: BTreeMap<i64, i64>,
    /// `size()`: the CIDs in `covered`.
    distinct: u64,
    /// The CIDs in the order they first went into the map, as runs.
    first_puts: Vec<(i32, i32)>,
}

impl<V: Copy> RangeMap<V> {
    /// An empty map.
    fn new() -> Self {
        Self {
            singles: HashMap::new(),
            ranges: BTreeMap::new(),
            puts: 0,
            covered: BTreeMap::new(),
            distinct: 0,
            first_puts: Vec::new(),
        }
    }

    /// `put(cid, value)`.
    fn put(&mut self, cid: i32, value: V) {
        let sequence = self.puts;
        self.puts += 1;
        self.cover(cid, cid);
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
        let sequence = self.puts;
        self.puts += 1;
        self.cover(first, last);
        if self.distinct > LOAD_LIMIT {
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
            self.insert_interval(first, last, value, sequence);
        }
        Ok(())
    }

    /// Inserts `first..=last` into `self.ranges`, splitting any overlapping
    /// intervals so all stored intervals remain disjoint and non-empty.
    fn insert_interval(&mut self, first: i32, last: i32, value: V, sequence: usize) {
        let mut overlapping = Vec::new();
        for (&r_first, &r_entry) in self.ranges.range(..=last).rev() {
            if r_entry.last < first {
                break;
            }
            overlapping.push((r_first, r_entry));
        }
        for &(r_first, _) in &overlapping {
            self.ranges.remove(&r_first);
        }
        // `overlapping` is ordered descending by `r_first`.
        if let Some(&(left_first, left_entry)) = overlapping.last()
            && left_first < first
        {
            self.ranges.insert(
                left_first,
                RangeEntry {
                    last: first - 1,
                    value: left_entry.value,
                    sequence: left_entry.sequence,
                },
            );
        }
        if let Some(&(_, right_entry)) = overlapping.first()
            && right_entry.last > last
        {
            self.ranges.insert(
                last + 1,
                RangeEntry {
                    last: right_entry.last,
                    value: right_entry.value,
                    sequence: right_entry.sequence,
                },
            );
        }
        self.ranges.insert(
            first,
            RangeEntry {
                last,
                value,
                sequence,
            },
        );
    }

    /// Adds `first..=last` to the CIDs put so far: the ones new to the map
    /// join [`RangeMap::first_puts`] in ascending order.
    fn cover(&mut self, first: i32, last: i32) {
        let (start, end) = (i64::from(first), i64::from(last));
        let mut touching = Vec::new();
        for (&run_start, &run_end) in self.covered.range(..=end + 1).rev() {
            if run_end < start - 1 {
                break;
            }
            touching.push((run_start, run_end));
        }
        touching.reverse();
        let mut cursor = start;
        let mut gaps = Vec::new();
        for &(run_start, run_end) in &touching {
            if run_start > cursor && cursor <= end {
                gaps.push((cursor, (run_start - 1).min(end)));
            }
            cursor = cursor.max(run_end + 1);
        }
        if cursor <= end {
            gaps.push((cursor, end));
        }
        for (gap_start, gap_end) in gaps {
            self.distinct += u64::try_from(gap_end - gap_start + 1).unwrap_or(0);
            self.first_puts.push((
                i32::try_from(gap_start).unwrap_or(i32::MAX),
                i32::try_from(gap_end).unwrap_or(i32::MAX),
            ));
        }
        let merged_start = touching.first().map_or(start, |run| run.0.min(start));
        let merged_end = touching.last().map_or(end, |run| run.1.max(end));
        for (run_start, _) in touching {
            self.covered.remove(&run_start);
        }
        self.covered.insert(merged_start, merged_end);
    }

    /// `get(cid)`: the value of the last put that covered the CID.
    pub(crate) fn get(&self, cid: i32) -> Option<V> {
        let single = self.singles.get(&cid).copied();
        let range = self
            .ranges
            .range(..=cid)
            .next_back()
            .and_then(|(_, entry)| (cid <= entry.last).then_some((entry.value, entry.sequence)));
        match (single, range) {
            (Some((single_value, single_seq)), Some((range_value, range_seq))) => {
                Some(if single_seq > range_seq {
                    single_value
                } else {
                    range_value
                })
            }
            (Some((single_value, _)), None) => Some(single_value),
            (None, Some((range_value, _))) => Some(range_value),
            (None, None) => None,
        }
    }

    /// The keys in the order `keySet()` (and `values()`) iterates them.
    pub(crate) fn hash_order(&self) -> Vec<i32> {
        if self.first_puts.is_empty() {
            return Vec::new();
        }
        let mut order = JavaHashSet::new();
        for &(first, last) in &self.first_puts {
            for cid in first..=last {
                order.insert(cid);
            }
        }
        order.iter().copied().collect()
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
            let origin_x = operand(&mut index)?;
            let origin_y = operand(&mut index)?;
            if first <= last {
                // The loop's first pass converts the operands (a `null`
                // throws there), then puts every CID.
                let displacement = float_of(w1y.as_ref())?;
                let position = (float_of(origin_x.as_ref())?, float_of(origin_y.as_ref())?);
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
        let origin_x = cast_number(element(objects, inner, index)?)?;
        index += 1;
        let origin_y = cast_number(element(objects, inner, index)?)?;
        vertical.displacements.put(cid, float_of(w1y.as_ref())?);
        vertical.positions.put(
            cid,
            (float_of(origin_x.as_ref())?, float_of(origin_y.as_ref())?),
        );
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
        assert_eq!(map.distinct, 1_000_001);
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
        assert_eq!(small.hash_order(), vec![3, 20, 21]);
    }

    /// Repeated and overlapping puts count each CID once, in the order it
    /// first went in.
    #[test]
    fn first_puts_skip_cids_already_there() {
        let mut map = RangeMap::new();
        map.put_range(10, 20, 1.0).unwrap();
        map.put(5, 1.0);
        map.put_range(0, 30, 1.0).unwrap();
        map.put_range(15, 25, 1.0).unwrap();
        map.put(21, 1.0);
        assert_eq!(map.distinct, 31);
        assert_eq!(
            map.first_puts,
            vec![(10, 20), (5, 5), (0, 4), (6, 9), (21, 30)]
        );
        assert_eq!(map.covered.len(), 1);
    }

    #[test]
    fn overlapping_ranges_coalesce_to_disjoint_intervals() {
        let mut map = RangeMap::new();
        map.put_range(0, 100_000, 500.0).unwrap();
        for _ in 0..50_000 {
            map.put_range(0, 100, 500.0).unwrap();
        }
        assert!(map.ranges.len() <= 2, "ranges len: {}", map.ranges.len());
        assert_eq!(map.get(0), Some(500.0));
        assert_eq!(map.get(100), Some(500.0));
        assert_eq!(map.get(101), Some(500.0));
        assert_eq!(map.get(100_000), Some(500.0));
        assert_eq!(map.get(100_001), None);
    }

    #[test]
    fn interval_splitting_respects_singles_sequence() {
        let mut map = RangeMap::new();
        map.put_range(0, 1000, 1.0).unwrap();
        map.put(500, 2.0);
        map.put_range(0, 100, 3.0).unwrap();
        assert_eq!(map.get(500), Some(2.0));
        assert_eq!(map.get(50), Some(3.0));
        assert_eq!(map.get(200), Some(1.0));

        map.put_range(400, 600, 4.0).unwrap();
        assert_eq!(map.get(500), Some(4.0));
        assert_eq!(map.get(399), Some(1.0));
        assert_eq!(map.get(601), Some(1.0));

        map.put(500, 5.0);
        assert_eq!(map.get(500), Some(5.0));
    }
}
