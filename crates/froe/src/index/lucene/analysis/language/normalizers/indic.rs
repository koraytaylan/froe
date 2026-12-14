//! `HindiNormalizer` and `IndicNormalizer`.
//!
//! Both walk UTF-16 units. The Indic normalizer composes decomposed
//! sequences within one of nine script blocks; `Character.UnicodeBlock.of`
//! for those blocks is exactly their 128-unit range at the base below,
//! which is all it can mean to the normalizer: a unit outside the nine is
//! skipped, and two units compose only when both lie in the same one.

/// `HindiNormalizer.normalize`.
pub(crate) fn normalize_hindi(term: &mut Vec<u16>) {
    let mut read = 0;
    let mut write = 0;
    while read < term.len() {
        let unit = term[read];
        if unit == 0x0928 {
            // Dead n becomes bindu, and the virama goes.
            if read + 1 < term.len() && term[read + 1] == 0x094d {
                term[write] = 0x0902;
                write += 1;
                read += 2;
                continue;
            }
            term[write] = unit;
            write += 1;
        } else if matches!(unit, 0x093c | 0x200d | 0x200c | 0x094d) {
            // Nukta, ZWJ, ZWNJ and virama are deleted.
        } else {
            term[write] = hindi_replacement(unit).unwrap_or(unit);
            write += 1;
        }
        read += 1;
    }
    term.truncate(write);
}

/// The plain one-unit replacements of the Hindi normalizer.
fn hindi_replacement(unit: u16) -> Option<u16> {
    Some(match unit {
        // Candrabindu to bindu.
        0x0901 => 0x0902,
        // Nukta forms to their bases.
        0x0929 => 0x0928,
        0x0931 => 0x0930,
        0x0934 => 0x0933,
        0x0958 => 0x0915,
        0x0959 => 0x0916,
        0x095a => 0x0917,
        0x095b => 0x091c,
        0x095c => 0x0921,
        0x095d => 0x0922,
        0x095e => 0x092b,
        0x095f => 0x092f,
        // Chandra and short vowels, long to short independent vowels.
        0x0945 | 0x0946 | 0x0948 => 0x0947,
        0x0949 | 0x094a | 0x094c => 0x094b,
        0x090d | 0x090e | 0x0910 => 0x090f,
        0x0911 | 0x0912 | 0x0914 => 0x0913,
        0x0972 | 0x0906 => 0x0905,
        0x0908 => 0x0907,
        0x090a => 0x0909,
        0x0960 => 0x090b,
        0x0961 => 0x090c,
        // Long to short dependent vowels.
        0x0940 => 0x093f,
        0x0942 => 0x0941,
        0x0944 => 0x0943,
        0x0963 => 0x0962,
        _ => return None,
    })
}

/// The nine scripts' flags, in `IndicNormalizer`'s order; each block
/// starts at `0x0900 + 0x80 * index`.
const DEVANAGARI: u16 = 1;
/// Bengali.
const BENGALI: u16 = 2;
/// Gurmukhi.
const GURMUKHI: u16 = 4;
/// Gujarati.
const GUJARATI: u16 = 8;
/// Oriya.
const ORIYA: u16 = 16;
/// Tamil.
const TAMIL: u16 = 32;
/// Telugu.
const TELUGU: u16 = 64;
/// Kannada.
const KANNADA: u16 = 128;
/// Malayalam.
const MALAYALAM: u16 = 256;

/// No third unit.
const NONE: i16 = -1;

/// One decomposition: two or three units (relative to the block base;
/// `0xFF` in third place stands for ZWJ) that compose into one, and the
/// scripts it applies to. `IndicNormalizer.decompositions`, in order.
struct Decomposition {
    first: u16,
    second: u16,
    third: i16,
    composed: u16,
    scripts: u16,
}

/// Shorthand for one row of the table.
const fn row(first: u16, second: u16, third: i16, composed: u16, scripts: u16) -> Decomposition {
    Decomposition {
        first,
        second,
        third,
        composed,
        scripts,
    }
}

/// `IndicNormalizer.decompositions`.
#[rustfmt::skip]
const DECOMPOSITIONS: &[Decomposition] = &[
    row(0x05, 0x3E, 0x45, 0x11, DEVANAGARI | GUJARATI),
    row(0x05, 0x3E, 0x46, 0x12, DEVANAGARI),
    row(0x05, 0x3E, 0x47, 0x13, DEVANAGARI | GUJARATI),
    row(0x05, 0x3E, 0x48, 0x14, DEVANAGARI | GUJARATI),
    row(0x05, 0x3E, NONE, 0x06, DEVANAGARI | BENGALI | GURMUKHI | GUJARATI | ORIYA),
    row(0x05, 0x45, NONE, 0x72, DEVANAGARI),
    row(0x05, 0x45, NONE, 0x0D, GUJARATI),
    row(0x05, 0x46, NONE, 0x04, DEVANAGARI),
    row(0x05, 0x47, NONE, 0x0F, GUJARATI),
    row(0x05, 0x48, NONE, 0x10, GURMUKHI | GUJARATI),
    row(0x05, 0x49, NONE, 0x11, DEVANAGARI | GUJARATI),
    row(0x05, 0x4A, NONE, 0x12, DEVANAGARI),
    row(0x05, 0x4B, NONE, 0x13, DEVANAGARI | GUJARATI),
    row(0x05, 0x4C, NONE, 0x14, DEVANAGARI | GURMUKHI | GUJARATI),
    row(0x06, 0x45, NONE, 0x11, DEVANAGARI | GUJARATI),
    row(0x06, 0x46, NONE, 0x12, DEVANAGARI),
    row(0x06, 0x47, NONE, 0x13, DEVANAGARI | GUJARATI),
    row(0x06, 0x48, NONE, 0x14, DEVANAGARI | GUJARATI),
    row(0x07, 0x57, NONE, 0x08, MALAYALAM),
    row(0x09, 0x41, NONE, 0x0A, DEVANAGARI),
    row(0x09, 0x57, NONE, 0x0A, TAMIL | MALAYALAM),
    row(0x0E, 0x46, NONE, 0x10, MALAYALAM),
    row(0x0F, 0x45, NONE, 0x0D, DEVANAGARI),
    row(0x0F, 0x46, NONE, 0x0E, DEVANAGARI),
    row(0x0F, 0x47, NONE, 0x10, DEVANAGARI),
    row(0x0F, 0x57, NONE, 0x10, ORIYA),
    row(0x12, 0x3E, NONE, 0x13, MALAYALAM),
    row(0x12, 0x4C, NONE, 0x14, TELUGU | KANNADA),
    row(0x12, 0x55, NONE, 0x13, TELUGU),
    row(0x12, 0x57, NONE, 0x14, TAMIL | MALAYALAM),
    row(0x13, 0x57, NONE, 0x14, ORIYA),
    row(0x15, 0x3C, NONE, 0x58, DEVANAGARI),
    row(0x16, 0x3C, NONE, 0x59, DEVANAGARI | GURMUKHI),
    row(0x17, 0x3C, NONE, 0x5A, DEVANAGARI | GURMUKHI),
    row(0x1C, 0x3C, NONE, 0x5B, DEVANAGARI | GURMUKHI),
    row(0x21, 0x3C, NONE, 0x5C, DEVANAGARI | BENGALI | ORIYA),
    row(0x22, 0x3C, NONE, 0x5D, DEVANAGARI | BENGALI | ORIYA),
    row(0x23, 0x4D, 0xFF, 0x7A, MALAYALAM),
    row(0x24, 0x4D, 0xFF, 0x4E, BENGALI),
    row(0x28, 0x3C, NONE, 0x29, DEVANAGARI),
    row(0x28, 0x4D, 0xFF, 0x7B, MALAYALAM),
    row(0x2B, 0x3C, NONE, 0x5E, DEVANAGARI | GURMUKHI),
    row(0x2F, 0x3C, NONE, 0x5F, DEVANAGARI | BENGALI),
    row(0x2C, 0x41, 0x41, 0x0B, TELUGU),
    row(0x30, 0x3C, NONE, 0x31, DEVANAGARI),
    row(0x30, 0x4D, 0xFF, 0x7C, MALAYALAM),
    row(0x32, 0x4D, 0xFF, 0x7D, MALAYALAM),
    row(0x33, 0x3C, NONE, 0x34, DEVANAGARI),
    row(0x33, 0x4D, 0xFF, 0x7E, MALAYALAM),
    row(0x35, 0x41, NONE, 0x2E, TELUGU),
    row(0x3E, 0x45, NONE, 0x49, DEVANAGARI | GUJARATI),
    row(0x3E, 0x46, NONE, 0x4A, DEVANAGARI),
    row(0x3E, 0x47, NONE, 0x4B, DEVANAGARI | GUJARATI),
    row(0x3E, 0x48, NONE, 0x4C, DEVANAGARI | GUJARATI),
    row(0x3F, 0x55, NONE, 0x40, KANNADA),
    row(0x41, 0x41, NONE, 0x42, GURMUKHI),
    row(0x46, 0x3E, NONE, 0x4A, TAMIL | MALAYALAM),
    row(0x46, 0x42, 0x55, 0x4B, KANNADA),
    row(0x46, 0x42, NONE, 0x4A, KANNADA),
    row(0x46, 0x46, NONE, 0x48, MALAYALAM),
    row(0x46, 0x55, NONE, 0x47, TELUGU | KANNADA),
    row(0x46, 0x56, NONE, 0x48, TELUGU | KANNADA),
    row(0x46, 0x57, NONE, 0x4C, TAMIL | MALAYALAM),
    row(0x47, 0x3E, NONE, 0x4B, BENGALI | ORIYA | TAMIL | MALAYALAM),
    row(0x47, 0x57, NONE, 0x4C, BENGALI | ORIYA),
    row(0x4A, 0x55, NONE, 0x4B, KANNADA),
    row(0x72, 0x3F, NONE, 0x07, GURMUKHI),
    row(0x72, 0x40, NONE, 0x08, GURMUKHI),
    row(0x72, 0x47, NONE, 0x0F, GURMUKHI),
    row(0x73, 0x41, NONE, 0x09, GURMUKHI),
    row(0x73, 0x42, NONE, 0x0A, GURMUKHI),
    row(0x73, 0x4B, NONE, 0x13, GURMUKHI),
];

/// The script block a unit lies in: its index among the nine, or `None`.
fn block_of(unit: u16) -> Option<u16> {
    (0x0900..0x0d80)
        .contains(&unit)
        .then(|| (unit - 0x0900) >> 7)
}

/// `IndicNormalizer.normalize`.
pub(crate) fn normalize_indic(term: &mut Vec<u16>) {
    let mut read = 0;
    let mut write = 0;
    while read < term.len() {
        let mut unit = term[read];
        let mut consumed = 1;
        if let Some(block) = block_of(unit) {
            let flag = 1 << block;
            let relative = unit - base(block);
            if DECOMPOSITIONS
                .iter()
                .any(|entry| entry.first == relative && entry.scripts & flag != 0)
                && let Some((composed, count)) = compose(&term[read..], block)
            {
                unit = composed;
                consumed = count;
            }
        }
        term[write] = unit;
        write += 1;
        read += consumed;
    }
    term.truncate(write);
}

/// The first unit of a block.
const fn base(block: u16) -> u16 {
    0x0900 + (block << 7)
}

/// `IndicNormalizer.compose`: the first decomposition of this script that
/// starts with `slice[0]` and matches what follows, returning `(composed, consumed)`.
fn compose(slice: &[u16], block: u16) -> Option<(u16, usize)> {
    if slice.len() < 2 || block_of(slice[1]) != Some(block) {
        return None;
    }
    let base = base(block);
    let flag = 1 << block;
    let first = slice[0] - base;
    let second = slice[1] - base;
    let third: i32 = match slice.get(2) {
        Some(0x200d) => 0xff,
        Some(&unit) if block_of(unit) == Some(block) => i32::from(unit) - i32::from(base),
        _ => -1,
    };
    let entry = DECOMPOSITIONS.iter().find(|entry| {
        entry.first == first
            && entry.scripts & flag != 0
            && entry.second == second
            && (entry.third < 0 || i32::from(entry.third) == third)
    })?;
    let consumed = if entry.third >= 0 { 3 } else { 2 };
    Some((base + entry.composed, consumed))
}

#[cfg(test)]
mod tests {
    use super::{normalize_hindi, normalize_indic};

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn hindi_turns_dead_n_into_bindu() {
        let mut term = units("\u{0928}\u{094d}");
        normalize_hindi(&mut term);
        assert_eq!(term, units("\u{0902}"));
    }

    #[test]
    fn indic_composes_within_one_block_only() {
        let mut term = units("\u{0905}\u{093e}");
        normalize_indic(&mut term);
        assert_eq!(term, units("\u{0906}"));
        let mut mixed = units("\u{0905}\u{09be}");
        normalize_indic(&mut mixed);
        assert_eq!(mixed, units("\u{0905}\u{09be}"));
    }

    #[test]
    fn normalizes_100k_char_indic_tokens_in_linear_time() {
        let mut hindi = units(&"\u{094d}".repeat(100_000));
        normalize_hindi(&mut hindi);
        assert_eq!(hindi, [] as [u16; 0]);

        let mut indic = units(&"\u{0905}\u{093e}".repeat(50_000));
        normalize_indic(&mut indic);
        assert_eq!(indic, units(&"\u{0906}".repeat(50_000)));
    }
}
