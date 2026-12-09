//! Unicode NFC, as `java.text.Normalizer` computes it, for `(?c)` —
//! `docs/analysis/java-regex.md` §5.8.
//!
//! Only `NFCCharProperty` needs it, on one grapheme at a time: decompose
//! canonically (Hangul syllables algorithmically), put the marks in
//! canonical order, and recompose. The generator re-ran this algorithm
//! against the JDK on every decomposable code point followed by every
//! combining mark before writing the tables.

use super::unicode::{combining_class, compose, decomposition};

const HANGUL_FIRST: u32 = 0xAC00;
const HANGUL_LAST: u32 = 0xD7A3;
const LEADING_FIRST: u32 = 0x1100;
const VOWEL_FIRST: u32 = 0x1161;
const TRAILING_BEFORE_FIRST: u32 = 0x11A7;
const VOWEL_COUNT: u32 = 21;
const TRAILING_COUNT: u32 = 28;

/// The NFC form of `points`.
pub(super) fn nfc(points: &[u32]) -> Vec<u32> {
    let mut decomposed = Vec::with_capacity(points.len() * 2);
    for &point in points {
        decompose(point, &mut decomposed);
    }
    order_canonically(&mut decomposed);
    recompose(&decomposed)
}

fn decompose(point: u32, into: &mut Vec<u32>) {
    if (HANGUL_FIRST..=HANGUL_LAST).contains(&point) {
        let index = point - HANGUL_FIRST;
        into.push(LEADING_FIRST + index / (VOWEL_COUNT * TRAILING_COUNT));
        into.push(VOWEL_FIRST + index % (VOWEL_COUNT * TRAILING_COUNT) / TRAILING_COUNT);
        if !index.is_multiple_of(TRAILING_COUNT) {
            into.push(TRAILING_BEFORE_FIRST + index % TRAILING_COUNT);
        }
    } else if let Some(parts) = decomposition(point) {
        into.extend_from_slice(parts);
    } else {
        into.push(point);
    }
}

/// Sorts each run of non-starters by combining class, stably.
fn order_canonically(points: &mut [u32]) {
    for end in 1..points.len() {
        let mut at = end;
        while at > 0 {
            let before = combining_class(points[at - 1]);
            let here = combining_class(points[at]);
            if here == 0 || before <= here {
                break;
            }
            points.swap(at - 1, at);
            at -= 1;
        }
    }
}

/// Canonical composition: each code point joins the last starter unless a
/// code point between them blocks it.
fn recompose(points: &[u32]) -> Vec<u32> {
    let mut composed: Vec<u32> = Vec::with_capacity(points.len());
    let mut starter: Option<usize> = None;
    let mut last_class: Option<u8> = None;
    for &point in points {
        let class = combining_class(point);
        if let (Some(at), Some(last)) = (starter, last_class)
            && (last < class || last == 0)
            && let Some(joined) = compose_pair(composed[at], point)
        {
            composed[at] = joined;
            continue;
        }
        if class == 0 {
            starter = Some(composed.len());
        }
        last_class = Some(class);
        composed.push(point);
    }
    composed
}

fn compose_pair(first: u32, second: u32) -> Option<u32> {
    let leading = LEADING_FIRST..LEADING_FIRST + 19;
    let vowels = VOWEL_FIRST..VOWEL_FIRST + VOWEL_COUNT;
    if leading.contains(&first) && vowels.contains(&second) {
        let index = (first - LEADING_FIRST) * VOWEL_COUNT + (second - VOWEL_FIRST);
        return Some(HANGUL_FIRST + index * TRAILING_COUNT);
    }
    let is_lv = (HANGUL_FIRST..=HANGUL_LAST).contains(&first)
        && (first - HANGUL_FIRST).is_multiple_of(TRAILING_COUNT);
    if is_lv
        && (TRAILING_BEFORE_FIRST + 1..TRAILING_BEFORE_FIRST + TRAILING_COUNT).contains(&second)
    {
        return Some(first + (second - TRAILING_BEFORE_FIRST));
    }
    compose(first, second)
}
