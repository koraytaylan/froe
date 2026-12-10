//! The Unicode foundation every Java-faithful text component in froe shares:
//! `java.lang.Character`'s answers ([`character`]) and `java.text.Normalizer`
//! ([`normalizer`]), both as the pinned image's Java SE 21 gives them
//! (Unicode 15.0).
//!
//! Spec: `docs/clean-room/spec-java-string-character.md` §2 and
//! `docs/clean-room/spec-java-normalizer.md`; the API is described in
//! `docs/clean-room/unicode-foundation.md`. Probe corpus:
//! `tests/fixtures/clean-room/wp1-unicode/`.
//!
//! Written clean-room; no JDK or prior-port source consulted.
//!
//! Text is UTF-16 code units wherever Java's is, and code points are `u32`.
//! A code point in the surrogate range stands for an unpaired surrogate
//! unit, which every function here treats as Java does: type `SURROGATE`,
//! no case mapping, combining class 0, no decomposition.

pub(crate) mod character;
pub(crate) mod normalizer;
#[cfg(test)]
pub(crate) mod parity_tests;

/// Decodes UTF-16 to code points as `String.codePoints()` does: a
/// well-formed pair is one supplementary code point, an unpaired surrogate
/// is its own value.
pub(crate) fn code_points(units: &[u16]) -> Vec<u32> {
    let mut points = Vec::with_capacity(units.len());
    let mut at = 0;
    while at < units.len() {
        let unit = units[at];
        if (0xD800..0xDC00).contains(&unit)
            && let Some(&next) = units.get(at + 1)
            && (0xDC00..0xE000).contains(&next)
        {
            points.push(0x1_0000 + ((u32::from(unit) - 0xD800) << 10) + (u32::from(next) - 0xDC00));
            at += 2;
        } else {
            points.push(u32::from(unit));
            at += 1;
        }
    }
    points
}

/// Appends `Character.toChars(point)`: two units for a supplementary code
/// point, one otherwise (a surrogate-range value is its own unit).
pub(crate) fn push_utf16(units: &mut Vec<u16>, point: u32) {
    if point >= 0x1_0000 {
        let offset = point - 0x1_0000;
        units.push(0xD800 + (offset >> 10) as u16);
        units.push(0xDC00 + (offset & 0x3FF) as u16);
    } else {
        units.push(point as u16);
    }
}

/// Encodes code points to UTF-16 with [`push_utf16`].
pub(crate) fn to_utf16(points: &[u32]) -> Vec<u16> {
    let mut units = Vec::with_capacity(points.len());
    for &point in points {
        push_utf16(&mut units, point);
    }
    units
}
