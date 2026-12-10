//! Tests of the charsets against the image: the black-box vectors of
//! `tests/fixtures/java_charset/` (from `GenerateCharsetVectors.java`) and
//! the clean-room probes of `tests/fixtures/clean-room/wp4a-charsets/`.
//! Also the generator those vectors share, which other tests reuse.
//!
//! Written clean-room; no JDK or prior-port source consulted.

mod buffered;
mod fixtures;
mod probes;
mod reader;

/// `SplitMix64`, as `GenerateCharsetVectors.java` has it.
pub(crate) struct Random(pub(crate) u64);

impl Random {
    /// The next 64 bits.
    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A value in `0..n`.
    pub(crate) fn below(&mut self, n: u64) -> u64 {
        (self.next() >> 1) % n
    }
}

/// `ESC` sequences the generator writes after `0x1B`.
const ESCAPES: [&[u8]; 14] = [
    b"(B", b"(J", b"(I", b"$@", b"$B", b"$(D", b"$A", b"$)A", b"$)G", b"$*H", b"$+I", b"$)C", b"N",
    b"O",
];

/// Byte-order marks the generator writes.
const MARKS: [&[u8]; 5] = [
    &[0xFE, 0xFF],
    &[0xFF, 0xFE],
    &[0xEF, 0xBB, 0xBF],
    &[0x00, 0x00, 0xFE, 0xFF],
    &[0xFF, 0xFE, 0x00, 0x00],
];

/// `code_point` as UTF-8 bytes, any value below 0x110000 (surrogates
/// too, in their three-byte form).
pub(crate) fn push_utf8(out: &mut Vec<u8>, code_point: u32) {
    let low = |shift: u32| 0x80 | ((code_point >> shift) & 0x3F) as u8;
    match code_point {
        0..0x80 => out.push(code_point as u8),
        0x80..0x800 => out.extend([0xC0 | (code_point >> 6) as u8, low(0)]),
        0x800..0x1_0000 => out.extend([0xE0 | (code_point >> 12) as u8, low(6), low(0)]),
        _ => out.extend([0xF0 | (code_point >> 18) as u8, low(12), low(6), low(0)]),
    }
}

/// The generator's `random(length, seed)`: bytes mixing the shapes
/// decoders care about.
pub(crate) fn random(length: usize, seed: u64) -> Vec<u8> {
    let mut r = Random(seed);
    let mut out = Vec::with_capacity(length + 8);
    while out.len() < length {
        match r.below(16) {
            0..=5 => out.push(r.below(256) as u8),
            6 => out.push(b'a' + r.below(26) as u8),
            7 => {
                out.push(0x1B);
                out.extend_from_slice(ESCAPES[r.below(ESCAPES.len() as u64) as usize]);
            }
            8 => out.push(if r.below(2) == 0 { 0x0E } else { 0x0F }),
            9 => {
                out.push(if r.below(2) == 0 { 0x8E } else { 0x8F });
                for _ in 0..3 {
                    out.push(0xA1 + r.below(94) as u8);
                }
            }
            10 => {
                out.push(0x81 + r.below(126) as u8);
                out.push(0x30 + r.below(10) as u8);
                out.push(0x81 + r.below(126) as u8);
                out.push(0x30 + r.below(10) as u8);
            }
            11 => {
                out.push(0xA1 + r.below(94) as u8);
                out.push(0xA1 + r.below(94) as u8);
            }
            12 => push_utf8(&mut out, r.below(0x11_0000) as u32),
            13 => {
                let zeros = 1 + r.below(3) as usize;
                out.extend(std::iter::repeat_n(0, zeros));
            }
            14 => out.extend_from_slice(MARKS[r.below(MARKS.len() as u64) as usize]),
            _ => {
                out.push(0x80 + r.below(128) as u8);
                out.push(0x40 + r.below(0xBF) as u8);
            }
        }
    }
    out.truncate(length);
    out
}

/// Lower-case hex digits to bytes.
pub(crate) fn hex_bytes(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).expect("hex"))
        .collect()
}

/// Groups of four hex digits to units.
pub(crate) fn hex_units(text: &str) -> Vec<u16> {
    (0..text.len())
        .step_by(4)
        .map(|at| u16::from_str_radix(&text[at..at + 4], 16).expect("hex"))
        .collect()
}

/// The multi-byte families still decoded by the earlier port, through this
/// module's driver: replacement of a truncated end, a supplementary
/// character, and the character ISCII91 holds back, which `decode(ByteBuffer)`
/// flushes and an `InputStreamReader` drops.
#[test]
fn the_earlier_port_families_decode_through_the_driver() {
    use super::{Availability, Charset};
    let charset = |name| Charset::for_name(name).expect("a charset of the image");
    assert_eq!(
        charset("Shift_JIS").decode_complete(&[0x82, 0xa0, 0x82]),
        [0x3042, 0xfffd]
    );
    assert_eq!(
        charset("GB18030").decode_complete(&[0x90, 0x30, 0x81, 0x30]),
        [0xd800, 0xdc00]
    );
    let iscii = charset("x-ISCII91");
    assert_eq!(iscii.decode_complete(&[0x41, 0xa1]), [0x41, 0x0901]);
    assert_eq!(iscii.decode(&[0x41, 0xa1], Availability::Remaining), [0x41]);
}
