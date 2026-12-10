//! The JDK 21 Unicode answers `PDFBox`'s text code asks for:
//! `Character.digit(char, 16)` (for `GlyphList`'s `uniXXXX`),
//! `Character.getDirectionality` and `java.text.Bidi`'s classes
//! (`TextPosition.getVisuallyOrderedUnicode`,
//! `PDFTextStripper.handleDirection`), and the NFKC forms and
//! `Character.getType` tests of `normalizeWord`, `isDiacritic` and
//! `combineDiacritic`.
//!
//! `Character` and `Normalizer` come from the shared Unicode foundation
//! ([`crate::java::unicode`]); only `java.text.Bidi`'s own classes are a
//! table here (`directionality.rs`, generated in the image's JVM; its
//! header says how).

use crate::java::unicode::character::{self, category};
use crate::java::unicode::normalizer::{Form, normalize};

mod directionality;
#[cfg(test)]
mod tests;

/// `Character.DIRECTIONALITY_RIGHT_TO_LEFT`.
pub(crate) const RIGHT_TO_LEFT: u8 = 1;
/// `Character.DIRECTIONALITY_RIGHT_TO_LEFT_ARABIC`.
pub(crate) const RIGHT_TO_LEFT_ARABIC: u8 = 2;

/// `Character.digit(unit, 16)`, `None` for -1: ASCII and fullwidth hex
/// letters and every decimal digit (`Nd`) of the BMP.
pub(crate) fn hex_digit(unit: u16) -> Option<u8> {
    character::digit(u32::from(unit), 16)
}

/// `Character.getDirectionality(codePoint)` when it is R (1), AL (2),
/// AN (6) or an explicit embedding, override, pop or isolate (14–22);
/// `None` for every other class.
pub(crate) fn character_directionality(code_point: u32) -> Option<u8> {
    let class = character::directionality(code_point);
    matches!(class, 1 | 2 | 6 | 14..=22).then_some(class as u8)
}

/// The bidi class `java.text.Bidi` gives the code point (ICU's, which
/// also classes unassigned code points), numbered and filtered as
/// [`character_directionality`]. A string none of whose code points has
/// one is left as it is by `new Bidi(s, DIRECTION_DEFAULT_LEFT_TO_RIGHT)`
/// (not mixed, base level 0) — the generator checked every code point.
#[cfg(test)]
pub(crate) fn bidi_class(code_point: u32) -> Option<u8> {
    let table = directionality::ICU;
    let index = table.partition_point(|run| run.1 < code_point);
    let (first, last, class) = *table.get(index)?;
    (first <= code_point && code_point <= last).then_some(class)
}

/// `Normalizer.normalize(String.valueOf(unit), NFKC)` (untrimmed) for a
/// unit in U+FB00–U+FDFF or U+FE70–U+FEFF; `None` outside those ranges.
pub(crate) fn presentation_form_nfkc(unit: u16) -> Option<String> {
    if !((0xFB00..=0xFDFF).contains(&unit) || (0xFE70..=0xFEFF).contains(&unit)) {
        return None;
    }
    Some(nfkc(unit))
}

/// `Character.getType(unit)` is `NON_SPACING_MARK`, `MODIFIER_SYMBOL` or
/// `MODIFIER_LETTER` (`TextPosition.isDiacritic`).
pub(crate) fn is_diacritic_type(unit: u16) -> bool {
    matches!(
        character::general_category(u32::from(unit)),
        category::NON_SPACING_MARK | category::MODIFIER_SYMBOL | category::MODIFIER_LETTER
    )
}

/// `Normalizer.normalize(String.valueOf(unit), NFKC)` (untrimmed) for a
/// unit [`is_diacritic_type`] accepts; `None` for any other unit.
pub(crate) fn diacritic_nfkc(unit: u16) -> Option<String> {
    is_diacritic_type(unit).then(|| nfkc(unit))
}

/// NFKC of one unit, as text (empty for a lone surrogate, which no caller
/// passes).
fn nfkc(unit: u16) -> String {
    char::from_u32(u32::from(unit))
        .map(|character| normalize(character.encode_utf8(&mut [0; 4]), Form::Nfkc))
        .unwrap_or_default()
}
