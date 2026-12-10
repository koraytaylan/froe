//! fontbox's `CmapTable.read` and `CmapSubtable.initSubtable`: the
//! conditions under which a subtable read throws, and a lower bound of the
//! heap the subtables keep.
//!
//! Many directory records may point at the same subtable, or at subtables
//! whose groups overlap, which fontbox reads, and keeps, again each time.
//! A subtable's outcome and the objects it makes are a function of its
//! offset (it seeks there and reads only the immutable font data), so the
//! port reads each offset once and counts its objects again for each
//! repeat; and whether a format 8, 12 or 13 group ends the loop depends
//! only on its bytes, so the port finds the first such group of a run once
//! per stretch of data ([`Groups`]).
//!
//! The heap counted per subtable (JDK 21, compressed references): the
//! `CmapSubtable` with its `HashMap`s, the glyph arrays it allocates, and
//! `characterCodeToGlyphId`'s table and entries: a `Node` per distinct
//! character code and the boxed key of a code outside `Integer`'s cache.
//! Left out, which keeps it a lower bound: the boxed glyph values, the
//! lists of glyphs with several codes, the codes of a group that throws,
//! and the codes of a group or code whose bytes an earlier subtable of the
//! table already read (overlapping subtables, format 2 and 4 codes read
//! again).

use std::collections::{BTreeMap, HashMap};

use super::data::{Data, OBJECT, array, fail};
use super::font::{Entry, Font};
use crate::tika::sink::Step;

/// The bytes of a format 8, 12 or 13 group: first code, end code, glyph.
const GROUP: u64 = 12;

/// An empty `HashMap`.
const MAP: u64 = 48;

/// A `HashMap.Node`: header, hash, key, value, next.
const ENTRY: u64 = 32;

/// An `Integer` outside the `Integer.valueOf` cache.
const INTEGER: u64 = 16;

/// For one subtable format, the groups known to end the loop: each key
/// `(position % GROUP, start)` maps to the first position at or after
/// `start`, in steps of [`GROUP`], whose group ends the loop (a failing
/// check, format 13's `break`, or the end of the data).
#[derive(Default)]
struct Groups {
    stops: BTreeMap<(u64, u64), u64>,
    /// The runs of groups whose codes a subtable has counted: disjoint
    /// `[start, end)` byte ranges by `(position % GROUP, start)`.
    counted: BTreeMap<(u64, u64), u64>,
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

    /// Marks the groups `[start, end)` counted; the runs of them that were
    /// not.
    fn uncounted(&mut self, start: u64, end: u64) -> Vec<(u64, u64)> {
        let chain = start % GROUP;
        let (mut from, mut to, mut cursor) = (start, end, start);
        let before = self.counted.range((chain, 0)..(chain, start)).next_back();
        if let Some((&key, &stop)) = before
            && stop >= start
        {
            self.counted.remove(&key);
            from = key.1;
            cursor = stop;
            to = to.max(stop);
        }
        let inside: Vec<(u64, u64)> = self
            .counted
            .range((chain, start)..=(chain, end))
            .map(|(&(_, first), &stop)| (first, stop))
            .collect();
        let mut gaps = Vec::new();
        for (first, stop) in inside {
            self.counted.remove(&(chain, first));
            if first > cursor {
                gaps.push((cursor, first));
            }
            cursor = cursor.max(stop);
            to = to.max(stop);
        }
        if cursor < end {
            gaps.push((cursor, end));
        }
        self.counted.insert((chain, from), to);
        gaps
    }
}

/// What `CmapTable.read` learns as it goes.
#[derive(Default)]
struct Memo {
    /// Subtable outcomes, and the heap their objects keep, by absolute
    /// offset.
    outcomes: HashMap<u64, (Step, u64)>,
    /// The groups of formats 8, 12 and 13.
    groups: [Groups; 3],
}

/// `CmapTable.read`: a `CmapSubtable` (with its `HashMap`) per record,
/// then each record's subtable.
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
        let retained = font.data.retained.saturating_sub(before);
        memo.outcomes.insert(at, (outcome.clone(), retained));
        outcome?;
    }
    Ok(())
}

/// A set of character codes, a bit each.
#[derive(Default)]
struct Codes {
    bits: Vec<u64>,
    count: u64,
}

impl Codes {
    /// Adds the codes `first..=last`, calling `each` with the bits of a
    /// word (`word`) that were not in the set.
    fn add(&mut self, first: u64, last: u64, mut each: impl FnMut(u64, u64)) {
        let mut code = first;
        while code <= last {
            let word = code / 64;
            let low = code % 64;
            let high = (last - word * 64).min(63);
            let mask = (u64::MAX >> (63 - high)) & (u64::MAX << low);
            let index = word as usize;
            if self.bits.len() <= index {
                self.bits.resize(index + 1, 0);
            }
            let new = mask & !self.bits[index];
            self.bits[index] |= new;
            self.count += u64::from(new.count_ones());
            if new != 0 {
                each(word, new);
            }
            code = (word + 1) * 64;
        }
    }

    /// `characterCodeToGlyphId.put` of the codes `first..=last`: the heap
    /// of the entries the new codes make.
    fn put(&mut self, first: u64, last: u64) -> u64 {
        let mut heap = 0;
        self.add(first, last, |word, new| {
            heap += u64::from(new.count_ones()) * ENTRY;
            // Codes below 128 box to `Integer`'s cache.
            if word >= 2 {
                heap += u64::from(new.count_ones()) * INTEGER;
            }
        });
        heap
    }

    /// Adds the codes `first..=last`, calling `each` with every code that
    /// was not in the set.
    fn each_new(&mut self, first: u64, last: u64, mut each: impl FnMut(u64)) {
        self.add(first, last, |word, mut new| {
            while new != 0 {
                each(word * 64 + u64::from(new.trailing_zeros()));
                new &= new - 1;
            }
        });
    }

    /// The table of `new HashMap(initial)` once it holds the codes: none
    /// before the first put, then `tableSizeFor(initial)` slots, doubled
    /// while the size passes three quarters of them.
    fn table(&self, initial: u64) -> u64 {
        if self.count == 0 {
            return 0;
        }
        let mut capacity = initial.max(1).next_power_of_two();
        while self.count > capacity * 3 / 4 {
            capacity *= 2;
        }
        array(capacity, 4)
    }
}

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

/// A big-endian unsigned short of `bytes` at `index` shorts.
fn short(bytes: &[u8], index: u64) -> u64 {
    let at = 2 * index as usize;
    u64::from(u16::from_be_bytes([bytes[at], bytes[at + 1]]))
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
            let mut codes = Codes::default();
            let entries = codes.put(0, 255);
            data.retain(array(256, 4) + MAP + entries + codes.table(256))
        }
        2 => format2(data, glyphs),
        4 => format4(data, glyphs),
        6 => format6(data, glyphs),
        8 => {
            // `readUnsignedByteArray(8192)` never fails; then the count.
            data.position = (data.position + 8192).min(data.size().max(data.position));
            let count = data.u32()?;
            if count > 65536 {
                return fail("CMap ( Subtype8 ) is invalid");
            }
            data.retain(array(glyphs, 4) + MAP)?;
            if glyphs == 0 {
                return Ok(());
            }
            let check = |(first, end, start): (u64, u64, u64)| {
                first > end || end >= 65536 || start + (end - first) >= glyphs
            };
            let ends = |data: &Data<'_>, position| match group_at(data, position) {
                None => Some(fail("premature EOF")),
                Some(group) if check(group) => Some(fail("invalid cmap format 8 group")),
                Some(_) => None,
            };
            // Every group that does not throw puts its codes (the
            // `is32` conversion gives back the code itself).
            let puts =
                |codes: &mut Codes, (first, end, _): (u64, u64, u64)| (codes.put(first, end), 0);
            run_groups(data, &mut groups[0], count, glyphs, ends, puts).map(|_| ())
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
            data.retain(array(glyphs, 4) + MAP)?;
            if glyphs == 0 {
                return Ok(());
            }
            let index = if format == 12 { 1 } else { 2 };
            let ends = |data: &Data<'_>, position| {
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
            };
            let puts = |codes: &mut Codes, (first, end, glyph): (u64, u64, u64)| {
                if end < first {
                    return (0, 0);
                }
                if format == 13 {
                    return (codes.put(first, end), 0);
                }
                // Format 12 leaves a group at its first glyph past the
                // font's.
                if glyph >= glyphs {
                    return (0, 0);
                }
                let last = end.min(first + (glyphs - 1 - glyph));
                (codes.put(first, last), glyph + (last - first) + 1)
            };
            let top = run_groups(data, &mut groups[index], count, glyphs, ends, puts)?;
            if format == 12 {
                // `buildGlyphIdToCharacterCodeLookup(maxGlyphId)` replaces
                // the glyph array.
                data.retain(array(top.max(1), 4))?;
                data.release(array(glyphs, 4));
            }
            Ok(())
        }
        14 => Ok(()),
        _ => fail("Unknown cmap format"),
    }
}

/// The loop over `count` groups from the stream position: the outcome of
/// the first group that ends it (`ends` answers `Some` for one), or `Ok`
/// with one past the largest glyph the groups put (as `puts` answers it,
/// with the heap of their entries) when the count runs out first.
fn run_groups(
    data: &mut Data<'_>,
    groups: &mut Groups,
    count: u64,
    glyphs: u64,
    ends: impl Fn(&Data<'_>, u64) -> Option<Step>,
    mut puts: impl FnMut(&mut Codes, (u64, u64, u64)) -> (u64, u64),
) -> Step<u64> {
    let start = data.position;
    let stop = groups.first_stop(start, |position| ends(data, position).is_some());
    let read = ((stop - start) / GROUP).min(count);
    let mut codes = Codes::default();
    let (mut heap, mut top) = (0, 0);
    let runs = if read == 0 {
        Vec::new()
    } else {
        groups.uncounted(start, start + read * GROUP)
    };
    for (first, end) in runs {
        for position in (first..end).step_by(GROUP as usize) {
            if let Some(group) = group_at(data, position) {
                let (entries, past) = puts(&mut codes, group);
                heap += entries;
                top = top.max(past);
            }
        }
    }
    data.retain(heap + codes.table(glyphs))?;
    if read < count {
        ends(data, stop).unwrap_or(Ok(()))?;
    }
    Ok(top)
}

/// Format 2: the subheaders, then each one's glyph reads, a code put for
/// each glyph inside the font.
fn format2(data: &mut Data<'_>, glyphs: u64) -> Step {
    let mut max = 0;
    for _ in 0..256 {
        max = max.max(data.u16()? / 8);
    }
    let mut headers = Vec::new();
    for index in 0..=max {
        let first = u64::from(data.u16()?);
        let entries = u64::from(data.u16()?);
        let delta = i64::from(data.i16()?);
        let range = i64::from(data.u16()?) - i64::from(max - index) * 8 - 2;
        headers.push((first, entries, delta, range));
    }
    let start = data.position as i64;
    data.retain(array(glyphs, 4) + MAP)?;
    if glyphs == 0 {
        return Ok(());
    }
    let (mut read, mut codes) = (Codes::default(), Codes::default());
    for (index, (first, entries, delta, range)) in headers.into_iter().enumerate() {
        data.seek(start + range)?;
        let values = data.take(2 * entries)?;
        if entries == 0 {
            continue;
        }
        let base = ((index as u64) << 8) + first;
        let mut heap = 0;
        read.each_new(base, base + entries - 1, |code| {
            let mut glyph = short(values, code - base) as i64;
            if glyph > 0 {
                glyph = (glyph + delta).rem_euclid(65536);
            }
            if (glyph as u64) < glyphs {
                heap += codes.put(code, code);
            }
        });
        data.retain(heap)?;
    }
    data.retain(codes.table(glyphs))
}

/// Format 4: the segments' codes (a glyph read for each code of a
/// segment with a range offset, put unless it reads 0), then the glyph
/// array of the largest glyph.
fn format4(data: &mut Data<'_>, glyphs: u64) -> Step {
    let segments = u64::from(data.u16()? / 2);
    data.take(6)?;
    let ends = data.take(2 * segments)?;
    data.u16()?;
    let starts = data.take(2 * segments)?;
    let deltas = data.take(2 * segments)?;
    let ranges_at = data.position;
    let ranges = data.take(2 * segments)?;
    data.retain(MAP)?;
    let bytes = data.bytes;
    let (mut read, mut codes) = (Codes::default(), Codes::default());
    let mut largest = None;
    for index in 0..segments {
        let (start, end) = (short(starts, index), short(ends, index));
        let (delta, range) = (short(deltas, index), short(ranges, index));
        if start == 65535 || end == 65535 || start > end {
            continue;
        }
        if range == 0 {
            let low = (start + delta) & 0xFFFF;
            let high = (low + end - start).min(0xFFFF);
            largest = largest.max(Some(high));
            let heap = codes.put(start, end);
            data.retain(heap)?;
            continue;
        }
        // The glyph reads go up from the segment's offset; the last
        // decides.
        let first = ranges_at + 2 * index + range;
        if first + 2 * (end - start) + 2 > data.size() {
            return fail("EOF in cmap format 4");
        }
        let values = &bytes[first as usize..];
        let mut heap = 0;
        read.each_new(start, end, |code| {
            let glyph = short(values, code - start);
            if glyph != 0 {
                largest = largest.max(Some((glyph + delta) & 0xFFFF));
                heap += codes.put(code, code);
            }
        });
        data.retain(heap)?;
    }
    match largest {
        Some(largest) => data.retain(codes.table(glyphs) + array(largest + 1, 4)),
        None => Ok(()),
    }
}

/// Format 6: a code per entry from the first, then the glyph array of the
/// largest glyph.
fn format6(data: &mut Data<'_>, glyphs: u64) -> Step {
    let first = u64::from(data.u16()?);
    let entries = u64::from(data.u16()?);
    if entries == 0 {
        return Ok(());
    }
    let values = data.take(2 * entries)?;
    let largest = (0..entries).map(|index| short(values, index)).max();
    let mut codes = Codes::default();
    let heap = codes.put(first, first + entries - 1);
    data.retain(MAP + heap + codes.table(glyphs) + array(largest.unwrap_or(0) + 1, 4))
}
