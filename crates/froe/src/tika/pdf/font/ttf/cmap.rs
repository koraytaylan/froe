//! `FontBox`'s `CmapTable` and `CmapSubtable`: every subtable format
//! `initSubtable` reads (0, 2, 4, 6, 8, 10, 12, 13, 14), with its checks,
//! and the two lookups `PDFBox` makes (`getGlyphId`, `getCharCodes`).

use std::collections::HashMap;
use std::sync::Arc;

use super::stream::DataStream;
use crate::tika::Undecidable;
use crate::tika::pdf::cos::{PdfError, PdfResult};

/// Retained JVM heap budget across all cmap subtable records (256 MiB).
const HEAP_LIMIT: u64 = 256 << 20;
/// Maximum loop iterations across a single `read_cmap` call.
const MAX_CMAP_OPS: u64 = 4_000_000;
/// Estimated JVM object sizes (matching `tika::ttf::cmap`).
const OBJECT: u64 = 24;
const MAP: u64 = 48;
const ENTRY: u64 = 32;
const INTEGER: u64 = 16;

fn jvm_array(length: u64, width: u64) -> u64 {
    (16 + length * width).next_multiple_of(8)
}

/// Work and retained-heap budget for `read_cmap`.
#[derive(Default)]
struct Budget {
    retained: u64,
    ops: u64,
}

impl Budget {
    fn retain(&mut self, bytes: u64) -> PdfResult<()> {
        self.retained = self.retained.saturating_add(bytes);
        if self.retained > HEAP_LIMIT {
            return Err(PdfError::Undecidable(
                Undecidable::Heap,
                "embedded TrueType cmap exceeds retained heap limit".to_owned(),
            ));
        }
        Ok(())
    }

    fn step(&mut self) -> PdfResult<()> {
        self.ops += 1;
        if self.ops > MAX_CMAP_OPS {
            return Err(PdfError::Undecidable(
                Undecidable::Hang,
                "embedded TrueType cmap exceeds iteration limit".to_owned(),
            ));
        }
        Ok(())
    }
}

/// Parsed lookup tables of a single cmap subtable, shared across records
/// that reference the same subtable offset.
#[derive(Debug, Default)]
struct SubtableMapping {
    /// `glyphIdToCharacterCode` (`null` until a format sets it; -1 unset,
    /// `Integer.MIN_VALUE` for several codes).
    glyph_to_code: Option<Vec<i32>>,
    /// `glyphIdToCharacterCodeMultiple`.
    glyph_to_codes: HashMap<i32, Vec<i32>>,
    /// `characterCodeToGlyphId`.
    code_to_glyph: HashMap<i32, i32>,
}

impl SubtableMapping {
    fn insert_code(&mut self, code: i32, glyph: i32, budget: &mut Budget) -> PdfResult<()> {
        if self.code_to_glyph.insert(code, glyph).is_none() {
            let entry = ENTRY + if (0..128).contains(&code) { 0 } else { INTEGER };
            budget.retain(entry)?;
        }
        Ok(())
    }
}

/// `CmapSubtable`.
#[derive(Debug, Default)]
pub(crate) struct CmapSubtable {
    /// `platformId`.
    pub(crate) platform: i32,
    /// `platformEncodingId`.
    pub(crate) encoding: i32,
    /// Parsed mapping tables (shared via `Arc` when offsets repeat).
    mapping: Arc<SubtableMapping>,
}

impl CmapSubtable {
    /// `getGlyphId`.
    pub(crate) fn glyph_id(&self, code: i32) -> i32 {
        self.mapping.code_to_glyph.get(&code).copied().unwrap_or(0)
    }

    /// `getCharCodes`: the codes for a glyph, sorted when several.
    pub(crate) fn char_codes(&self, glyph: i32) -> Option<Vec<i32>> {
        let code = usize::try_from(glyph)
            .ok()
            .and_then(|glyph| self.mapping.glyph_to_code.as_ref()?.get(glyph).copied())
            .unwrap_or(-1);
        match code {
            -1 => None,
            i32::MIN => self.mapping.glyph_to_codes.get(&glyph).map(|codes| {
                let mut codes = codes.clone();
                codes.sort_unstable();
                codes
            }),
            code => Some(vec![code]),
        }
    }
}

/// `CmapTable.read`.
pub(super) fn read_cmap(
    data: &mut DataStream<'_>,
    table_offset: i64,
    glyphs: &mut dyn FnMut() -> PdfResult<i32>,
) -> PdfResult<Vec<CmapSubtable>> {
    data.read_unsigned_short()?;
    let count = data.read_unsigned_short()?;
    let mut records = Vec::with_capacity(count as usize);
    for _ in 0..count {
        records.push((
            data.read_unsigned_short()?,
            data.read_unsigned_short()?,
            data.read_unsigned_int()?,
        ));
    }
    let mut budget = Budget::default();
    budget
        .retain(jvm_array(u64::from(count as u32), 4) + u64::from(count as u32) * (OBJECT + MAP))?;
    let glyphs = glyphs()?;
    let mut memo: HashMap<i64, (PdfResult<Arc<SubtableMapping>>, u64)> = HashMap::new();
    let mut subtables = Vec::with_capacity(records.len());
    for (platform, encoding, offset) in records {
        let at = table_offset + offset;
        let mapping = if let Some((outcome, retained)) = memo.get(&at) {
            let (outcome, retained) = (outcome.clone(), *retained);
            budget.retain(retained)?;
            outcome?
        } else {
            let before = budget.retained;
            let outcome = data
                .seek(at)
                .and_then(|()| read_subtable(data, glyphs, &mut budget))
                .map(Arc::new);
            let retained = budget.retained.saturating_sub(before);
            memo.insert(at, (outcome.clone(), retained));
            outcome?
        };
        subtables.push(CmapSubtable {
            platform,
            encoding,
            mapping,
        });
    }
    Ok(subtables)
}

/// `CmapSubtable.initSubtable`.
fn read_subtable(
    data: &mut DataStream<'_>,
    glyphs: i32,
    budget: &mut Budget,
) -> PdfResult<SubtableMapping> {
    let mut subtable = SubtableMapping::default();
    let format = data.read_unsigned_short()?;
    if format < 8 {
        data.read_unsigned_short()?;
        data.read_unsigned_short()?;
    } else {
        data.read_unsigned_short()?;
        data.read_unsigned_int()?;
        data.read_unsigned_int()?;
    }
    match format {
        0 => read_format_0(&mut subtable, data, budget)?,
        2 => read_format_2(&mut subtable, data, glyphs, budget)?,
        4 => read_format_4(&mut subtable, data, budget)?,
        6 => read_format_6(&mut subtable, data, budget)?,
        8 => read_format_8(&mut subtable, data, glyphs, budget)?,
        10 => read_format_10(data)?,
        12 => read_format_12(&mut subtable, data, glyphs, budget)?,
        13 => read_format_13(&mut subtable, data, glyphs, budget)?,
        14 => {}
        _ => return Err(PdfError::Io(format!("Unknown cmap format:{format}"))),
    }
    Ok(subtable)
}

/// `newGlyphIdToCharacterCode`.
fn unset(size: i32) -> Vec<i32> {
    vec![-1; size.max(0) as usize]
}

/// Java's `ArrayIndexOutOfBoundsException` for a store into an array.
fn store(array: &mut [i32], index: i64, value: i32) -> PdfResult<()> {
    match usize::try_from(index)
        .ok()
        .and_then(|index| array.get_mut(index))
    {
        Some(slot) => {
            *slot = value;
            Ok(())
        }
        None => Err(PdfError::Runtime(format!(
            "ArrayIndexOutOfBoundsException: Index {index} out of bounds for length {}",
            array.len()
        ))),
    }
}

/// `processSubtype0`.
fn read_format_0(
    subtable: &mut SubtableMapping,
    data: &mut DataStream<'_>,
    budget: &mut Budget,
) -> PdfResult<()> {
    let mapping = data.read_bytes(256)?;
    budget.retain(jvm_array(256, 4))?;
    let mut glyph_to_code = unset(256);
    for (code, &glyph) in mapping.iter().enumerate() {
        glyph_to_code[usize::from(glyph)] = code as i32;
        subtable.insert_code(code as i32, i32::from(glyph), budget)?;
    }
    subtable.glyph_to_code = Some(glyph_to_code);
    Ok(())
}

/// `processSubtype2`.
fn read_format_2(
    subtable: &mut SubtableMapping,
    data: &mut DataStream<'_>,
    glyphs: i32,
    budget: &mut Budget,
) -> PdfResult<()> {
    let mut maximum = 0;
    for _ in 0..256 {
        maximum = maximum.max(data.read_unsigned_short()? / 8);
    }
    let mut headers = Vec::with_capacity(maximum as usize + 1);
    for index in 0..=maximum {
        let first = data.read_unsigned_short()?;
        let count = data.read_unsigned_short()?;
        let delta = i32::from(data.read_signed_short()?);
        let range = data.read_unsigned_short()? - (maximum + 1 - index - 1) * 8 - 2;
        headers.push((first, count, delta, range));
    }
    let start = data.position();
    budget.retain(jvm_array(u64::from(glyphs.max(0) as u32), 4))?;
    let mut glyph_to_code = unset(glyphs);
    if glyphs == 0 {
        subtable.glyph_to_code = Some(glyph_to_code);
        return Ok(());
    }
    for (index, (first, count, delta, range)) in headers.into_iter().enumerate() {
        data.seek(start + i64::from(range))?;
        for entry in 0..count {
            budget.step()?;
            let code = ((index as i32) << 8) + (first + entry);
            let mut glyph = data.read_unsigned_short()?;
            if glyph > 0 {
                glyph = (glyph + delta) % 65536;
                if glyph < 0 {
                    glyph += 65536;
                }
            }
            if glyph >= glyphs {
                continue;
            }
            glyph_to_code[glyph as usize] = code;
            subtable.insert_code(code, glyph, budget)?;
        }
    }
    subtable.glyph_to_code = Some(glyph_to_code);
    Ok(())
}

/// `processSubtype4`.
fn read_format_4(
    subtable: &mut SubtableMapping,
    data: &mut DataStream<'_>,
    budget: &mut Budget,
) -> PdfResult<()> {
    let segments = (data.read_unsigned_short()? / 2) as usize;
    for _ in 0..3 {
        data.read_unsigned_short()?;
    }
    let ends = data.read_unsigned_shorts(segments)?;
    data.read_unsigned_short()?;
    let starts = data.read_unsigned_shorts(segments)?;
    let deltas = data.read_unsigned_shorts(segments)?;
    let range_position = data.position();
    let ranges = data.read_unsigned_shorts(segments)?;
    let mut maximum = 0;
    for index in 0..segments {
        budget.step()?;
        let (start, end, delta, range) = (starts[index], ends[index], deltas[index], ranges[index]);
        let segment_range = range_position + index as i64 * 2 + i64::from(range);
        if start == 65535 || end == 65535 {
            continue;
        }
        for code in start..=end {
            budget.step()?;
            if range == 0 {
                let glyph = (code + delta) & 0xffff;
                maximum = maximum.max(glyph);
                subtable.insert_code(code, glyph, budget)?;
            } else {
                data.seek(segment_range + i64::from(code - start) * 2)?;
                let mut glyph = data.read_unsigned_short()?;
                if glyph != 0 {
                    glyph = (glyph + delta) & 0xffff;
                    maximum = maximum.max(glyph);
                    subtable.insert_code(code, glyph, budget)?;
                }
            }
        }
    }
    if !subtable.code_to_glyph.is_empty() {
        budget.retain(jvm_array(u64::from((maximum + 1).max(0) as u32), 4))?;
        build_reverse_lookup(subtable, maximum);
    }
    Ok(())
}

/// `processSubtype6`.
fn read_format_6(
    subtable: &mut SubtableMapping,
    data: &mut DataStream<'_>,
    budget: &mut Budget,
) -> PdfResult<()> {
    let first = data.read_unsigned_short()?;
    let count = data.read_unsigned_short()?;
    if count == 0 {
        return Ok(());
    }
    let glyph_ids = data.read_unsigned_shorts(count as usize)?;
    let mut maximum = 0;
    for (index, &glyph) in glyph_ids.iter().enumerate() {
        budget.step()?;
        maximum = maximum.max(glyph);
        subtable.insert_code(first + index as i32, glyph, budget)?;
    }
    budget.retain(jvm_array(u64::from((maximum + 1).max(0) as u32), 4))?;
    build_reverse_lookup(subtable, maximum);
    Ok(())
}

/// `LEAD_OFFSET`.
const LEAD_OFFSET: i64 = 0xD800 - (0x10000 >> 10);
/// `SURROGATE_OFFSET`.
const SURROGATE_OFFSET: i64 = 0x10000 - (0xD800 << 10) - 0xDC00;

/// `processSubtype8`.
fn read_format_8(
    subtable: &mut SubtableMapping,
    data: &mut DataStream<'_>,
    glyphs: i32,
    budget: &mut Budget,
) -> PdfResult<()> {
    let is32: Vec<i32> = (0..8192).map(|_| data.read()).collect();
    let groups = data.read_unsigned_int()?;
    if groups > 65536 {
        return Err(PdfError::Io("CMap ( Subtype8 ) is invalid".to_owned()));
    }
    budget.retain(jvm_array(u64::from(glyphs.max(0) as u32), 4))?;
    let mut glyph_to_code = unset(glyphs);
    if glyphs == 0 {
        subtable.glyph_to_code = Some(glyph_to_code);
        return Ok(());
    }
    let result = read_format_8_groups(
        subtable,
        data,
        glyphs,
        groups,
        &is32,
        &mut glyph_to_code,
        budget,
    );
    subtable.glyph_to_code = Some(glyph_to_code);
    result
}

/// The groups of `processSubtype8`.
fn read_format_8_groups(
    subtable: &mut SubtableMapping,
    data: &mut DataStream<'_>,
    glyphs: i32,
    groups: i64,
    is32: &[i32],
    glyph_to_code: &mut [i32],
    budget: &mut Budget,
) -> PdfResult<()> {
    for _ in 0..groups {
        budget.step()?;
        let first = data.read_unsigned_int()?;
        let end = data.read_unsigned_int()?;
        let start_glyph = data.read_unsigned_int()?;
        if first > end {
            return Err(PdfError::Io("Range invalid".to_owned()));
        }
        for code in first..=end {
            budget.step()?;
            let invalid = || PdfError::Io(format!("[Sub Format 8] Invalid character code {code}"));
            if code > i64::from(i32::MAX) || code / 8 >= is32.len() as i64 {
                return Err(invalid());
            }
            let current = if is32[(code / 8) as usize] & (1 << (code % 8)) == 0 {
                code
            } else {
                let lead = LEAD_OFFSET + (code >> 10);
                let trail = 0xDC00 + (code & 0x3FF);
                let point = (lead << 10) + trail + SURROGATE_OFFSET;
                if point > i64::from(i32::MAX) {
                    return Err(PdfError::Io(format!(
                        "[Sub Format 8] Invalid character code {point}"
                    )));
                }
                point
            } as i32;
            let glyph = start_glyph + (code - first);
            if glyph > i64::from(glyphs) || glyph > i64::from(i32::MAX) {
                return Err(PdfError::Io(
                    "CMap contains an invalid glyph index".to_owned(),
                ));
            }
            store(glyph_to_code, glyph, current)?;
            subtable.insert_code(current, glyph as i32, budget)?;
        }
    }
    Ok(())
}

/// `processSubtype10`: checks, maps nothing.
fn read_format_10(data: &mut DataStream<'_>) -> PdfResult<()> {
    let start = data.read_unsigned_int()?;
    let count = data.read_unsigned_int()?;
    if count > i64::from(i32::MAX) {
        return Err(PdfError::Io("Invalid number of Characters".to_owned()));
    }
    let end = start + count;
    if start > 0x0010_FFFF || end > 0x0010_FFFF || (0xD800..=0xDFFF).contains(&end) {
        return Err(PdfError::Io(format!(
            "Invalid character codes, startCode: 0x{start:X}, numChars: {count}"
        )));
    }
    Ok(())
}

/// The range checks formats 12 and 13 make on a group.
fn check_group(first: i64, end: i64) -> PdfResult<()> {
    if first > 0x0010_FFFF || (0xD800..=0xDFFF).contains(&first) {
        return Err(PdfError::Io(format!("Invalid character code 0x{first:X}")));
    }
    if end > 0 && end < first || end > 0x0010_FFFF || (0xD800..=0xDFFF).contains(&end) {
        return Err(PdfError::Io(format!("Invalid character code 0x{end:X}")));
    }
    Ok(())
}

/// `processSubtype12`.
fn read_format_12(
    subtable: &mut SubtableMapping,
    data: &mut DataStream<'_>,
    glyphs: i32,
    budget: &mut Budget,
) -> PdfResult<()> {
    let groups = data.read_unsigned_int()?;
    budget.retain(jvm_array(u64::from(glyphs.max(0) as u32), 4))?;
    subtable.glyph_to_code = Some(unset(glyphs));
    if glyphs == 0 {
        return Ok(());
    }
    let mut maximum = 0;
    for _ in 0..groups {
        budget.step()?;
        let first = data.read_unsigned_int()?;
        let end = data.read_unsigned_int()?;
        let start_glyph = data.read_unsigned_int()?;
        check_group(first, end)?;
        for offset in 0..=(end - first) {
            budget.step()?;
            let glyph = start_glyph + offset;
            if glyph >= i64::from(glyphs) {
                break;
            }
            maximum = maximum.max(glyph as i32);
            subtable.insert_code((first + offset) as i32, glyph as i32, budget)?;
        }
    }
    budget.retain(jvm_array(u64::from((maximum + 1).max(0) as u32), 4))?;
    build_reverse_lookup(subtable, maximum);
    Ok(())
}

/// `processSubtype13`.
fn read_format_13(
    subtable: &mut SubtableMapping,
    data: &mut DataStream<'_>,
    glyphs: i32,
    budget: &mut Budget,
) -> PdfResult<()> {
    let groups = data.read_unsigned_int()?;
    budget.retain(jvm_array(u64::from(glyphs.max(0) as u32), 4))?;
    let mut glyph_to_code = unset(glyphs);
    let mut result = Ok(());
    if glyphs != 0 {
        result = read_format_13_groups(subtable, data, glyphs, groups, &mut glyph_to_code, budget);
    }
    subtable.glyph_to_code = Some(glyph_to_code);
    result
}

/// The groups of `processSubtype13`.
fn read_format_13_groups(
    subtable: &mut SubtableMapping,
    data: &mut DataStream<'_>,
    glyphs: i32,
    groups: i64,
    glyph_to_code: &mut [i32],
    budget: &mut Budget,
) -> PdfResult<()> {
    for _ in 0..groups {
        budget.step()?;
        let first = data.read_unsigned_int()?;
        let end = data.read_unsigned_int()?;
        let glyph = data.read_unsigned_int()?;
        if glyph > i64::from(glyphs) {
            break;
        }
        check_group(first, end)?;
        for offset in 0..=(end - first) {
            budget.step()?;
            let code = (first + offset) as i32;
            store(glyph_to_code, glyph, code)?;
            subtable.insert_code(code, glyph as i32, budget)?;
        }
    }
    Ok(())
}

/// `buildGlyphIdToCharacterCodeLookup`: one code per glyph, or
/// `Integer.MIN_VALUE` and the list (sorted when read, so the order the
/// map yields its entries in does not show).
fn build_reverse_lookup(subtable: &mut SubtableMapping, maximum: i32) {
    let mut glyph_to_code = unset(maximum + 1);
    for (&code, &glyph) in &subtable.code_to_glyph {
        let slot = &mut glyph_to_code[glyph as usize];
        if *slot == -1 {
            *slot = code;
        } else {
            let codes = subtable.glyph_to_codes.entry(glyph).or_default();
            if codes.is_empty() {
                codes.push(*slot);
                *slot = i32::MIN;
            }
            codes.push(code);
        }
    }
    subtable.glyph_to_code = Some(glyph_to_code);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_format_13_subtable_offsets_bounded() {
        // Build a cmap table with 20,000 subtable directory records all pointing
        // to the same format-13 subtable mapping 2,000 codes (0x100..=0x8CF).
        let records = 20_000_u16;
        let subtable_offset = 4_u32 + u32::from(records) * 8;
        let mut table = Vec::with_capacity(subtable_offset as usize + 32);
        table.extend_from_slice(&0_u16.to_be_bytes());
        table.extend_from_slice(&records.to_be_bytes());
        for i in 0..records {
            table.extend_from_slice(&(i % 5).to_be_bytes());
            table.extend_from_slice(&i.to_be_bytes());
            table.extend_from_slice(&subtable_offset.to_be_bytes());
        }
        // Format 13 subtable: format(u16=13), reserved(u16=0), length(u32=28),
        // language(u32=0), numGroups(u32=1), group(start=0x100, end=0x8CF, glyph=1)
        table.extend_from_slice(&13_u16.to_be_bytes());
        table.extend_from_slice(&0_u16.to_be_bytes());
        table.extend_from_slice(&28_u32.to_be_bytes());
        table.extend_from_slice(&0_u32.to_be_bytes());
        table.extend_from_slice(&1_u32.to_be_bytes());
        table.extend_from_slice(&0x100_u32.to_be_bytes());
        table.extend_from_slice(&0x8CF_u32.to_be_bytes());
        table.extend_from_slice(&1_u32.to_be_bytes());

        let mut stream = DataStream::new(&table);
        let mut glyphs = || Ok(4);
        let err = read_cmap(&mut stream, 0, &mut glyphs).unwrap_err();
        assert!(
            matches!(err, PdfError::Undecidable(Undecidable::Heap, _)),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn repeated_format_13_subtable_within_budget_shares_mapping() {
        let records = 100_u16;
        let subtable_offset = 4_u32 + u32::from(records) * 8;
        let mut table = Vec::with_capacity(subtable_offset as usize + 32);
        table.extend_from_slice(&0_u16.to_be_bytes());
        table.extend_from_slice(&records.to_be_bytes());
        for i in 0..records {
            table.extend_from_slice(&3_u16.to_be_bytes());
            table.extend_from_slice(&i.to_be_bytes());
            table.extend_from_slice(&subtable_offset.to_be_bytes());
        }
        table.extend_from_slice(&13_u16.to_be_bytes());
        table.extend_from_slice(&0_u16.to_be_bytes());
        table.extend_from_slice(&28_u32.to_be_bytes());
        table.extend_from_slice(&0_u32.to_be_bytes());
        table.extend_from_slice(&1_u32.to_be_bytes());
        table.extend_from_slice(&0x41_u32.to_be_bytes());
        table.extend_from_slice(&0x5A_u32.to_be_bytes());
        table.extend_from_slice(&2_u32.to_be_bytes());

        let mut stream = DataStream::new(&table);
        let mut glyphs = || Ok(4);
        let subtables = read_cmap(&mut stream, 0, &mut glyphs).unwrap();
        assert_eq!(subtables.len(), usize::from(records));
        assert_eq!(subtables[0].glyph_id(0x41), 2);
        assert_eq!(subtables[99].glyph_id(0x5A), 2);
    }
}
