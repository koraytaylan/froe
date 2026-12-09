//! fontbox's `GlyphSubstitutionTable.read`: the script, feature and lookup
//! lists, as far as their reads can fail.

use super::data::{Data, fail};
use crate::tika::sink::Step;

/// `read`, at the table's offset.
pub(super) fn read(data: &mut Data<'_>) -> Step {
    let start = data.position as i64;
    data.u16()?;
    let minor = data.u16()?;
    let scripts = i64::from(data.u16()?);
    let features = i64::from(data.u16()?);
    let lookups = i64::from(data.u16()?);
    if minor == 1 {
        data.u32()?;
    }
    script_list(data, start + scripts)?;
    feature_list(data, start + features)?;
    lookup_list(data, start + lookups)
}

/// Reads a count, then `count` records of `width` bytes, returning each
/// record's first unsigned short after `skip` bytes.
fn offsets(data: &mut Data<'_>, count: u32, skip: u64) -> Step<Vec<i64>> {
    let mut out = Vec::new();
    for _ in 0..count {
        data.spend(1)?;
        data.take(skip)?;
        out.push(i64::from(data.u16()?));
    }
    Ok(out)
}

/// `readScriptList`.
fn script_list(data: &mut Data<'_>, offset: i64) -> Step {
    data.seek(offset)?;
    let count = data.u16()?;
    for script in offsets(data, count, 4)? {
        script_table(data, offset + script)?;
    }
    Ok(())
}

/// `readScriptTable`: the language system tags must ascend strictly.
fn script_table(data: &mut Data<'_>, offset: i64) -> Step {
    data.seek(offset)?;
    let default = i64::from(data.u16()?);
    let count = data.u16()?;
    let mut previous: Option<[u8; 4]> = None;
    let mut systems = Vec::new();
    for _ in 0..count {
        data.spend(1)?;
        let tag = data.tag()?;
        // `compareTo` of ISO-8859-1 strings: byte order.
        if previous.is_some_and(|previous| tag <= previous) {
            return fail("LangSysRecords not alphabetically sorted by LangSys tag");
        }
        systems.push(i64::from(data.u16()?));
        previous = Some(tag);
    }
    if default != 0 {
        lang_sys(data, offset + default)?;
    }
    for system in systems {
        lang_sys(data, offset + system)?;
    }
    Ok(())
}

/// `readLangSysTable`.
fn lang_sys(data: &mut Data<'_>, offset: i64) -> Step {
    data.spend(1)?;
    data.seek(offset)?;
    data.take(4)?;
    let count = data.u16()?;
    data.take(2 * u64::from(count)).map(|_| ())
}

/// `\w{4}` over an ISO-8859-1 tag.
fn is_word(tag: [u8; 4]) -> bool {
    tag.iter()
        .all(|&byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// `readFeatureList`: an unsorted tag that is not a word ends the list
/// (nothing more is read).
fn feature_list(data: &mut Data<'_>, offset: i64) -> Step {
    data.seek(offset)?;
    let count = data.u16()?;
    let mut previous: Option<[u8; 4]> = None;
    let mut features = Vec::new();
    for _ in 0..count {
        data.spend(1)?;
        let tag = data.tag()?;
        if let Some(previous) = previous
            && tag < previous
            && !(is_word(tag) && is_word(previous))
        {
            return Ok(());
        }
        features.push(i64::from(data.u16()?));
        previous = Some(tag);
    }
    for feature in features {
        lang_sys_like_feature(data, offset + feature)?;
    }
    Ok(())
}

/// `readFeatureTable`.
fn lang_sys_like_feature(data: &mut Data<'_>, offset: i64) -> Step {
    data.spend(1)?;
    data.seek(offset)?;
    data.u16()?;
    let count = data.u16()?;
    data.take(2 * u64::from(count)).map(|_| ())
}

/// `readLookupList`.
fn lookup_list(data: &mut Data<'_>, offset: i64) -> Step {
    data.seek(offset)?;
    let count = data.u16()?;
    for lookup in offsets(data, count, 0)? {
        lookup_table(data, offset + lookup)?;
    }
    Ok(())
}

/// `readLookupTable`: only single substitutions (type 1) read subtables.
fn lookup_table(data: &mut Data<'_>, offset: i64) -> Step {
    data.seek(offset)?;
    let kind = data.u16()?;
    let flag = data.u16()?;
    let count = data.u16()?;
    let subtables = offsets(data, count, 0)?;
    if flag & 0x0010 != 0 {
        data.u16()?;
    }
    if kind == 1 {
        for subtable in subtables {
            lookup_subtable(data, offset + subtable)?;
        }
    }
    Ok(())
}

/// `readLookupSubTable`: formats 1 and 2 read a coverage table; others
/// read nothing more.
fn lookup_subtable(data: &mut Data<'_>, offset: i64) -> Step {
    data.spend(1)?;
    data.seek(offset)?;
    match data.u16()? {
        1 => {
            let coverage = i64::from(data.u16()?);
            data.u16()?;
            coverage_table(data, offset + coverage)
        }
        2 => {
            let coverage = i64::from(data.u16()?);
            let count = data.u16()?;
            data.take(2 * u64::from(count))?;
            coverage_table(data, offset + coverage)
        }
        _ => Ok(()),
    }
}

/// `readCoverageTable`.
fn coverage_table(data: &mut Data<'_>, offset: i64) -> Step {
    data.seek(offset)?;
    match data.u16()? {
        1 => {
            let count = data.u16()?;
            data.take(2 * u64::from(count)).map(|_| ())
        }
        2 => {
            let count = data.u16()?;
            data.take(6 * u64::from(count)).map(|_| ())
        }
        _ => fail("Unknown coverage format"),
    }
}
