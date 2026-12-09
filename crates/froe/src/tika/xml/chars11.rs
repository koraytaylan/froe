//! `util.XML11Char`: the XML 1.1 character classes the XML 1.1 scanners
//! test, from `XML11CHARS` as its static initializer fills it (the ranges
//! below are that initializer's `Arrays.fill` calls, in order).

use std::sync::OnceLock;

const VALID: u8 = 0x01;
const SPACE: u8 = 0x02;
const NAME_START: u8 = 0x04;
const NAME: u8 = 0x08;
const CONTROL: u8 = 0x10;
const CONTENT: u8 = 0x20;
const NCNAME_START: u8 = 0x40;

/// `[from, to)` filled with the mask bits.
const FILLS: [(u32, u32, u8); 56] = [
    (0x0001, 0x0009, 0x11),
    (0x0009, 0x000a, 0x23),
    (0x000a, 0x000b, 0x03),
    (0x000b, 0x000d, 0x11),
    (0x000d, 0x000e, 0x03),
    (0x000e, 0x0020, 0x11),
    (0x0020, 0x0021, 0x23),
    (0x0021, 0x0026, 0x21),
    (0x0026, 0x0027, 0x01),
    (0x0027, 0x002d, 0x21),
    (0x002d, 0x002f, 0xa9),
    (0x002f, 0x0030, 0x21),
    (0x0030, 0x003a, 0xa9),
    (0x003a, 0x003b, 0x2d),
    (0x003b, 0x003c, 0x21),
    (0x003c, 0x003d, 0x01),
    (0x003d, 0x0041, 0x21),
    (0x0041, 0x005b, 0xed),
    (0x005b, 0x005d, 0x21),
    (0x005d, 0x005e, 0x01),
    (0x005e, 0x005f, 0x21),
    (0x005f, 0x0060, 0xed),
    (0x0060, 0x0061, 0x21),
    (0x0061, 0x007b, 0xed),
    (0x007b, 0x007f, 0x21),
    (0x007f, 0x0085, 0x11),
    (0x0085, 0x0086, 0x23),
    (0x0086, 0x00a0, 0x11),
    (0x00a0, 0x00b7, 0x21),
    (0x00b7, 0x00b8, 0xa9),
    (0x00b8, 0x00c0, 0x21),
    (0x00c0, 0x00d7, 0xed),
    (0x00d7, 0x00d8, 0x21),
    (0x00d8, 0x00f7, 0xed),
    (0x00f7, 0x00f8, 0x21),
    (0x00f8, 0x0300, 0xed),
    (0x0300, 0x0370, 0xa9),
    (0x0370, 0x037e, 0xed),
    (0x037e, 0x037f, 0x21),
    (0x037f, 0x2000, 0xed),
    (0x2000, 0x200c, 0x21),
    (0x200c, 0x200e, 0xed),
    (0x200e, 0x2028, 0x21),
    (0x2028, 0x2029, 0x23),
    (0x2029, 0x203f, 0x21),
    (0x203f, 0x2041, 0xa9),
    (0x2041, 0x2070, 0x21),
    (0x2070, 0x2190, 0xed),
    (0x2190, 0x2c00, 0x21),
    (0x2c00, 0x2ff0, 0xed),
    (0x2ff0, 0x3001, 0x21),
    (0x3001, 0xd800, 0xed),
    (0xe000, 0xf900, 0x21),
    (0xf900, 0xfdd0, 0xed),
    (0xfdd0, 0xfdf0, 0x21),
    (0xfdf0, 0xfffe, 0xed),
];

fn table() -> &'static [u8] {
    static TABLE: OnceLock<Vec<u8>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = vec![0_u8; 0x10000];
        for (from, to, mask) in FILLS {
            table[from as usize..to as usize].fill(mask);
        }
        table
    })
}

/// Whether the BMP character `c` has any of `mask`'s bits.
fn has(c: i32, mask: u8) -> bool {
    (0..0x10000).contains(&c) && table()[c as usize] & mask != 0
}

/// Whether `c` is a supplementary code point (`0x10000..=0x10FFFF`).
fn supplementary(c: i32) -> bool {
    (0x10000..=0x0010_FFFF).contains(&c)
}

/// Whether `c` is a supplementary name character (`0x10000..0xF0000`).
fn supplementary_name(c: i32) -> bool {
    (0x10000..0xF0000).contains(&c)
}

/// `isXML11Space(c)`.
pub(super) fn is_space(c: i32) -> bool {
    has(c, SPACE)
}

/// `isXML11Valid(c)`.
pub(super) fn is_valid(c: i32) -> bool {
    has(c, VALID) || supplementary(c)
}

/// `isXML11ValidLiteral(c)`: valid and not a control character.
pub(super) fn is_valid_literal(c: i32) -> bool {
    (has(c, VALID) && !has(c, CONTROL)) || supplementary(c)
}

/// `isXML11Content(c)`.
pub(super) fn is_content(c: i32) -> bool {
    has(c, CONTENT) || supplementary(c)
}

/// `isXML11InternalEntityContent(c)`.
pub(super) fn is_internal_entity_content(c: i32) -> bool {
    has(c, CONTROL | CONTENT) || supplementary(c)
}

/// `isXML11NameStart(c)`.
pub(super) fn is_name_start(c: i32) -> bool {
    has(c, NAME_START) || supplementary_name(c)
}

/// `isXML11Name(c)`.
pub(super) fn is_name(c: i32) -> bool {
    has(c, NAME) || supplementary_name(c)
}

/// `isXML11NCNameStart(c)`.
pub(super) fn is_ncname_start(c: i32) -> bool {
    has(c, NCNAME_START) || supplementary_name(c)
}

/// `isXML11NameHighSurrogate(c)`.
pub(super) fn is_name_high_surrogate(c: i32) -> bool {
    (0xD800..=0xDB7F).contains(&c)
}

/// `XMLChar.supplemental(high, low)`.
pub(super) fn supplemental(high: i32, low: i32) -> i32 {
    (high - 0xD800) * 0x400 + (low - 0xDC00) + 0x10000
}
