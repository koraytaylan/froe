//! The JDK character data the text stripper reads, from `font_data`'s
//! tables: NFKC and `Character.getType`.

use crate::tika::pdf::cos::{PdfError, PdfResult};
use crate::tika::pdf::font_data::unicode;

/// `Normalizer.normalize(String.valueOf(unit), NFKC)` for a presentation
/// form (U+FB00–U+FDFF, U+FE70–U+FEFF).
pub(crate) fn presentation_form_nfkc(unit: u16) -> PdfResult<Vec<u16>> {
    unicode::presentation_form_nfkc(unit)
        .map(|text| text.encode_utf16().collect())
        .ok_or_else(|| missing(unit))
}

/// `Normalizer.normalize(String.valueOf(unit), NFKC)` for a diacritic.
pub(crate) fn diacritic_nfkc(unit: u16) -> PdfResult<Vec<u16>> {
    unicode::diacritic_nfkc(unit)
        .map(|text| text.encode_utf16().collect())
        .ok_or_else(|| missing(unit))
}

/// The refusal for a unit the NFKC tables do not cover.
fn missing(unit: u16) -> PdfError {
    PdfError::Unsupported(format!("PDF text: no NFKC table entry for U+{unit:04X}"))
}

/// `Character.getType(unit)` is `NON_SPACING_MARK`, `MODIFIER_SYMBOL` or
/// `MODIFIER_LETTER`.
pub(crate) fn is_diacritic_type(unit: u16) -> bool {
    unicode::is_diacritic_type(unit)
}
