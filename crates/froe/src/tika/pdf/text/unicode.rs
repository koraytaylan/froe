//! The JDK character data the text stripper reads, from `font_data`'s
//! tables: NFKC and `Character.getType`.

use crate::tika::pdf::font_data::unicode;

/// `Normalizer.normalize(String.valueOf(unit), NFKC)` for a presentation
/// form (U+FB00–U+FDFF, U+FE70–U+FEFF, which the table covers); `None`
/// for any other unit.
pub(crate) fn presentation_form_nfkc(unit: u16) -> Option<Vec<u16>> {
    unicode::presentation_form_nfkc(unit).map(|text| text.encode_utf16().collect())
}

/// `Normalizer.normalize(String.valueOf(unit), NFKC)` for a diacritic: a
/// unit [`is_diacritic_type`] accepts, every one of which the table
/// covers.
pub(crate) fn diacritic_nfkc(unit: u16) -> Vec<u16> {
    unicode::diacritic_nfkc(unit)
        .expect("only a unit of a diacritic type reaches combineDiacritic")
        .encode_utf16()
        .collect()
}

/// `Character.getType(unit)` is `NON_SPACING_MARK`, `MODIFIER_SYMBOL` or
/// `MODIFIER_LETTER`.
pub(crate) fn is_diacritic_type(unit: u16) -> bool {
    unicode::is_diacritic_type(unit)
}
