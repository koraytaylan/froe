//! The canonical decomposition `RuleBasedCollator` applies to a rule string
//! before it parses it, with the pinned JDK's quirks and failures.
//!
//! Spec: `docs/clean-room/spec-java-collator.md` §5.1 and
//! `docs/clean-room/questions/wp9.md`. Fitted black-box to the probes in
//! `tests/fixtures/clean-room/wp9-collator/`; written clean-room, no JDK or
//! prior-port source consulted.
//!
//! The observed behaviour:
//!
//! * A unit below U+00C0 is copied as it is, and the scan then advances by
//!   the width of the last code point decomposed (1, or 2 after a
//!   supplementary one). After a supplementary code point the unit after an
//!   ASCII one is therefore copied unexamined; a step past the end throws
//!   `ArrayIndexOutOfBoundsException: Index n+1 out of bounds for length n`.
//! * A code point at or above U+00C0 with no canonical decomposition (a
//!   Hangul syllable counts as one) is copied, and fences off what is before
//!   it from reordering.
//! * A decomposition whose first unit is ASCII rule syntax is written quoted:
//!   `'` that unit `'`, then the rest.
//! * Otherwise the decomposition's code points are appended with a canonical
//!   insertion sort that stops at the fence. A supplementary code point whose
//!   decomposition is a single step is copied as a block instead.
//! * The output lives in a buffer of three units per input unit that only
//!   the decomposing paths grow: when a decomposition of `k` units starts at
//!   `at` with `at + 3k >= capacity`, the buffer grows (and the copy fails
//!   with `arraycopy: last source index at out of bounds for char[capacity]`
//!   when the plain copies already overran it). Output past an ungrown
//!   buffer ends in `StringIndexOutOfBoundsException: Range [0, 0 + length)
//!   out of bounds for length capacity`.

use super::super::super::error::JavaException;
use super::decomposition::{canonical_decomposition, combining_class};
use super::rules::is_syntax_quoted;
use crate::java::unicode::push_utf16;

/// The pre-normalised rules, or the JDK's failure.
pub(super) fn prenormalize(source: &[u16]) -> Result<Vec<u16>, JavaException> {
    let length = source.len();
    let mut output = Output {
        units: Vec::with_capacity(length * 2),
        fence: 0,
        last_class: 0,
    };
    let mut capacity = 3 * length;
    let mut at = 0;
    let mut step = 1;
    while at != length {
        if at > length {
            return Err(JavaException::array_index_out_of_bounds(format!(
                "Index {at} out of bounds for length {length}"
            )));
        }
        let unit = source[at];
        if unit < 0xc0 {
            output.copy(&[unit]);
            if step == 2 && at + 1 < length {
                output.copy(&[source[at + 1]]);
            }
            at += step;
            continue;
        }
        let (point, width) = code_point_at(source, at);
        if let Some(decomposition) = decomposition_of(point) {
            let mut units = Vec::with_capacity(decomposition.len() * 2);
            for &part in &decomposition {
                push_utf16(&mut units, part);
            }
            let before = output.units.len();
            if before + 3 * units.len() >= capacity {
                if before > capacity {
                    return Err(JavaException::array_index_out_of_bounds(format!(
                        "arraycopy: last source index {before} out of bounds for char[{capacity}]"
                    )));
                }
                capacity = capacity * 2 + 3 * units.len();
            }
            if is_syntax_quoted(units[0]) {
                let mut quoted = vec![0x27, units[0], 0x27];
                quoted.extend_from_slice(&units[1..]);
                output.copy(&quoted);
            } else if point > 0xffff && decomposition.len() < 3 {
                output.copy(&units);
            } else {
                for &part in &decomposition {
                    output.mark(part);
                }
            }
        } else {
            output.copy(&source[at..at + width]);
        }
        step = width;
        at += width;
    }
    if output.units.len() > capacity {
        return Err(JavaException::string_index_out_of_bounds(format!(
            "Range [0, 0 + {}) out of bounds for length {capacity}",
            output.units.len()
        )));
    }
    Ok(output.units)
}

/// The canonical decomposition the pre-normaliser applies: none for Hangul
/// syllables and unpaired surrogates.
fn decomposition_of(point: u32) -> Option<Vec<u32>> {
    if (0xac00..=0xd7a3).contains(&point) || (0xd800..=0xdfff).contains(&point) {
        return None;
    }
    canonical_decomposition(point)
}

/// The code point at `at` and its width in units (an unpaired surrogate is
/// its own value).
pub(super) fn code_point_at(source: &[u16], at: usize) -> (u32, usize) {
    let unit = source[at];
    if (0xd800..0xdc00).contains(&unit)
        && let Some(&low) = source.get(at + 1)
        && (0xdc00..0xe000).contains(&low)
    {
        let point = 0x10000 + ((u32::from(unit) - 0xd800) << 10) + (u32::from(low) - 0xdc00);
        return (point, 2);
    }
    (u32::from(unit), 1)
}

/// The pre-normaliser's output and its reordering state.
struct Output {
    /// The units written.
    units: Vec<u16>,
    /// Reordering never moves a mark before this index.
    fence: usize,
    /// The combining class of the last mark appended in order.
    last_class: u8,
}

impl Output {
    /// Appends `units` unexamined and fences them off.
    fn copy(&mut self, units: &[u16]) {
        self.units.extend_from_slice(units);
        self.fence = self.units.len();
        self.last_class = 0;
    }

    /// Appends one code point of a decomposition, sorted by combining class.
    fn mark(&mut self, point: u32) {
        let mut encoded = Vec::with_capacity(2);
        push_utf16(&mut encoded, point);
        let class = combining_class(point);
        if class == 0 || class >= self.last_class {
            self.units.extend_from_slice(&encoded);
            self.last_class = class;
            return;
        }
        let mut position = self.units.len();
        while position > self.fence {
            let (previous, width) = point_before(&self.units, position);
            if combining_class(previous) <= class {
                break;
            }
            position -= width;
        }
        self.units.splice(position..position, encoded);
    }
}

/// The code point that ends just before `end`, and its width.
fn point_before(units: &[u16], end: usize) -> (u32, usize) {
    let low = units[end - 1];
    if end >= 2 && (0xdc00..0xe000).contains(&low) {
        let high = units[end - 2];
        if (0xd800..0xdc00).contains(&high) {
            return (
                0x10000 + ((u32::from(high) - 0xd800) << 10) + (u32::from(low) - 0xdc00),
                2,
            );
        }
    }
    (u32::from(low), 1)
}
