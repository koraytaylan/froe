//! `FontBox`'s `GlyphSubstitutionTable.read`, as `TTFParser` runs it on an
//! embedded simple TrueType font. Only whether it throws matters to the
//! port: `PDFBox` applies GSUB features only to fonts it embeds itself, so
//! the parsed lists are never consulted on the paths ported here.

use super::stream::DataStream;
use crate::tika::pdf::cos::{PdfError, PdfResult};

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
    read_script_list(data, start + i64::from(scripts))?;
    read_feature_list(data, start + i64::from(features))?;
    read_lookup_list(data, start + i64::from(lookups))
}

/// `readString(4)` (ISO-8859-1).
fn read_tag(data: &mut DataStream<'_>) -> PdfResult<Vec<u8>> {
    Ok(data.read_bytes(4)?.to_vec())
}

/// Reads `count` (tag, offset) records.
fn read_records(data: &mut DataStream<'_>, count: i32) -> PdfResult<Vec<(Vec<u8>, i32)>> {
    let mut records = Vec::with_capacity(count as usize);
    for _ in 0..count {
        records.push((read_tag(data)?, data.read_unsigned_short()?));
    }
    Ok(records)
}

/// `readScriptList`.
fn read_script_list(data: &mut DataStream<'_>, offset: i64) -> PdfResult<()> {
    data.seek(offset)?;
    let count = data.read_unsigned_short()?;
    for (_, script) in read_records(data, count)? {
        read_script_table(data, offset + i64::from(script))?;
    }
    Ok(())
}

/// `readScriptTable`: language systems must be sorted by tag.
fn read_script_table(data: &mut DataStream<'_>, offset: i64) -> PdfResult<()> {
    data.seek(offset)?;
    let default = data.read_unsigned_short()?;
    let count = data.read_unsigned_short()?;
    let mut offsets = Vec::with_capacity(count as usize);
    let mut previous: Vec<u8> = Vec::new();
    for index in 0..count {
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
        read_language_system(data, offset + i64::from(default))?;
    }
    for language in offsets {
        read_language_system(data, offset + i64::from(language))?;
    }
    Ok(())
}

/// `readLangSysTable`.
fn read_language_system(data: &mut DataStream<'_>, offset: i64) -> PdfResult<()> {
    data.seek(offset)?;
    data.read_unsigned_short()?;
    data.read_unsigned_short()?;
    let count = data.read_unsigned_short()?;
    data.read_unsigned_shorts(count as usize)?;
    Ok(())
}

/// Java's `\w{4}` (ASCII word characters).
fn is_word(tag: &[u8]) -> bool {
    tag.iter()
        .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
}

/// `readFeatureList`: an unsorted tag that is not a word ends the list.
fn read_feature_list(data: &mut DataStream<'_>, offset: i64) -> PdfResult<()> {
    data.seek(offset)?;
    let count = data.read_unsigned_short()?;
    let mut offsets = Vec::with_capacity(count as usize);
    let mut previous: Vec<u8> = Vec::new();
    for index in 0..count {
        let tag = read_tag(data)?;
        if index > 0 && tag < previous && !(is_word(&tag) && is_word(&previous)) {
            return Ok(());
        }
        offsets.push(data.read_unsigned_short()?);
        previous = tag;
    }
    for feature in offsets {
        data.seek(offset + i64::from(feature))?;
        data.read_unsigned_short()?;
        let lookups = data.read_unsigned_short()?;
        data.read_unsigned_shorts(lookups as usize)?;
    }
    Ok(())
}

/// `readLookupList` and `readLookupTable`: only single substitutions
/// (type 1) read their subtables.
fn read_lookup_list(data: &mut DataStream<'_>, offset: i64) -> PdfResult<()> {
    data.seek(offset)?;
    let count = data.read_unsigned_short()?;
    let lookups = data.read_unsigned_shorts(count as usize)?;
    for lookup in lookups {
        let lookup_offset = offset + i64::from(lookup);
        data.seek(lookup_offset)?;
        let kind = data.read_unsigned_short()?;
        let flag = data.read_unsigned_short()?;
        let subtables = data.read_unsigned_short()?;
        let subtable_offsets = data.read_unsigned_shorts(subtables as usize)?;
        if flag & 0x0010 != 0 {
            data.read_unsigned_short()?;
        }
        if kind == 1 {
            for subtable in subtable_offsets {
                read_single_substitution(data, lookup_offset + i64::from(subtable))?;
            }
        }
    }
    Ok(())
}

/// `readLookupSubTable`.
fn read_single_substitution(data: &mut DataStream<'_>, offset: i64) -> PdfResult<()> {
    data.seek(offset)?;
    match data.read_unsigned_short()? {
        1 => {
            let coverage = data.read_unsigned_short()?;
            data.read_signed_short()?;
            read_coverage(data, offset + i64::from(coverage))
        }
        2 => {
            let coverage = data.read_unsigned_short()?;
            let glyphs = data.read_unsigned_short()?;
            data.read_unsigned_shorts(glyphs as usize)?;
            read_coverage(data, offset + i64::from(coverage))
        }
        _ => Ok(()),
    }
}

/// `readCoverageTable`.
fn read_coverage(data: &mut DataStream<'_>, offset: i64) -> PdfResult<()> {
    data.seek(offset)?;
    match data.read_unsigned_short()? {
        1 => {
            let glyphs = data.read_unsigned_short()?;
            data.read_unsigned_shorts(glyphs as usize)?;
            Ok(())
        }
        2 => {
            let ranges = data.read_unsigned_short()?;
            data.read_unsigned_shorts(ranges as usize * 3)?;
            Ok(())
        }
        format => Err(PdfError::Io(format!("Unknown coverage format: {format}"))),
    }
}
