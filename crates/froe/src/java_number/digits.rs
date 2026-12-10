//! Which UTF-16 units Java's integer and `BigDecimal` parsers take as digits.
//!
//! The probe's `digit-table/` cases record, for every BMP unit, the value
//! `Integer.parseInt(String.valueOf(unit), radix)` returns: the 37 runs of
//! ten Unicode 15.0 `Nd` digits in the BMP, the ASCII letters and the
//! fullwidth letters (`U+FF21…FF3A`, `U+FF41…FF5A`), which count from 10.
//! Supplementary digits arrive as two surrogate units and are never digits.

/// The first unit (the digit zero) of each run of ten BMP decimal digits,
/// Unicode 15.0 general category `Nd`.
const DECIMAL_ZEROES: [u16; 37] = [
    0x0030, 0x0660, 0x06F0, 0x07C0, 0x0966, 0x09E6, 0x0A66, 0x0AE6, 0x0B66, 0x0BE6, 0x0C66, 0x0CE6,
    0x0D66, 0x0DE6, 0x0E50, 0x0ED0, 0x0F20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946, 0x19D0, 0x1A80,
    0x1A90, 0x1B50, 0x1BB0, 0x1C40, 0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0, 0xAA50, 0xABF0,
    0xFF10,
];

/// The value of `unit` as a BMP decimal digit (`Nd`), or `None`.
#[must_use]
pub fn decimal_digit(unit: u16) -> Option<u32> {
    let index = DECIMAL_ZEROES.partition_point(|&zero| zero <= unit);
    let zero = DECIMAL_ZEROES[index.checked_sub(1)?];
    let value = u32::from(unit - zero);
    (value < 10).then_some(value)
}

/// `Character.digit(unit, radix)` for `2 ≤ radix ≤ 36`: a decimal digit, or
/// an ASCII or fullwidth Latin letter counting from 10, when below `radix`.
pub(crate) fn digit(unit: u16, radix: u32) -> Option<u32> {
    let value = decimal_digit(unit).or_else(|| {
        let letter = match unit {
            0x41..=0x5A => unit - 0x41,
            0x61..=0x7A => unit - 0x61,
            0xFF21..=0xFF3A => unit - 0xFF21,
            0xFF41..=0xFF5A => unit - 0xFF41,
            _ => return None,
        };
        Some(10 + u32::from(letter))
    })?;
    (value < radix).then_some(value)
}
