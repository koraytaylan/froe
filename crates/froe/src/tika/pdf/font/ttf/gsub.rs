//! `FontBox`'s `GlyphSubstitutionTable.read`, as `TTFParser` runs it on an
//! embedded simple TrueType font. Only whether it throws matters to the
//! port: `PDFBox` applies GSUB features only to fonts it embeds itself, so
//! the parsed lists are never consulted on the paths ported here.

use std::collections::HashMap;

use super::stream::DataStream;
use crate::tika::Undecidable;
use crate::tika::pdf::cos::{PdfError, PdfResult};

/// Retained JVM heap budget across GSUB subtables (256 MiB).
const HEAP_LIMIT: u64 = 256 << 20;
/// Maximum loop iterations across a single GSUB parse.
const MAX_GSUB_OPS: u64 = 4_000_000;
/// Estimated JVM object sizes (matching `tika::ttf::gsub`).
const OBJECT: u64 = 24;
const TAG: u64 = 48;

fn jvm_array(length: u64, width: u64) -> u64 {
    (16 + length * width).next_multiple_of(8)
}

type Outcome = (PdfResult<()>, u64);

/// Memoized table outcomes and retained-heap / iteration budget.
#[derive(Default)]
struct State {
    retained: u64,
    ops: u64,
    scripts: HashMap<i64, Outcome>,
    systems: HashMap<i64, Outcome>,
    features: HashMap<i64, Outcome>,
    lookups: HashMap<i64, Outcome>,
    subtables: HashMap<i64, Outcome>,
}

impl State {
    fn retain(&mut self, bytes: u64) -> PdfResult<()> {
        self.retained = self.retained.saturating_add(bytes);
        if self.retained > HEAP_LIMIT {
            return Err(PdfError::Undecidable(
                Undecidable::Heap,
                "embedded TrueType GSUB exceeds retained heap limit".to_owned(),
            ));
        }
        Ok(())
    }

    fn step(&mut self) -> PdfResult<()> {
        self.ops += 1;
        if self.ops > MAX_GSUB_OPS {
            return Err(PdfError::Undecidable(
                Undecidable::Hang,
                "embedded TrueType GSUB exceeds iteration limit".to_owned(),
            ));
        }
        Ok(())
    }
}

/// Runs `read(data, state, offset)`, answering repeats from `table(state)`
/// while still charging the retained heap cost.
fn memoized(
    data: &mut DataStream<'_>,
    state: &mut State,
    table: fn(&mut State) -> &mut HashMap<i64, Outcome>,
    offset: i64,
    read: impl FnOnce(&mut DataStream<'_>, &mut State, i64) -> PdfResult<()>,
) -> PdfResult<()> {
    if let Some((outcome, retained)) = table(state).get(&offset) {
        let (outcome, retained) = (outcome.clone(), *retained);
        state.retain(retained)?;
        return outcome;
    }
    let before = state.retained;
    let outcome = read(data, state, offset);
    let retained = state.retained.saturating_sub(before);
    table(state).insert(offset, (outcome.clone(), retained));
    outcome
}

/// `GlyphSubstitutionTable.read`, from the table's start.
pub(super) fn read_glyph_substitution(data: &mut DataStream<'_>) -> PdfResult<()> {
    let start = data.position();
    data.read_unsigned_short()?;
    let minor = data.read_unsigned_short()?;
    let scripts = data.read_unsigned_short()?;
    let features = data.read_unsigned_short()?;
    let lookups = data.read_unsigned_short()?;
    if minor == 1 {
        data.read_unsigned_int()?;
    }
    let mut state = State::default();
    read_script_list(data, &mut state, start + i64::from(scripts))?;
    read_feature_list(data, &mut state, start + i64::from(features))?;
    read_lookup_list(data, &mut state, start + i64::from(lookups))
}

/// `readString(4)` (ISO-8859-1).
fn read_tag(data: &mut DataStream<'_>) -> PdfResult<Vec<u8>> {
    Ok(data.read_bytes(4)?.to_vec())
}

/// Reads `count` (tag, offset) records.
fn read_records(
    data: &mut DataStream<'_>,
    state: &mut State,
    count: i32,
) -> PdfResult<Vec<(Vec<u8>, i32)>> {
    let mut records = Vec::with_capacity(count as usize);
    for _ in 0..count {
        state.step()?;
        records.push((read_tag(data)?, data.read_unsigned_short()?));
    }
    Ok(records)
}

/// `readScriptList`.
fn read_script_list(data: &mut DataStream<'_>, state: &mut State, offset: i64) -> PdfResult<()> {
    data.seek(offset)?;
    let count = data.read_unsigned_short()?;
    let count_u64 = u64::from(count as u32);
    state.retain(2 * jvm_array(count_u64, 4) + count_u64 * (OBJECT + TAG))?;
    for (_, script) in read_records(data, state, count)? {
        memoized(
            data,
            state,
            |s| &mut s.scripts,
            offset + i64::from(script),
            read_script_table,
        )?;
    }
    Ok(())
}

/// `readScriptTable`: language systems must be sorted by tag.
fn read_script_table(data: &mut DataStream<'_>, state: &mut State, offset: i64) -> PdfResult<()> {
    data.seek(offset)?;
    state.retain(OBJECT)?;
    let default = data.read_unsigned_short()?;
    let count = data.read_unsigned_short()?;
    let count_u64 = u64::from(count as u32);
    state.retain(2 * jvm_array(count_u64, 4))?;
    let mut offsets = Vec::with_capacity(count as usize);
    let mut previous: Vec<u8> = Vec::new();
    for index in 0..count {
        state.step()?;
        state.retain(OBJECT + TAG)?;
        let tag = read_tag(data)?;
        if index > 0 && tag <= previous {
            return Err(PdfError::Io(
                "LangSysRecords not alphabetically sorted by LangSys tag".to_owned(),
            ));
        }
        offsets.push(data.read_unsigned_short()?);
        previous = tag;
    }
    if default != 0 {
        memoized(
            data,
            state,
            |s| &mut s.systems,
            offset + i64::from(default),
            read_language_system,
        )?;
    }
    for language in offsets {
        memoized(
            data,
            state,
            |s| &mut s.systems,
            offset + i64::from(language),
            read_language_system,
        )?;
    }
    state.retain(count_u64 * 40)
}

/// `readLangSysTable`.
fn read_language_system(
    data: &mut DataStream<'_>,
    state: &mut State,
    offset: i64,
) -> PdfResult<()> {
    data.seek(offset)?;
    state.retain(OBJECT)?;
    data.read_unsigned_short()?;
    data.read_unsigned_short()?;
    let count = data.read_unsigned_short()?;
    state.retain(jvm_array(u64::from(count as u32), 4))?;
    data.read_unsigned_shorts(count as usize)?;
    Ok(())
}

/// Java's `\w{4}` (ASCII word characters).
fn is_word(tag: &[u8]) -> bool {
    tag.iter()
        .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
}

/// `readFeatureList`: an unsorted tag that is not a word ends the list.
fn read_feature_list(data: &mut DataStream<'_>, state: &mut State, offset: i64) -> PdfResult<()> {
    data.seek(offset)?;
    let count = data.read_unsigned_short()?;
    let mut offsets = Vec::with_capacity(count as usize);
    let mut previous: Vec<u8> = Vec::new();
    for index in 0..count {
        state.step()?;
        let tag = read_tag(data)?;
        if index > 0 && tag < previous && !(is_word(&tag) && is_word(&previous)) {
            return Ok(());
        }
        offsets.push(data.read_unsigned_short()?);
        previous = tag;
    }
    let count_u64 = u64::from(count as u32);
    state.retain(2 * jvm_array(count_u64, 4) + count_u64 * (OBJECT + TAG))?;
    for feature in offsets {
        memoized(
            data,
            state,
            |s| &mut s.features,
            offset + i64::from(feature),
            read_feature_table,
        )?;
    }
    Ok(())
}

/// `readFeatureTable`.
fn read_feature_table(data: &mut DataStream<'_>, state: &mut State, offset: i64) -> PdfResult<()> {
    data.seek(offset)?;
    state.retain(OBJECT)?;
    data.read_unsigned_short()?;
    let lookups = data.read_unsigned_short()?;
    state.retain(jvm_array(u64::from(lookups as u32), 4))?;
    data.read_unsigned_shorts(lookups as usize)?;
    Ok(())
}

/// `readLookupList`.
fn read_lookup_list(data: &mut DataStream<'_>, state: &mut State, offset: i64) -> PdfResult<()> {
    data.seek(offset)?;
    let count = data.read_unsigned_short()?;
    state.retain(2 * jvm_array(u64::from(count as u32), 4))?;
    let lookups = data.read_unsigned_shorts(count as usize)?;
    for lookup in lookups {
        state.step()?;
        memoized(
            data,
            state,
            |s| &mut s.lookups,
            offset + i64::from(lookup),
            read_lookup_table,
        )?;
    }
    Ok(())
}

/// `readLookupTable`: only single substitutions (type 1) read their subtables.
fn read_lookup_table(data: &mut DataStream<'_>, state: &mut State, offset: i64) -> PdfResult<()> {
    data.seek(offset)?;
    state.retain(OBJECT)?;
    let kind = data.read_unsigned_short()?;
    let flag = data.read_unsigned_short()?;
    let subtables = data.read_unsigned_short()?;
    let count_u64 = u64::from(subtables as u32);
    state.retain(jvm_array(count_u64, 4))?;
    let subtable_offsets = data.read_unsigned_shorts(subtables as usize)?;
    if flag & 0x0010 != 0 {
        data.read_unsigned_short()?;
    }
    state.retain(jvm_array(count_u64, 4))?;
    if kind == 1 {
        for subtable in subtable_offsets {
            state.step()?;
            memoized(
                data,
                state,
                |s| &mut s.subtables,
                offset + i64::from(subtable),
                read_single_substitution,
            )?;
        }
    }
    Ok(())
}

/// `readLookupSubTable`.
fn read_single_substitution(
    data: &mut DataStream<'_>,
    state: &mut State,
    offset: i64,
) -> PdfResult<()> {
    data.seek(offset)?;
    match data.read_unsigned_short()? {
        1 => {
            state.retain(OBJECT)?;
            let coverage = data.read_unsigned_short()?;
            data.read_signed_short()?;
            read_coverage(data, state, offset + i64::from(coverage))
        }
        2 => {
            state.retain(OBJECT)?;
            let coverage = data.read_unsigned_short()?;
            let glyphs = data.read_unsigned_short()?;
            state.retain(jvm_array(u64::from(glyphs as u32), 4))?;
            data.read_unsigned_shorts(glyphs as usize)?;
            read_coverage(data, state, offset + i64::from(coverage))
        }
        _ => Ok(()),
    }
}

/// `readCoverageTable`.
fn read_coverage(data: &mut DataStream<'_>, state: &mut State, offset: i64) -> PdfResult<()> {
    data.seek(offset)?;
    match data.read_unsigned_short()? {
        1 => {
            state.retain(OBJECT)?;
            let glyphs = data.read_unsigned_short()?;
            state.retain(jvm_array(u64::from(glyphs as u32), 4))?;
            data.read_unsigned_shorts(glyphs as usize)?;
            Ok(())
        }
        2 => {
            state.retain(OBJECT)?;
            let ranges = data.read_unsigned_short()?;
            let ranges_u64 = u64::from(ranges as u32);
            state.retain(jvm_array(ranges_u64, 4) + ranges_u64 * OBJECT)?;
            data.read_unsigned_shorts(ranges as usize * 3)?;
            Ok(())
        }
        format => Err(PdfError::Io(format!("Unknown coverage format: {format}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_lookup_offsets_memoized_and_bounded() {
        // Construct a GSUB table with empty ScriptList/FeatureList and a
        // LookupList containing 20,000 references to the same type-1 lookup,
        // which itself has 1,000 references to the same format-2 subtable
        // holding 1,000 glyphs. Without memoization this does 20M * 1000 work;
        // with memoization + heap budget it rejects promptly.
        let mut table = Vec::new();
        let script_list_off = 10_u16;
        let feature_list_off = 12_u16;
        let lookup_list_off = 14_u16;
        // GSUB header: version 1.0, scriptList=10, featureList=12, lookupList=14
        table.extend_from_slice(&1_u16.to_be_bytes());
        table.extend_from_slice(&0_u16.to_be_bytes());
        table.extend_from_slice(&script_list_off.to_be_bytes());
        table.extend_from_slice(&feature_list_off.to_be_bytes());
        table.extend_from_slice(&lookup_list_off.to_be_bytes());
        // ScriptList (at 10): count=0
        table.extend_from_slice(&0_u16.to_be_bytes());
        // FeatureList (at 12): count=0
        table.extend_from_slice(&0_u16.to_be_bytes());

        // LookupList (at 14): 20,000 lookups all pointing to the same LookupTable
        let lookup_count = 20_000_u16;
        let lookup_rel = 2_u16 + lookup_count * 2;
        table.extend_from_slice(&lookup_count.to_be_bytes());
        for _ in 0..lookup_count {
            table.extend_from_slice(&lookup_rel.to_be_bytes());
        }

        // LookupTable: type=1, flag=0, subtableCount=1000, all pointing to same subtable
        let sub_count = 1_000_u16;
        let sub_rel = 6_u16 + sub_count * 2;
        table.extend_from_slice(&1_u16.to_be_bytes());
        table.extend_from_slice(&0_u16.to_be_bytes());
        table.extend_from_slice(&sub_count.to_be_bytes());
        for _ in 0..sub_count {
            table.extend_from_slice(&sub_rel.to_be_bytes());
        }

        // SingleSubst format 2: substFormat=2, coverageOffset, glyphCount=1000
        let glyphs = 1_000_u16;
        let cov_rel = 6_u16 + glyphs * 2;
        table.extend_from_slice(&2_u16.to_be_bytes());
        table.extend_from_slice(&cov_rel.to_be_bytes());
        table.extend_from_slice(&glyphs.to_be_bytes());
        for g in 0..glyphs {
            table.extend_from_slice(&g.to_be_bytes());
        }

        // Coverage format 1: coverageFormat=1, glyphCount=1, glyph=0
        table.extend_from_slice(&1_u16.to_be_bytes());
        table.extend_from_slice(&1_u16.to_be_bytes());
        table.extend_from_slice(&0_u16.to_be_bytes());

        let mut stream = DataStream::new(&table);
        let err = read_glyph_substitution(&mut stream).unwrap_err();
        assert!(
            matches!(err, PdfError::Undecidable(Undecidable::Heap, _)),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn repeated_lookup_offsets_within_budget_succeed_fast() {
        let mut table = Vec::new();
        table.extend_from_slice(&1_u16.to_be_bytes());
        table.extend_from_slice(&0_u16.to_be_bytes());
        table.extend_from_slice(&10_u16.to_be_bytes());
        table.extend_from_slice(&12_u16.to_be_bytes());
        table.extend_from_slice(&14_u16.to_be_bytes());
        table.extend_from_slice(&0_u16.to_be_bytes());
        table.extend_from_slice(&0_u16.to_be_bytes());

        let lookup_count = 500_u16;
        let lookup_rel = 2_u16 + lookup_count * 2;
        table.extend_from_slice(&lookup_count.to_be_bytes());
        for _ in 0..lookup_count {
            table.extend_from_slice(&lookup_rel.to_be_bytes());
        }
        table.extend_from_slice(&1_u16.to_be_bytes());
        table.extend_from_slice(&0_u16.to_be_bytes());
        table.extend_from_slice(&1_u16.to_be_bytes());
        table.extend_from_slice(&8_u16.to_be_bytes());
        table.extend_from_slice(&1_u16.to_be_bytes());
        table.extend_from_slice(&6_u16.to_be_bytes());
        table.extend_from_slice(&0_i16.to_be_bytes());
        table.extend_from_slice(&1_u16.to_be_bytes());
        table.extend_from_slice(&1_u16.to_be_bytes());
        table.extend_from_slice(&0_u16.to_be_bytes());

        let mut stream = DataStream::new(&table);
        read_glyph_substitution(&mut stream).unwrap();
    }
}
