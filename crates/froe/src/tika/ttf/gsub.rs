//! fontbox's `GlyphSubstitutionTable.read`: the script, feature and lookup
//! lists, as far as their reads can fail, and the heap their objects hold.
//!
//! The lists' offsets may point many records at the same table, which
//! fontbox reads, and keeps, again each time. Each table reader seeks to
//! its offset and reads only the immutable font data, so its outcome and
//! the objects it makes are a function of the offset: the port reads each
//! once and answers repeats from the memo (counting their objects again),
//! which gives fontbox's outcome without its repeated work.

use std::collections::HashMap;

use super::data::{Data, OBJECT, TAG, array, fail};
use crate::tika::sink::Step;

/// A table's outcome and the heap its objects hold.
type Outcome = (Step, u64);

/// The outcomes of the table readers, by absolute offset.
#[derive(Default)]
struct Memo {
    scripts: HashMap<i64, Outcome>,
    systems: HashMap<i64, Outcome>,
    features: HashMap<i64, Outcome>,
    lookups: HashMap<i64, Outcome>,
    subtables: HashMap<i64, Outcome>,
}

/// `read(data, offset)`, from `memo` when known: either way the table's
/// objects are counted.
fn memoized(
    data: &mut Data<'_>,
    memo: &mut Memo,
    table: fn(&mut Memo) -> &mut HashMap<i64, Outcome>,
    offset: i64,
    read: impl FnOnce(&mut Data<'_>, &mut Memo, i64) -> Step,
) -> Step {
    if let Some((outcome, retained)) = table(memo).get(&offset) {
        let (outcome, retained) = (outcome.clone(), *retained);
        data.retain(retained)?;
        return outcome;
    }
    let before = data.retained;
    let outcome = read(data, memo, offset);
    let retained = data.retained - before;
    table(memo).insert(offset, (outcome.clone(), retained));
    outcome
}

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
    let mut memo = Memo::default();
    script_list(data, &mut memo, start + scripts)?;
    feature_list(data, &mut memo, start + features)?;
    lookup_list(data, &mut memo, start + lookups)
}

/// Reads a count, then `count` records of `width` bytes, returning each
/// record's first unsigned short after `skip` bytes.
fn offsets(data: &mut Data<'_>, count: u32, skip: u64) -> Step<Vec<i64>> {
    let mut out = Vec::new();
    for _ in 0..count {
        data.take(skip)?;
        out.push(i64::from(data.u16()?));
    }
    Ok(out)
}

/// `readScriptList`: a `ScriptRecord` and its tag per record (the
/// arrays alive while the tables are read), then each record's table.
fn script_list(data: &mut Data<'_>, memo: &mut Memo, offset: i64) -> Step {
    data.seek(offset)?;
    let count = data.u16()?;
    data.retain(2 * array(u64::from(count), 4))?;
    let scripts = offsets(data, count, 4)?;
    data.retain(u64::from(count) * (OBJECT + TAG))?;
    for script in scripts {
        memoized(
            data,
            memo,
            |memo| &mut memo.scripts,
            offset + script,
            script_table,
        )?;
    }
    Ok(())
}

/// `readScriptTable`: the language system tags must ascend strictly.
fn script_table(data: &mut Data<'_>, memo: &mut Memo, offset: i64) -> Step {
    data.seek(offset)?;
    data.retain(OBJECT)?;
    let default = i64::from(data.u16()?);
    let count = data.u16()?;
    data.retain(2 * array(u64::from(count), 4))?;
    let mut previous: Option<[u8; 4]> = None;
    let mut systems = Vec::new();
    for _ in 0..count {
        data.retain(OBJECT + TAG)?;
        let tag = data.tag()?;
        // `compareTo` of ISO-8859-1 strings: byte order.
        if previous.is_some_and(|previous| tag <= previous) {
            return fail("LangSysRecords not alphabetically sorted by LangSys tag");
        }
        systems.push(i64::from(data.u16()?));
        previous = Some(tag);
    }
    if default != 0 {
        memoized(
            data,
            memo,
            |memo| &mut memo.systems,
            offset + default,
            lang_sys,
        )?;
    }
    for system in systems {
        memoized(
            data,
            memo,
            |memo| &mut memo.systems,
            offset + system,
            lang_sys,
        )?;
    }
    // The `LinkedHashMap` of the (distinct) tags: an entry each.
    data.retain(u64::from(count) * 40)
}

/// `readLangSysTable`.
fn lang_sys(data: &mut Data<'_>, _: &mut Memo, offset: i64) -> Step {
    data.seek(offset)?;
    data.retain(OBJECT)?;
    data.take(4)?;
    let count = data.u16()?;
    data.retain(array(u64::from(count), 4))?;
    data.take(2 * u64::from(count)).map(|_| ())
}

/// `\w{4}` over an ISO-8859-1 tag.
fn is_word(tag: [u8; 4]) -> bool {
    tag.iter()
        .all(|&byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// `readFeatureList`: an unsorted tag that is not a word ends the list
/// (nothing more is read, and what was read is dropped).
fn feature_list(data: &mut Data<'_>, memo: &mut Memo, offset: i64) -> Step {
    data.seek(offset)?;
    let count = data.u16()?;
    let mut previous: Option<[u8; 4]> = None;
    let mut features = Vec::new();
    for _ in 0..count {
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
    data.retain(2 * array(u64::from(count), 4) + u64::from(count) * (OBJECT + TAG))?;
    for feature in features {
        memoized(
            data,
            memo,
            |memo| &mut memo.features,
            offset + feature,
            feature_table,
        )?;
    }
    Ok(())
}

/// `readFeatureTable`.
fn feature_table(data: &mut Data<'_>, _: &mut Memo, offset: i64) -> Step {
    data.seek(offset)?;
    data.retain(OBJECT)?;
    data.u16()?;
    let count = data.u16()?;
    data.retain(array(u64::from(count), 4))?;
    data.take(2 * u64::from(count)).map(|_| ())
}

/// `readLookupList`.
fn lookup_list(data: &mut Data<'_>, memo: &mut Memo, offset: i64) -> Step {
    data.seek(offset)?;
    let count = data.u16()?;
    data.retain(2 * array(u64::from(count), 4))?;
    for lookup in offsets(data, count, 0)? {
        memoized(
            data,
            memo,
            |memo| &mut memo.lookups,
            offset + lookup,
            lookup_table,
        )?;
    }
    Ok(())
}

/// `readLookupTable`: only single substitutions (type 1) read subtables.
fn lookup_table(data: &mut Data<'_>, memo: &mut Memo, offset: i64) -> Step {
    data.seek(offset)?;
    data.retain(OBJECT)?;
    let kind = data.u16()?;
    let flag = data.u16()?;
    let count = data.u16()?;
    data.retain(array(u64::from(count), 4))?;
    let subtables = offsets(data, count, 0)?;
    if flag & 0x0010 != 0 {
        data.u16()?;
    }
    data.retain(array(u64::from(count), 4))?;
    if kind == 1 {
        for subtable in subtables {
            memoized(
                data,
                memo,
                |memo| &mut memo.subtables,
                offset + subtable,
                lookup_subtable,
            )?;
        }
    }
    Ok(())
}

/// `readLookupSubTable`: formats 1 and 2 read a coverage table; others
/// read nothing more (and make nothing).
fn lookup_subtable(data: &mut Data<'_>, _: &mut Memo, offset: i64) -> Step {
    data.seek(offset)?;
    match data.u16()? {
        1 => {
            data.retain(OBJECT)?;
            let coverage = i64::from(data.u16()?);
            data.u16()?;
            coverage_table(data, offset + coverage)
        }
        2 => {
            data.retain(OBJECT)?;
            let coverage = i64::from(data.u16()?);
            let count = data.u16()?;
            data.retain(array(u64::from(count), 4))?;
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
            data.retain(OBJECT)?;
            let count = data.u16()?;
            data.retain(array(u64::from(count), 4))?;
            data.take(2 * u64::from(count)).map(|_| ())
        }
        2 => {
            data.retain(OBJECT)?;
            let count = data.u16()?;
            data.retain(array(u64::from(count), 4) + u64::from(count) * OBJECT)?;
            data.take(6 * u64::from(count)).map(|_| ())
        }
        _ => fail("Unknown coverage format"),
    }
}
