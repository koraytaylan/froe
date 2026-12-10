//! `NormalizerImpl.canonicalDecomposeWithSingleQuotation`, which
//! `RBTableBuilder.build` runs over the rules before parsing them: a
//! canonical decomposition that quotes a decomposition starting with rule
//! syntax, written against fixed-size `char[]` buffers.
//!
//! The port keeps the buffers and their bounds, because the method has
//! reachable faults the JVM reports: the copy loop advances by the length of
//! the *last decomposed* code point (`cp` is not refreshed for code units
//! below U+00C0), so a supplementary character followed by an odd run of
//! ASCII steps past the end; a copy that would not fit is skipped while the
//! index still advances; `mergeOrdered` writes a starter into the
//! decomposition array at a destination index. Each is reproduced as the
//! exception the JVM throws.

use super::super::super::error::JavaException;
use super::super::super::jdk_character::{
    code_point_at, is_high_surrogate, is_low_surrogate, push_code_point,
};
use super::decomposition::{canonical_decomposition, combining_class};

/// `NormalizerImpl.MIN_CCC_LCCC_CP`.
const MIN_COMBINING_CODE_POINT: u16 = 0x300;
/// The quick-check bound: code units below it are copied unchanged.
const MIN_NO_MAYBE: u16 = 0xc0;

/// `array[index]` with the JVM's bounds check.
fn load(array: &[u16], index: usize) -> Result<u16, JavaException> {
    array
        .get(index)
        .copied()
        .ok_or_else(|| out_of_bounds(index, array.len()))
}

/// `array[index] = value` with the JVM's bounds check.
fn store(array: &mut [u16], index: usize, value: u16) -> Result<(), JavaException> {
    let length = array.len();
    let slot = array
        .get_mut(index)
        .ok_or_else(|| out_of_bounds(index, length))?;
    *slot = value;
    Ok(())
}

/// The `ArrayIndexOutOfBoundsException` of an array access.
fn out_of_bounds(index: usize, length: usize) -> JavaException {
    JavaException::array_index_out_of_bounds(format!(
        "Index {index} out of bounds for length {length}"
    ))
}

/// `needSingleQuotation(c)`: rule syntax and white space.
fn needs_single_quotation(unit: u16) -> bool {
    matches!(unit, 0x09..=0x0d | 0x20..=0x2f | 0x3a..=0x40 | 0x5b..=0x60 | 0x7b..=0x7e)
}

/// `UCharacter.getCombiningClass` of one unit.
fn unit_class(unit: u16) -> u8 {
    combining_class(u32::from(unit))
}

/// `PrevArgs` with `getPrevCC`.
struct Previous {
    /// `current`: the index after the unit to read.
    current: usize,
    /// `start`: the lower bound.
    start: usize,
}

impl Previous {
    /// `getPrevCC(args)`.
    fn class(&mut self, source: &[u16]) -> Result<u8, JavaException> {
        self.current = self.current.wrapping_sub(1);
        let first = load(source, self.current)?;
        if first < MIN_COMBINING_CODE_POINT || is_high_surrogate(first) {
            return Ok(0);
        }
        if !is_low_surrogate(first) {
            return Ok(unit_class(first));
        }
        if self.current != self.start {
            let lead = load(source, self.current - 1)?;
            if is_high_surrogate(lead) {
                self.current -= 1;
                return Ok(combining_class(pair(lead, first)));
            }
        }
        Ok(0)
    }
}

/// `NextCCArgs` with `getNextCC`.
struct Next {
    /// `next`: the index of the unit to read.
    position: usize,
    /// `limit`.
    limit: usize,
    /// `c1`.
    first: u16,
    /// `c2`, or 0.
    second: u16,
}

impl Next {
    /// `getNextCC(args)`.
    fn class(&mut self, source: &[u16]) -> Result<u8, JavaException> {
        self.first = load(source, self.position)?;
        self.position += 1;
        self.second = 0;
        if is_low_surrogate(self.first) {
            return Ok(0);
        }
        if !is_high_surrogate(self.first) {
            return Ok(unit_class(self.first));
        }
        if self.position != self.limit {
            let trail = load(source, self.position)?;
            if is_low_surrogate(trail) {
                self.second = trail;
                self.position += 1;
                return Ok(combining_class(pair(self.first, trail)));
            }
        }
        self.second = 0;
        Ok(0)
    }
}

/// `Character.toCodePoint(high, low)`.
fn pair(high: u16, low: u16) -> u32 {
    0x1_0000 + ((u32::from(high) - 0xd800) << 10) + (u32::from(low) - 0xdc00)
}

/// `insertOrdered`: bubble-inserts `(first, second)` with class `class` into
/// the canonically ordered `source[start..current]`; returns the trailing
/// class.
fn insert_ordered(
    source: &mut [u16],
    start: usize,
    mut current: usize,
    end: usize,
    unit: (u16, u16),
    class: u8,
) -> Result<u8, JavaException> {
    let mut trailing = class;
    if start < current && class != 0 {
        let mut previous = Previous { current, start };
        let mut previous_class = previous.class(source)?;
        let mut before = previous.current;
        if class < previous_class {
            trailing = previous_class;
            let mut back = before;
            while start < before {
                previous_class = previous.class(source)?;
                before = previous.current;
                if class >= previous_class {
                    break;
                }
                back = before;
            }
            let mut write = end;
            loop {
                write -= 1;
                current -= 1;
                let moved = load(source, current)?;
                store(source, write, moved)?;
                if back == current {
                    break;
                }
            }
        }
    }
    store(source, current, unit.0)?;
    if unit.1 != 0 {
        store(source, current + 1, unit.1)?;
    }
    Ok(trailing)
}

/// `mergeOrdered(source, start, current, data, 0, limit)` for a
/// decomposition `data` that is never adjacent to the destination.
fn merge_ordered(
    source: &mut [u16],
    start: usize,
    mut current: usize,
    data: &mut [u16],
    limit: usize,
) -> Result<u8, JavaException> {
    let mut trailing = 0;
    let mut next = Next {
        position: 0,
        limit,
        first: 0,
        second: 0,
    };
    if start != current {
        while next.position < next.limit {
            let class = next.class(data)?;
            if class == 0 {
                trailing = 0;
                store(data, current, next.first)?;
                current += 1;
                if next.second != 0 {
                    store(data, current, next.second)?;
                    current += 1;
                }
                break;
            }
            let end = current + if next.second == 0 { 1 } else { 2 };
            trailing = insert_ordered(
                source,
                start,
                current,
                end,
                (next.first, next.second),
                class,
            )?;
            current = end;
        }
    }
    if next.position == next.limit {
        return Ok(trailing);
    }
    loop {
        let unit = load(data, next.position)?;
        store(source, current, unit)?;
        current += 1;
        next.position += 1;
        if next.position == next.limit {
            break;
        }
    }
    let mut previous = Previous { current, start };
    previous.class(data)
}

/// The decomposition of one code point as `p` / `(c1, c2)` and its lead and
/// trail classes.
struct Decomposed {
    /// The units, or `None` for the single-unit fast path.
    units: Option<Vec<u16>>,
    /// `(c1, c2)` for the fast path.
    single: (u16, u16),
    /// `length`: the units written.
    length: usize,
    /// `cc`: the first code point's class.
    lead_class: u8,
    /// `trailCC`: the class read at the last code point's index.
    trail_class: u8,
}

/// The writer's state across code points.
struct Writer {
    /// `dest`.
    destination: Vec<u16>,
    /// `destIndex`, which may pass the end.
    index: usize,
    /// `reorderStartIndex`.
    reorder_start: usize,
    /// `prevCC`.
    previous_class: u8,
}

impl Writer {
    /// Appends one decomposed code point.
    fn append(&mut self, decomposed: &Decomposed) -> Result<(), JavaException> {
        if self.index + decomposed.length * 3 >= self.destination.len() {
            if self.index > self.destination.len() {
                return Err(JavaException::array_index_out_of_bounds(format!(
                    "arraycopy: last source index {} out of bounds for char[{}]",
                    self.index,
                    self.destination.len()
                )));
            }
            let length = self.destination.len() * 2;
            self.destination.resize(length, 0);
        }
        let split = self.index;
        let trailing = match decomposed.units.clone() {
            None => self.append_single(decomposed, split)?,
            Some(mut units) => self.append_units(decomposed, &mut units, split)?,
        };
        self.previous_class = trailing;
        if trailing == 0 {
            self.reorder_start = self.index;
        }
        Ok(())
    }

    /// The fast path: one code point (one or two units).
    fn append_single(
        &mut self,
        decomposed: &Decomposed,
        split: usize,
    ) -> Result<u8, JavaException> {
        let (first, second) = decomposed.single;
        if needs_single_quotation(first) {
            for unit in [u16::from(b'\''), first, u16::from(b'\'')] {
                self.push(unit)?;
            }
            return Ok(0);
        }
        if decomposed.lead_class != 0 && decomposed.lead_class < self.previous_class {
            self.index += decomposed.length;
            return insert_ordered(
                &mut self.destination,
                self.reorder_start,
                split,
                self.index,
                (first, second),
                decomposed.lead_class,
            );
        }
        self.push(first)?;
        if second != 0 {
            self.push(second)?;
        }
        Ok(decomposed.trail_class)
    }

    /// The general path: a decomposition of several code points.
    fn append_units(
        &mut self,
        decomposed: &Decomposed,
        units: &mut [u16],
        split: usize,
    ) -> Result<u8, JavaException> {
        if needs_single_quotation(units[0]) {
            for unit in [u16::from(b'\''), units[0], u16::from(b'\'')] {
                self.push(unit)?;
            }
            for &unit in &units[1..decomposed.length] {
                self.push(unit)?;
            }
            return Ok(decomposed.trail_class);
        }
        if decomposed.lead_class != 0 && decomposed.lead_class < self.previous_class {
            self.index += decomposed.length;
            return merge_ordered(
                &mut self.destination,
                self.reorder_start,
                split,
                units,
                decomposed.length,
            );
        }
        for &unit in &units[..decomposed.length] {
            self.push(unit)?;
        }
        Ok(decomposed.trail_class)
    }

    /// `dest[destIndex++] = unit`.
    fn push(&mut self, unit: u16) -> Result<(), JavaException> {
        store(&mut self.destination, self.index, unit)?;
        self.index += 1;
        Ok(())
    }
}

/// Describes the decomposition of `point` (read at a unit `first`, a
/// supplementary trail `second` or 0).
fn describe(point: u32, first: u16, second: u16, decomposition: Option<Vec<u32>>) -> Decomposed {
    let surrogate = point < 0x1_0000 && (is_high_surrogate(first) || is_low_surrogate(first));
    let decomposition = if surrogate { None } else { decomposition };
    let Some(points) = decomposition else {
        let class = combining_class(point);
        return Decomposed {
            units: None,
            single: (first, second),
            length: if point < 0x1_0000 { 1 } else { 2 },
            lead_class: class,
            trail_class: class,
        };
    };
    let mut units = Vec::with_capacity(points.len() * 2);
    for &decomposed in &points {
        push_code_point(&mut units, decomposed);
    }
    // `trailCC = getCombiningClass(norm.codePointAt(cpNum - 1))`: a code point
    // count used as a char index.
    let trail_point = code_point_at(&units, points.len() - 1, units.len());
    let lead_class = combining_class(points[0]);
    let trail_class = combining_class(trail_point);
    if units.len() == 1 {
        return Decomposed {
            single: (units[0], 0),
            units: None,
            length: 1,
            lead_class,
            trail_class,
        };
    }
    Decomposed {
        length: units.len(),
        single: (0, 0),
        units: Some(units),
        lead_class,
        trail_class,
    }
}

/// `NormalizerImpl.canonicalDecomposeWithSingleQuotation(string)`.
pub(crate) fn canonical_decompose_with_single_quotation(
    source: &[u16],
) -> Result<Vec<u16>, JavaException> {
    let limit = source.len();
    let mut writer = Writer {
        destination: vec![0; limit * 3],
        index: 0,
        reorder_start: 0,
        previous_class: 0,
    };
    let mut at = 0;
    let mut point: u32 = 0;
    loop {
        let copy_start = at;
        let mut decomposition = None;
        while at != limit {
            let unit = load(source, at)?;
            if unit >= MIN_NO_MAYBE {
                point = code_point_at(source, at, limit);
                decomposition = canonical_decomposition(point);
                if decomposition.is_some() && !(0xac00..=0xd7a3).contains(&unit) {
                    break;
                }
            }
            writer.previous_class = 0;
            at += if point < 0x1_0000 { 1 } else { 2 };
        }
        if at != copy_start {
            let length = at - copy_start;
            if writer.index + length <= writer.destination.len() {
                writer.destination[writer.index..writer.index + length]
                    .copy_from_slice(&source[copy_start..at]);
            }
            writer.index += length;
            writer.reorder_start = writer.index;
        }
        if at == limit {
            break;
        }
        let first = source[at];
        at += if point < 0x1_0000 { 1 } else { 2 };
        let second = if point < 0x1_0000 { 0 } else { source[at - 1] };
        writer.append(&describe(point, first, second, decomposition))?;
    }
    let length = writer.destination.len();
    if writer.index > length {
        return Err(JavaException::string_index_out_of_bounds(format!(
            "Range [0, 0 + {}) out of bounds for length {length}",
            writer.index
        )));
    }
    writer.destination.truncate(writer.index);
    Ok(writer.destination)
}
