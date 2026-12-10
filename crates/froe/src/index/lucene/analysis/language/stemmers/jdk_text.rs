//! `Character.isLetter(char)`, `Character.isUpperCase(char)` and
//! `String.toLowerCase(Locale)` as the string stemmers call them: per
//! UTF-16 unit (a surrogate unit is neither), and with the final-sigma
//! rule of [`crate::java::to_lower_case`].
//!
//! Written clean-room; no JDK or prior-port source consulted.

use crate::java::unicode::character;

/// `Character.isLetter(unit)`.
pub(crate) fn is_letter(unit: u16) -> bool {
    character::is_letter(u32::from(unit))
}

/// `Character.isUpperCase(unit)`.
pub(crate) fn is_upper_case(unit: u16) -> bool {
    character::is_upper_case(u32::from(unit))
}

/// `term.toLowerCase(locale)` for the stemmers' locales (`de_DE`,
/// `fr_FR`, `nl_NL`, `pt_BR`), which all lower-case alike.
pub(crate) fn lower_case_with_locale(term: &[u16]) -> Vec<u16> {
    crate::java::to_lower_case(term)
}
