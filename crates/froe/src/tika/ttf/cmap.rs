//! fontbox's `CmapTable.read` and `CmapSubtable.initSubtable`: only the
//! conditions under which a subtable read throws. The mapping loops never
//! fail but on the bounds checked here, so they are not run.

use super::data::{Data, fail};
use super::font::{Entry, Font};
use crate::tika::sink::Step;

/// `CmapTable.read`.
pub(super) fn read(font: &mut Font<'_, '_>, entry: Entry) -> Step {
    font.data.u16()?;
    let count = font.data.u16()?;
    let mut offsets = Vec::new();
    for _ in 0..count {
        font.data.take(4)?;
        offsets.push(font.data.u32()?);
    }
    let glyphs = u64::from(font.glyph_count()?);
    for offset in offsets {
        font.data.spend(1)?;
        font.data.seek((entry.offset + offset) as i64)?;
        subtable(font, glyphs)?;
    }
    Ok(())
}

/// `initSubtable`.
fn subtable(font: &mut Font<'_, '_>, glyphs: u64) -> Step {
    let data = &mut font.data;
    let format = data.u16()?;
    if format < 8 {
        data.take(4)?;
    } else {
        data.take(10)?;
    }
    match format {
        0 => data.take(256).map(|_| ()),
        2 => format2(data, glyphs),
        4 => format4(data),
        6 => {
            data.u16()?;
            let entries = data.u16()?;
            data.take(2 * u64::from(entries)).map(|_| ())
        }
        8 => {
            // `readUnsignedByteArray(8192)` never fails; then the count.
            data.position = (data.position + 8192).min(data.size().max(data.position));
            let groups = data.u32()?;
            if groups > 65536 {
                return fail("CMap ( Subtype8 ) is invalid");
            }
            if glyphs == 0 {
                return Ok(());
            }
            for _ in 0..groups {
                let first = data.u32()?;
                let end = data.u32()?;
                let start = data.u32()?;
                if first > end || end >= 65536 || start + (end - first) >= glyphs {
                    return fail("invalid cmap format 8 group");
                }
            }
            Ok(())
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
            let groups = data.u32()?;
            if glyphs == 0 {
                return Ok(());
            }
            for _ in 0..groups {
                let first = data.u32()?;
                let end = data.u32()?;
                let glyph = data.u32()?;
                if format == 13 && glyph > glyphs {
                    break;
                }
                let surrogate = |code: u64| (0xD800..=0xDFFF).contains(&code);
                if first > 0x10_FFFF || surrogate(first) {
                    return fail("Invalid character code");
                }
                if end > 0 && end < first || end > 0x10_FFFF || surrogate(end) {
                    return fail("Invalid character code");
                }
                if format == 13 && glyph == glyphs && end >= first {
                    return fail("ArrayIndexOutOfBoundsException in cmap format 13");
                }
            }
            Ok(())
        }
        14 => Ok(()),
        _ => fail("Unknown cmap format"),
    }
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
    if glyphs == 0 {
        return Ok(());
    }
    for (entries, range) in headers {
        data.spend(1)?;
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
