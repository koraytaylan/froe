//! The JDK 21 Unicode answers `PDFBox`'s text code asks for, as tables
//! generated in the image's JVM (each file's header says how):
//! `Character.digit(char, 16)` (for `GlyphList`'s `uniXXXX`),
//! `Character.getDirectionality` and `java.text.Bidi`'s classes
//! (`TextPosition.getVisuallyOrderedUnicode`,
//! `PDFTextStripper.handleDirection`), and the NFKC forms and
//! `Character.getType` tests of `normalizeWord`, `isDiacritic` and
//! `combineDiacritic`.

mod diacritics;
mod directionality;
mod hex_digits;
mod presentation_forms;
#[cfg(test)]
mod tests;

/// `Character.DIRECTIONALITY_RIGHT_TO_LEFT`.
pub(crate) const RIGHT_TO_LEFT: u8 = 1;
/// `Character.DIRECTIONALITY_RIGHT_TO_LEFT_ARABIC`.
pub(crate) const RIGHT_TO_LEFT_ARABIC: u8 = 2;
/// `Character.digit(unit, 16)`, `None` for -1: ASCII and fullwidth hex
/// letters and every decimal digit (`Nd`) of the BMP.
pub(crate) fn hex_digit(unit: u16) -> Option<u8> {
    let index = hex_digits::RUNS.partition_point(|run| run.1 < unit);
    let (first, last, digit) = *hex_digits::RUNS.get(index)?;
    (first <= unit && unit <= last).then(|| digit + (unit - first) as u8)
}

/// Looks a code point up in a `(first, last, class)` run table.
fn run_class(table: &[(u32, u32, u8)], code_point: u32) -> Option<u8> {
    let index = table.partition_point(|run| run.1 < code_point);
    let (first, last, class) = *table.get(index)?;
    (first <= code_point && code_point <= last).then_some(class)
}

/// `Character.getDirectionality(codePoint)` when it is R (1), AL (2),
/// AN (6) or an explicit embedding, override, pop or isolate (14–22);
/// `None` for every other class.
pub(crate) fn character_directionality(code_point: u32) -> Option<u8> {
    run_class(directionality::CHARACTER, code_point)
}

/// The bidi class `java.text.Bidi` gives the code point (ICU's, which
/// also classes unassigned code points), numbered and filtered as
/// [`character_directionality`]. A string none of whose code points has
/// one is left as it is by `new Bidi(s, DIRECTION_DEFAULT_LEFT_TO_RIGHT)`
/// (not mixed, base level 0) — the generator checked every code point.
#[cfg(test)]
pub(crate) fn bidi_class(code_point: u32) -> Option<u8> {
    run_class(directionality::ICU, code_point)
}

/// `Normalizer.normalize(String.valueOf(unit), NFKC)` (untrimmed) for a
/// unit in U+FB00–U+FDFF or U+FE70–U+FEFF; `None` outside those ranges.
pub(crate) fn presentation_form_nfkc(unit: u16) -> Option<String> {
    if !((0xFB00..=0xFDFF).contains(&unit) || (0xFE70..=0xFEFF).contains(&unit)) {
        return None;
    }
    Some(lookup(presentation_forms::NFKC, unit))
}

/// `Character.getType(unit)` is `NON_SPACING_MARK`, `MODIFIER_SYMBOL` or
/// `MODIFIER_LETTER` (`TextPosition.isDiacritic`).
pub(crate) fn is_diacritic_type(unit: u16) -> bool {
    let index = diacritics::RUNS.partition_point(|run| run.1 < unit);
    diacritics::RUNS
        .get(index)
        .is_some_and(|(first, last)| *first <= unit && unit <= *last)
}

/// `Normalizer.normalize(String.valueOf(unit), NFKC)` (untrimmed) for a
/// unit [`is_diacritic_type`] accepts; `None` for any other unit.
pub(crate) fn diacritic_nfkc(unit: u16) -> Option<String> {
    is_diacritic_type(unit).then(|| lookup(diacritics::NFKC, unit))
}

/// The table's string for the unit, or the unit itself.
fn lookup(table: &[(u16, &str)], unit: u16) -> String {
    match table.binary_search_by_key(&unit, |entry| entry.0) {
        Ok(index) => table[index].1.to_owned(),
        // The tables hold BMP non-surrogate units only.
        Err(_) => char::from_u32(u32::from(unit))
            .map(String::from)
            .unwrap_or_default(),
    }
}
