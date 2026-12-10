//! The Unicode decoders: `UTF_8.Decoder`, `CESU_8.Decoder`,
//! `UnicodeDecoder` (the four UTF-16 charsets) and `UTF_32Coder.Decoder`
//! (the five UTF-32 charsets).

use super::{ByteBuf, CharBuf, CoderResult, DecodeLoop, tables};

/// `(b & 0xc0) != 0x80` on a sign-extended byte.
fn not_continuation(byte: i32) -> bool {
    (byte & 0xc0) != 0x80
}

/// `isMalformed3_2(b1, b2)`.
fn malformed3_2(b1: i32, b2: i32) -> bool {
    (b1 == -32 && (b2 & 0xe0) == 0x80) || (b2 & 0xc0) != 0x80
}

/// `malformedN(src, nb)` for the sequence at `at`.
fn malformed_n(array: &[u8], at: usize, length: usize) -> CoderResult {
    let signed = |offset: usize| i32::from(array[at + offset] as i8);
    match length {
        3 => {
            let (b1, b2) = (signed(0), signed(1));
            if (b1 == -32 && (b2 & 0xe0) == 0x80) || not_continuation(b2) {
                CoderResult::Malformed(1)
            } else {
                CoderResult::Malformed(2)
            }
        }
        4 => {
            let b1 = i32::from(array[at]);
            let b2 = i32::from(array[at + 1]);
            if b1 > 0xf4
                || (b1 == 0xf0 && !(0x90..=0xbf).contains(&b2))
                || (b1 == 0xf4 && (b2 & 0xf0) != 0x80)
                || not_continuation(b2)
            {
                CoderResult::Malformed(1)
            } else if not_continuation(signed(2)) {
                CoderResult::Malformed(2)
            } else {
                CoderResult::Malformed(3)
            }
        }
        _ => CoderResult::Malformed(1),
    }
}

/// `xflow(src, sp, sl, dst, dp, nb)`.
fn xflow(src: &ByteBuf<'_>, needed: usize) -> CoderResult {
    if needed == 0 || src.remaining() < needed {
        CoderResult::Underflow
    } else {
        CoderResult::Overflow
    }
}

/// The two-byte form, shared by UTF-8 and CESU-8.
fn two_byte(b1: i32, b2: i32) -> u16 {
    (((b1 << 6) ^ b2) ^ ((-64_i32 << 6) ^ -128_i32)) as u16
}

/// The three-byte form, shared by UTF-8 and CESU-8.
fn three_byte(b1: i32, b2: i32, b3: i32) -> u16 {
    ((b1 << 12) ^ (b2 << 6) ^ (b3 ^ ((-32_i32 << 12) ^ (-128_i32 << 6) ^ -128_i32))) as u16
}

/// `UTF_8.Decoder` (`CESU_8.Decoder` when `cesu`).
fn decode_utf8(src: &mut ByteBuf<'_>, dst: &mut CharBuf<'_>, cesu: bool) -> CoderResult {
    let array = src.array;
    while src.position < src.limit {
        let sp = src.position;
        let b1 = i32::from(array[sp] as i8);
        let signed = |offset: usize| i32::from(array[sp + offset] as i8);
        if b1 >= 0 {
            if dst.remaining() == 0 {
                return xflow(src, 1);
            }
            dst.put(b1 as u16);
            src.position += 1;
        } else if (b1 >> 5) == -2 && (b1 & 0x1e) != 0 {
            if src.remaining() < 2 || dst.remaining() == 0 {
                return xflow(src, 2);
            }
            let b2 = signed(1);
            if not_continuation(b2) {
                return CoderResult::Malformed(1);
            }
            dst.put(two_byte(b1, b2));
            src.position += 2;
        } else if (b1 >> 4) == -2 {
            let remaining = src.remaining();
            if remaining < 3 || dst.remaining() == 0 {
                if remaining > 1 && malformed3_2(b1, signed(1)) {
                    return CoderResult::Malformed(1);
                }
                return xflow(src, 3);
            }
            let (b2, b3) = (signed(1), signed(2));
            if (b1 == -32 && (b2 & 0xe0) == 0x80) || not_continuation(b2) || not_continuation(b3) {
                return malformed_n(array, sp, 3);
            }
            let unit = three_byte(b1, b2, b3);
            if !cesu && (0xd800..=0xdfff).contains(&unit) {
                return CoderResult::Malformed(3);
            }
            dst.put(unit);
            src.position += 3;
        } else if !cesu && (b1 >> 3) == -2 {
            if let Some(result) = four_byte(src, dst) {
                return result;
            }
        } else {
            return malformed_n(array, sp, 1);
        }
    }
    xflow(src, 0)
}

/// UTF-8's four-byte branch: `None` once the pair is written.
fn four_byte(src: &mut ByteBuf<'_>, dst: &mut CharBuf<'_>) -> Option<CoderResult> {
    let array = src.array;
    let sp = src.position;
    let remaining = src.remaining();
    if remaining < 4 || dst.remaining() < 2 {
        let b1 = i32::from(array[sp]);
        if b1 > 0xf4 || (remaining > 1 && malformed4_2(b1, i32::from(array[sp + 1]))) {
            return Some(CoderResult::Malformed(1));
        }
        if remaining > 2 && not_continuation(i32::from(array[sp + 2] as i8)) {
            return Some(CoderResult::Malformed(2));
        }
        return Some(xflow(src, 4));
    }
    let signed = |offset: usize| i32::from(array[sp + offset] as i8);
    let (b1, b2, b3, b4) = (signed(0), signed(1), signed(2), signed(3));
    let code_point = (b1 << 18)
        ^ (b2 << 12)
        ^ (b3 << 6)
        ^ (b4 ^ ((-16_i32 << 18) ^ (-128_i32 << 12) ^ (-128_i32 << 6) ^ -128_i32));
    if not_continuation(b2)
        || not_continuation(b3)
        || not_continuation(b4)
        || !(0x10000..0x11_0000).contains(&code_point)
    {
        return Some(malformed_n(array, sp, 4));
    }
    push_supplementary(dst, code_point as u32);
    src.position += 4;
    None
}

/// `isMalformed4_2(b1, b2)` on unsigned bytes.
fn malformed4_2(b1: i32, b2: i32) -> bool {
    (b1 == 0xf0 && !(0x90..=0xbf).contains(&b2))
        || (b1 == 0xf4 && (b2 & 0xf0) != 0x80)
        || (b2 & 0xc0) != 0x80
}

/// `Character.highSurrogate(cp)`, `lowSurrogate(cp)`.
pub(super) fn push_supplementary(dst: &mut CharBuf<'_>, code_point: u32) {
    dst.put((((code_point - 0x10000) >> 10) + 0xd800) as u16);
    dst.put((((code_point - 0x10000) & 0x3ff) + 0xdc00) as u16);
}

/// `UTF_8.Decoder`.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Utf8;

impl DecodeLoop for Utf8 {
    fn decode_loop(&mut self, src: &mut ByteBuf<'_>, dst: &mut CharBuf<'_>) -> CoderResult {
        decode_utf8(src, dst, false)
    }
}

/// `CESU_8.Decoder`.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Cesu8;

impl DecodeLoop for Cesu8 {
    fn decode_loop(&mut self, src: &mut ByteBuf<'_>, dst: &mut CharBuf<'_>) -> CoderResult {
        decode_utf8(src, dst, true)
    }
}

/// `UnicodeDecoder`'s byte orders.
const NONE: i64 = 0;
const BIG: i64 = 1;
const LITTLE: i64 = 2;

/// `UnicodeDecoder`: UTF-16 with or without a byte-order mark.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Utf16 {
    expected: i64,
    current: i64,
    default: i64,
}

impl Utf16 {
    /// The decoder whose fields are recorded under `prefix`.
    pub(super) fn load(prefix: &str) -> Self {
        let expected = tables::scalar(&format!("{prefix}expectedByteOrder"));
        Self {
            expected,
            current: expected,
            default: tables::scalar(&format!("{prefix}defaultByteOrder")),
        }
    }

    fn unit(&self, b1: u8, b2: u8) -> u16 {
        if self.current == BIG {
            u16::from_be_bytes([b1, b2])
        } else {
            u16::from_be_bytes([b2, b1])
        }
    }
}

impl DecodeLoop for Utf16 {
    fn decode_loop(&mut self, src: &mut ByteBuf<'_>, dst: &mut CharBuf<'_>) -> CoderResult {
        // `mark` is `src.position`; the reads run ahead of it.
        while src.limit - src.position > 1 {
            let at = src.position;
            let (b1, b2) = (src.array[at], src.array[at + 1]);
            if self.current == NONE {
                match u16::from_be_bytes([b1, b2]) {
                    0xfeff => {
                        self.current = BIG;
                        src.position += 2;
                        continue;
                    }
                    0xfffe => {
                        self.current = LITTLE;
                        src.position += 2;
                        continue;
                    }
                    _ => self.current = self.default,
                }
            }
            let unit = self.unit(b1, b2);
            if (0xd800..=0xdfff).contains(&unit) {
                if unit >= 0xdc00 {
                    return CoderResult::Malformed(2);
                }
                if src.limit - at - 2 < 2 {
                    return CoderResult::Underflow;
                }
                let low = self.unit(src.array[at + 2], src.array[at + 3]);
                if !(0xdc00..=0xdfff).contains(&low) {
                    return CoderResult::Malformed(4);
                }
                if dst.remaining() < 2 {
                    return CoderResult::Overflow;
                }
                src.position += 4;
                dst.put(unit);
                dst.put(low);
                continue;
            }
            if dst.remaining() == 0 {
                return CoderResult::Overflow;
            }
            src.position += 2;
            dst.put(unit);
        }
        CoderResult::Underflow
    }

    fn reset(&mut self) {
        self.current = self.expected;
    }
}

/// `UTF_32Coder.Decoder`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Utf32 {
    expected: i64,
    current: i64,
}

impl Utf32 {
    /// The decoder whose fields are recorded under `prefix`.
    pub(super) fn load(prefix: &str) -> Self {
        Self {
            expected: tables::scalar(&format!("{prefix}expectedBO")),
            current: NONE,
        }
    }

    fn code_point(&self, bytes: &[u8]) -> i32 {
        let bytes = [bytes[0], bytes[1], bytes[2], bytes[3]];
        if self.current == BIG {
            i32::from_be_bytes(bytes)
        } else {
            i32::from_le_bytes(bytes)
        }
    }
}

impl DecodeLoop for Utf32 {
    fn decode_loop(&mut self, src: &mut ByteBuf<'_>, dst: &mut CharBuf<'_>) -> CoderResult {
        if src.remaining() < 4 {
            return CoderResult::Underflow;
        }
        if self.current == NONE {
            let at = src.position;
            let first = i32::from_be_bytes([
                src.array[at],
                src.array[at + 1],
                src.array[at + 2],
                src.array[at + 3],
            ]);
            if first == 0xfeff && self.expected != LITTLE {
                self.current = BIG;
                src.position += 4;
            } else if first == 0xfffe_0000_u32 as i32 && self.expected != BIG {
                self.current = LITTLE;
                src.position += 4;
            } else if self.expected == NONE {
                self.current = BIG;
            } else {
                self.current = self.expected;
            }
        }
        while src.remaining() >= 4 {
            let code_point = self.code_point(&src.array[src.position..src.position + 4]);
            if (0..0x10000).contains(&code_point) {
                if dst.remaining() == 0 {
                    return CoderResult::Overflow;
                }
                dst.put(code_point as u16);
            } else if (0x10000..0x11_0000).contains(&code_point) {
                if dst.remaining() < 2 {
                    return CoderResult::Overflow;
                }
                push_supplementary(dst, code_point as u32);
            } else {
                return CoderResult::Malformed(4);
            }
            src.position += 4;
        }
        CoderResult::Underflow
    }

    fn reset(&mut self) {
        self.current = NONE;
    }
}
