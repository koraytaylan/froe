//! The decompositions `java.text.Normalizer` (the JDK's internal ICU) makes,
//! as the collator uses them: `NormalizerBase` in `NONE`, `NFD` and `NFKD`
//! modes, and the raw data `NormalizerImpl` reads.
//!
//! `data/jdk/collation-normalization.bin` was written inside the pinned image
//! (Temurin 21.0.10, Unicode 15.0) by `CollationData.java`, kept beside the
//! vectors in `tests/fixtures/lucene-custom-analysis/`: every non-zero
//! `UCharacter.getCombiningClass`, and `Normalizer.normalize(c, NFD)` and
//! `Normalizer.normalize(c, NFKD)` of every code point they change, Hangul
//! syllables excepted (those decompose algorithmically). The extractor also
//! checked that `Normalizer2.getNFDInstance().getDecomposition(c)` is that NFD
//! string whenever it is not `null`, and that `sun.text.ComposedCharIter`
//! enumerates exactly [`composed_characters`].
//!
//! A whole-string decomposition is the concatenation of the code points'
//! decompositions with every run of non-starters stably sorted by combining
//! class. `NormalizerBase` walks the text segment by segment, but a
//! decomposition never crosses a segment boundary, so the walk sees the same
//! code points as the whole-string form.

use std::sync::OnceLock;

use super::super::super::jdk_character::{code_point_at, push_code_point};

/// `Collator.NO_DECOMPOSITION`, `CANONICAL_DECOMPOSITION`,
/// `FULL_DECOMPOSITION` as the normalizer modes `CollatorUtilities` maps them
/// to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decomposition {
    /// `NormalizerBase.NONE`.
    None,
    /// `NormalizerBase.NFD`.
    Canonical,
    /// `NormalizerBase.NFKD`.
    Full,
}

/// The decoded data.
struct Data {
    /// `(code point, combining class)`, ascending, non-zero classes only.
    combining_classes: Vec<(u32, u8)>,
    /// `(code point, NFD)`, ascending.
    canonical: Vec<(u32, Vec<u32>)>,
    /// `(code point, NFKD)`, ascending.
    compatibility: Vec<(u32, Vec<u32>)>,
    /// `ComposedCharIter`'s `(character, decomposition)` list.
    composed: Vec<(u32, Vec<u16>)>,
}

/// The data, decoded on first use.
static DATA: OnceLock<Data> = OnceLock::new();

/// The decoded data.
fn data() -> &'static Data {
    DATA.get_or_init(|| decode(include_bytes!("../../data/jdk/collation-normalization.bin")))
}

/// Reads one big-endian `u32` (`DataOutputStream.writeInt`) and advances.
fn next_u32(bytes: &[u8], at: &mut usize) -> u32 {
    let value = u32::from_be_bytes([bytes[*at], bytes[*at + 1], bytes[*at + 2], bytes[*at + 3]]);
    *at += 4;
    value
}

/// Reads one decomposition section.
fn next_map(bytes: &[u8], at: &mut usize) -> Vec<(u32, Vec<u32>)> {
    let count = next_u32(bytes, at) as usize;
    let mut map = Vec::with_capacity(count);
    for _ in 0..count {
        let point = next_u32(bytes, at);
        let length = usize::from(bytes[*at]);
        *at += 1;
        let points = (0..length).map(|_| next_u32(bytes, at)).collect();
        map.push((point, points));
    }
    map
}

/// Decodes `collation-normalization.bin`.
fn decode(bytes: &[u8]) -> Data {
    assert_eq!(&bytes[..4], b"JNRM", "collation-normalization.bin");
    let mut at = 4;
    let count = next_u32(bytes, &mut at) as usize;
    let mut combining_classes = Vec::with_capacity(count);
    for _ in 0..count {
        let point = next_u32(bytes, &mut at);
        combining_classes.push((point, bytes[at]));
        at += 1;
    }
    let canonical = next_map(bytes, &mut at);
    let compatibility = next_map(bytes, &mut at);
    let composed = canonical
        .iter()
        .filter(|(point, _)| in_composed_range(*point))
        .map(|(point, points)| {
            let mut units = Vec::new();
            for &decomposed in points {
                push_code_point(&mut units, decomposed);
            }
            (*point, units)
        })
        .collect();
    Data {
        combining_classes,
        canonical,
        compatibility,
        composed,
    }
}

/// `NormalizerImpl.getDecompose`'s scan: it skips `U+30FF..U+F8FF`,
/// `U+115BC..U+1D15D` and `U+1D1C1..U+2F7FF` "to save startup time", and stops
/// before `U+2FA1E`.
fn in_composed_range(point: u32) -> bool {
    point < 0x30ff
        || (0xf900..0x1_15bc).contains(&point)
        || (0x1_d15e..0x1_d1c1).contains(&point)
        || (0x2_f800..0x2_fa1e).contains(&point)
}

/// `ComposedCharIter`: every character with a canonical decomposition in the
/// scanned ranges, ascending, with its full NFD as UTF-16.
pub(crate) fn composed_characters() -> &'static [(u32, Vec<u16>)] {
    &data().composed
}

/// `UCharacter.getCombiningClass(point)`.
pub(crate) fn combining_class(point: u32) -> u8 {
    let classes = &data().combining_classes;
    classes
        .binary_search_by_key(&point, |(first, _)| *first)
        .map_or(0, |index| classes[index].1)
}

/// The first precomposed Hangul syllable.
const HANGUL_FIRST: u32 = 0xac00;
/// The last precomposed Hangul syllable.
const HANGUL_LAST: u32 = 0xd7a3;
/// The first leading consonant jamo.
const LEADING_FIRST: u32 = 0x1100;
/// The first vowel jamo.
const VOWEL_FIRST: u32 = 0x1161;
/// One before the first trailing consonant jamo.
const TRAILING_BASE: u32 = 0x11a7;
/// Trailing consonants per vowel, counting none.
const TRAILING_COUNT: u32 = 28;
/// Syllables per leading consonant.
const VOWEL_TRAILING_COUNT: u32 = 21 * TRAILING_COUNT;

/// Whether `unit` is a precomposed Hangul syllable.
pub(crate) fn is_hangul_syllable(point: u32) -> bool {
    (HANGUL_FIRST..=HANGUL_LAST).contains(&point)
}

/// Appends the full decomposition of `point` (itself when it has none).
fn push_decomposition(points: &mut Vec<u32>, point: u32, mode: Decomposition) {
    if mode == Decomposition::None {
        points.push(point);
        return;
    }
    if is_hangul_syllable(point) {
        let index = point - HANGUL_FIRST;
        points.push(LEADING_FIRST + index / VOWEL_TRAILING_COUNT);
        points.push(VOWEL_FIRST + (index % VOWEL_TRAILING_COUNT) / TRAILING_COUNT);
        let trailing = index % TRAILING_COUNT;
        if trailing != 0 {
            points.push(TRAILING_BASE + trailing);
        }
        return;
    }
    let map = if mode == Decomposition::Full {
        &data().compatibility
    } else {
        &data().canonical
    };
    match map.binary_search_by_key(&point, |(first, _)| *first) {
        Ok(index) => points.extend_from_slice(&map[index].1),
        Err(_) => points.push(point),
    }
}

/// `Normalizer2.getNFDInstance().getDecomposition(point)`: the full canonical
/// decomposition, or `None` when the code point has none.
pub(crate) fn canonical_decomposition(point: u32) -> Option<Vec<u32>> {
    if is_hangul_syllable(point) {
        let mut points = Vec::with_capacity(3);
        push_decomposition(&mut points, point, Decomposition::Canonical);
        return Some(points);
    }
    let map = &data().canonical;
    map.binary_search_by_key(&point, |(first, _)| *first)
        .ok()
        .map(|index| map[index].1.clone())
}

/// The code points of `units` as the normalizer in `mode` yields them:
/// `Character.codePointAt` stepping for `NONE`, decomposition and canonical
/// ordering otherwise. Unpaired surrogates pass through as starters.
pub(crate) fn normalized_code_points(units: &[u16], mode: Decomposition) -> Vec<u32> {
    let mut points = Vec::with_capacity(units.len());
    let mut at = 0;
    while at < units.len() {
        let point = code_point_at(units, at, units.len());
        at += if point >= 0x1_0000 { 2 } else { 1 };
        push_decomposition(&mut points, point, mode);
    }
    if mode != Decomposition::None {
        canonical_order(&mut points);
    }
    points
}

/// Stably sorts every run of non-starters by combining class.
fn canonical_order(points: &mut [u32]) {
    let mut start = 0;
    while start < points.len() {
        if combining_class(points[start]) == 0 {
            start += 1;
            continue;
        }
        let mut end = start;
        while end < points.len() && combining_class(points[end]) != 0 {
            end += 1;
        }
        points[start..end].sort_by_key(|point| combining_class(*point));
        start = end;
    }
}

/// `Normalizer.normalize(text, NFD | NFKD)`, or `text` for `NONE`, as UTF-16.
pub(crate) fn normalize(units: &[u16], mode: Decomposition) -> Vec<u16> {
    if mode == Decomposition::None {
        return units.to_vec();
    }
    let mut normalized = Vec::with_capacity(units.len());
    for point in normalized_code_points(units, mode) {
        push_code_point(&mut normalized, point);
    }
    normalized
}
