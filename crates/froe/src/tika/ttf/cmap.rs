//! fontbox's `CmapTable.read` and `CmapSubtable.initSubtable`: only the
//! conditions under which a subtable read throws. The mapping loops never
//! fail but on the bounds checked here, so they are not run.
//!
//! Many directory records may point at the same subtable, or at subtables
//! whose groups overlap, which fontbox reads again each time. A subtable's
//! outcome is a function of its offset (it seeks there and reads only the
//! immutable font data), so the port reads each offset once; and whether
//! a format 8, 12 or 13 group ends the loop depends only on its bytes, so
//! the port finds the first such group of a run once per stretch of data
//! ([`Groups`]). Both give fontbox's outcome without its repeated work.

use std::collections::{BTreeMap, HashMap};

use super::data::{Data, OBJECT, array, fail};
use super::font::{Entry, Font};
use crate::tika::sink::Step;

/// The bytes of a format 8, 12 or 13 group: first code, end code, glyph.
const GROUP: u64 = 12;

/// For one subtable format, the groups known to end the loop: each key
/// `(position % GROUP, start)` maps to the first position at or after
/// `start`, in steps of [`GROUP`], whose group ends the loop (a failing
/// check, format 13's `break`, or the end of the data).
#[derive(Default)]
struct Groups {
    stops: BTreeMap<(u64, u64), u64>,
}

impl Groups {
    /// The first group at or after `start` that ends the loop, by
    /// `ends(position)`.
    fn first_stop(&mut self, start: u64, mut ends: impl FnMut(u64) -> bool) -> u64 {
        let chain = start % GROUP;
        if let Some((_, &stop)) = self.stops.range((chain, 0)..=(chain, start)).next_back()
            && stop >= start
        {
            return stop;
        }
        let mut position = start;
        let stop = loop {
            if let Some(&stop) = self.stops.get(&(chain, position)) {
                break stop;
            }
            if ends(position) {
                break position;
            }
            position += GROUP;
        };
        self.stops.insert((chain, start), stop);
        stop
    }
}

/// What `CmapTable.read` learns as it goes.
#[derive(Default)]
struct Memo {
    /// Subtable outcomes, and the heap their maps hold, by absolute offset.
    outcomes: HashMap<u64, (Step, u64)>,
    /// The groups of formats 8, 12 and 13.
    groups: [Groups; 3],
}

/// `CmapTable.read`: a `CmapSubtable` (with its `HashMap`) per record,
/// then each record's subtable, which keeps its own maps. Of those the
/// port counts the glyph arrays (`int[numGlyphs]` for most formats) and
/// the format 0 and 6 entries, whose number the header gives.
pub(super) fn read(font: &mut Font<'_, '_>, entry: Entry) -> Step {
    font.data.u16()?;
    let count = font.data.u16()?;
    let mut offsets = Vec::new();
    for _ in 0..count {
        font.data.take(4)?;
        offsets.push(font.data.u32()?);
    }
    font.data
        .retain(array(u64::from(count), 4) + u64::from(count) * (OBJECT + MAP))?;
    let glyphs = u64::from(font.glyph_count()?);
    let mut memo = Memo::default();
    for offset in offsets {
        let at = entry.offset + offset;
        if let Some((outcome, retained)) = memo.outcomes.get(&at) {
            let (outcome, retained) = (outcome.clone(), *retained);
            font.data.retain(retained)?;
            outcome?;
            continue;
        }
        let before = font.data.retained;
        let outcome = font
            .data
            .seek(at as i64)
            .and_then(|()| subtable(&mut font.data, &mut memo.groups, glyphs));
        let retained = font.data.retained - before;
        memo.outcomes.insert(at, (outcome.clone(), retained));
        outcome?;
    }
    Ok(())
}

/// An empty `HashMap`.
const MAP: u64 = 48;

/// A `HashMap` entry (`Node`).
const ENTRY: u64 = 32;

/// A big-endian unsigned int at `position`, if the data holds it.
fn u32_at(data: &Data<'_>, position: u64) -> Option<u64> {
    let start = usize::try_from(position).ok()?;
    let bytes = data.bytes.get(start..start.checked_add(4)?)?;
    Some(u64::from(u32::from_be_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3],
    ])))
}

/// A group's three values, `None` where the data runs out.
fn group_at(data: &Data<'_>, position: u64) -> Option<(u64, u64, u64)> {
    Some((
        u32_at(data, position)?,
        u32_at(data, position + 4)?,
        u32_at(data, position + 8)?,
    ))
}

/// `initSubtable`.
fn subtable(data: &mut Data<'_>, groups: &mut [Groups; 3], glyphs: u64) -> Step {
    let format = data.u16()?;
    if format < 8 {
        data.take(4)?;
    } else {
        data.take(10)?;
    }
    match format {
        0 => {
            data.take(256)?;
            data.retain(array(256, 4) + 256 * ENTRY)
        }
        2 => format2(data, glyphs),
        4 => format4(data),
        6 => {
            data.u16()?;
            let entries = data.u16()?;
            data.take(2 * u64::from(entries))?;
            data.retain(u64::from(entries) * ENTRY)
        }
        8 => {
            // `readUnsignedByteArray(8192)` never fails; then the count.
            data.position = (data.position + 8192).min(data.size().max(data.position));
            let count = data.u32()?;
            if count > 65536 {
                return fail("CMap ( Subtype8 ) is invalid");
            }
            data.retain(array(glyphs, 4))?;
            if glyphs == 0 {
                return Ok(());
            }
            let check = |(first, end, start): (u64, u64, u64)| {
                first > end || end >= 65536 || start + (end - first) >= glyphs
            };
            run_groups(
                data,
                &mut groups[0],
                count,
                |data, position| match group_at(data, position) {
                    None => Some(fail("premature EOF")),
                    Some(group) if check(group) => Some(fail("invalid cmap format 8 group")),
                    Some(_) => None,
                },
            )
        }
        10 => {
            let start = data.u32()?;
            let count = data.u32()?;
            let last = start + count;
            if count > i32::MAX as u64
                || start > 0x10_FFFF
                || last > 0x10_FFFF
                || (0xD800..=0xDFFF).contains(&last)
            {
                return fail("Invalid character codes");
            }
            Ok(())
        }
        12 | 13 => {
            let count = data.u32()?;
            data.retain(array(glyphs, 4))?;
            if glyphs == 0 {
                return Ok(());
            }
            let index = if format == 12 { 1 } else { 2 };
            run_groups(data, &mut groups[index], count, |data, position| {
                let Some((first, end, glyph)) = group_at(data, position) else {
                    return Some(fail("premature EOF"));
                };
                if format == 13 && glyph > glyphs {
                    return Some(Ok(()));
                }
                let surrogate = |code: u64| (0xD800..=0xDFFF).contains(&code);
                if first > 0x10_FFFF || surrogate(first) {
                    return Some(fail("Invalid character code"));
                }
                if end > 0 && end < first || end > 0x10_FFFF || surrogate(end) {
                    return Some(fail("Invalid character code"));
                }
                if format == 13 && glyph == glyphs && end >= first {
                    return Some(fail("ArrayIndexOutOfBoundsException in cmap format 13"));
                }
                None
            })
        }
        14 => Ok(()),
        _ => fail("Unknown cmap format"),
    }
}

/// The loop over `count` groups from the stream position: the outcome of
/// the first group that ends it (`end` answers `Some` for one), or `Ok`
/// when the count runs out first.
fn run_groups(
    data: &Data<'_>,
    groups: &mut Groups,
    count: u64,
    end: impl Fn(&Data<'_>, u64) -> Option<Step>,
) -> Step {
    let start = data.position;
    let stop = groups.first_stop(start, |position| end(data, position).is_some());
    if (stop - start) / GROUP >= count {
        return Ok(());
    }
    end(data, stop).unwrap_or(Ok(()))
}

/// Format 2: the subheaders' glyph reads.
fn format2(data: &mut Data<'_>, glyphs: u64) -> Step {
    let mut max = 0;
    for _ in 0..256 {
        max = max.max(data.u16()? / 8);
    }
    let mut headers = Vec::new();
    for index in 0..=max {
        data.u16()?;
        let entries = data.u16()?;
        data.take(2)?;
        let range = i64::from(data.u16()?) - i64::from(max - index) * 8 - 2;
        headers.push((entries, range));
    }
    let start = data.position as i64;
    data.retain(array(glyphs, 4))?;
    if glyphs == 0 {
        return Ok(());
    }
    for (entries, range) in headers {
        data.seek(start + range)?;
        data.take(2 * u64::from(entries))?;
    }
    Ok(())
}

/// Format 4: the glyph reads of segments with a range offset.
fn format4(data: &mut Data<'_>) -> Step {
    let segments = u64::from(data.u16()? / 2);
    data.take(6)?;
    let ends = data.take(2 * segments)?;
    data.u16()?;
    let starts = data.take(2 * segments)?;
    data.take(2 * segments)?;
    let ranges_at = data.position;
    let ranges = data.take(2 * segments)?;
    let at = |bytes: &[u8], index: usize| {
        u64::from(u16::from_be_bytes([bytes[2 * index], bytes[2 * index + 1]]))
    };
    for index in 0..segments as usize {
        let (start, end, range) = (at(starts, index), at(ends, index), at(ranges, index));
        if start == 65535 || end == 65535 || start > end || range == 0 {
            continue;
        }
        // The glyph reads go up from the segment's offset; the last
        // decides.
        let last = ranges_at + 2 * index as u64 + range + 2 * (end - start);
        if last + 2 > data.size() {
            return fail("EOF in cmap format 4");
        }
    }
    Ok(())
}
