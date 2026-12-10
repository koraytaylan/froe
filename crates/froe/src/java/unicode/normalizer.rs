//! Unicode normalization as `java.text.Normalizer` performs it in the
//! pinned image (Java SE 21, Unicode 15.0): forms NFD, NFKD, NFC and NFKC
//! of UAX #15, over UTF-16 text that may hold unpaired surrogates.
//!
//! Spec: `docs/clean-room/spec-java-normalizer.md`. References: UAX #15
//! (revision 53, Unicode 15.0) §1–§3, §9 (canonical ordering) and §10
//! (Hangul); UnicodeData.txt and CompositionExclusions.txt 15.0, from which
//! `normalization.txt` is generated
//! (`tests/fixtures/clean-room/wp1-unicode/make-normalization-table.sh`);
//! the Javadoc of `java.text.Normalizer`. Probe corpus:
//! `tests/fixtures/clean-room/wp1-unicode/` (`NormalizerProbe.java`: every
//! code point in every form, the combining-class order sweep, hand-picked
//! strings and a seeded fuzz corpus).
//!
//! Written clean-room; no JDK or prior-port source consulted.
//!
//! An unpaired surrogate is a starter (combining class 0) with no
//! decomposition and composes with nothing, so it passes through unchanged
//! and blocks composition across it. Code points the 15.0 data does not
//! decompose are left alone, whatever later Unicode versions say.

use std::collections::HashMap;
use std::sync::OnceLock;

use super::{code_points, to_utf16};

/// A normalization form (`java.text.Normalizer.Form`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Form {
    /// Canonical decomposition, then canonical composition.
    Nfc,
    /// Canonical decomposition.
    Nfd,
    /// Compatibility decomposition, then canonical composition.
    Nfkc,
    /// Compatibility decomposition.
    Nfkd,
}

impl Form {
    const fn compatibility(self) -> bool {
        matches!(self, Self::Nfkc | Self::Nfkd)
    }

    const fn composes(self) -> bool {
        matches!(self, Self::Nfc | Self::Nfkc)
    }
}

/// Hangul syllable arithmetic (UAX #15 §10, The Unicode Standard §3.12).
mod hangul {
    pub(super) const SYLLABLE_FIRST: u32 = 0xAC00;
    pub(super) const LEADING_FIRST: u32 = 0x1100;
    pub(super) const VOWEL_FIRST: u32 = 0x1161;
    /// One before the first trailing consonant: "no trailing consonant".
    pub(super) const TRAILING_BASE: u32 = 0x11A7;
    pub(super) const LEADING_COUNT: u32 = 19;
    pub(super) const VOWEL_COUNT: u32 = 21;
    pub(super) const TRAILING_COUNT: u32 = 28;
    pub(super) const SYLLABLE_COUNT: u32 = LEADING_COUNT * VOWEL_COUNT * TRAILING_COUNT;

    pub(super) const fn is_syllable(point: u32) -> bool {
        point >= SYLLABLE_FIRST && point < SYLLABLE_FIRST + SYLLABLE_COUNT
    }

    /// Appends the jamo of a syllable.
    pub(super) fn decompose(syllable: u32, into: &mut Vec<u32>) {
        let offset = syllable - SYLLABLE_FIRST;
        let per_leading = VOWEL_COUNT * TRAILING_COUNT;
        into.push(LEADING_FIRST + offset / per_leading);
        into.push(VOWEL_FIRST + offset % per_leading / TRAILING_COUNT);
        let trailing = offset % TRAILING_COUNT;
        if trailing != 0 {
            into.push(TRAILING_BASE + trailing);
        }
    }

    /// The syllable a leading consonant and vowel, or an LV syllable and a
    /// trailing consonant, make.
    pub(super) fn compose(first: u32, second: u32) -> Option<u32> {
        if (LEADING_FIRST..LEADING_FIRST + LEADING_COUNT).contains(&first)
            && (VOWEL_FIRST..VOWEL_FIRST + VOWEL_COUNT).contains(&second)
        {
            let leading = first - LEADING_FIRST;
            let vowel = second - VOWEL_FIRST;
            return Some(SYLLABLE_FIRST + (leading * VOWEL_COUNT + vowel) * TRAILING_COUNT);
        }
        let lv = is_syllable(first) && (first - SYLLABLE_FIRST).is_multiple_of(TRAILING_COUNT);
        if lv && second > TRAILING_BASE && second < TRAILING_BASE + TRAILING_COUNT {
            return Some(first + (second - TRAILING_BASE));
        }
        None
    }
}

/// The decoded `normalization.txt`.
struct Data {
    /// `(first, last, class)` runs of non-zero combining classes, ascending.
    classes: Vec<(u32, u32, u8)>,
    /// Full (recursive) canonical decompositions, Hangul syllables excepted.
    canonical: HashMap<u32, Box<[u32]>>,
    /// Full (recursive) compatibility decompositions, Hangul syllables
    /// excepted; holds every code point `canonical` holds.
    compatibility: HashMap<u32, Box<[u32]>>,
    /// Primary composites by their canonical pair, Hangul excepted.
    composites: HashMap<(u32, u32), u32>,
    /// The code points with a canonical decomposition, ascending, Hangul
    /// syllables excepted.
    decomposable: Vec<u32>,
}

static DATA: OnceLock<Data> = OnceLock::new();

fn data() -> &'static Data {
    DATA.get_or_init(|| Data::parse(include_str!("normalization.txt")))
}

fn hex(field: &str) -> u32 {
    u32::from_str_radix(field, 16).expect("normalization.txt holds hex code points")
}

impl Data {
    fn parse(text: &str) -> Self {
        let mut classes = Vec::new();
        let mut canonical_steps = HashMap::new();
        let mut compatibility_steps = HashMap::new();
        let mut exclusions = Vec::new();
        for line in text.lines().filter(|line| !line.starts_with('#')) {
            let mut fields = line.split(' ');
            let kind = fields.next().expect("a line kind");
            let point = hex(fields.next().expect("a code point"));
            match kind {
                "c" => {
                    let last = hex(fields.next().expect("a run end"));
                    let class = fields.next().expect("a class").parse().expect("a class");
                    classes.push((point, last, class));
                }
                "d" => {
                    canonical_steps.insert(point, fields.map(hex).collect::<Vec<_>>());
                }
                "k" => {
                    compatibility_steps.insert(point, fields.map(hex).collect::<Vec<_>>());
                }
                "x" => exclusions.push(point),
                other => panic!("normalization.txt: unknown line kind {other}"),
            }
        }
        let class_of = |point: u32| run_class(&classes, point);

        let expand = |steps: &[&HashMap<u32, Vec<u32>>]| {
            let mut full = HashMap::new();
            for map in steps {
                for &point in map.keys() {
                    let mut out = Vec::new();
                    expand_into(point, steps, &mut out);
                    full.insert(point, out.into_boxed_slice());
                }
            }
            full
        };
        let canonical = expand(&[&canonical_steps]);
        let compatibility = expand(&[&canonical_steps, &compatibility_steps]);

        // Full composition exclusions (UAX #15 §5): the listed exclusions,
        // singletons and non-starter decompositions never recompose.
        let mut composites = HashMap::new();
        for (&point, mapping) in &canonical_steps {
            if let [first, second] = mapping[..]
                && !exclusions.contains(&point)
                && class_of(point) == 0
                && class_of(first) == 0
            {
                composites.insert((first, second), point);
            }
        }
        let mut decomposable: Vec<u32> = canonical_steps.keys().copied().collect();
        decomposable.sort_unstable();
        Self {
            classes,
            canonical,
            compatibility,
            composites,
            decomposable,
        }
    }
}

/// Appends the full decomposition of `point` through the step maps.
fn expand_into(point: u32, steps: &[&HashMap<u32, Vec<u32>>], out: &mut Vec<u32>) {
    match steps.iter().find_map(|map| map.get(&point)) {
        Some(mapping) => {
            for &part in mapping {
                expand_into(part, steps, out);
            }
        }
        None => out.push(point),
    }
}

fn run_class(classes: &[(u32, u32, u8)], point: u32) -> u8 {
    let after = classes.partition_point(|(first, _, _)| *first <= point);
    match after.checked_sub(1).map(|at| classes[at]) {
        Some((_, last, class)) if point <= last => class,
        _ => 0,
    }
}

/// The canonical combining class of `point` (0 for a starter, an
/// unassigned code point or a surrogate).
pub(crate) fn combining_class(point: u32) -> u8 {
    if point < 0x300 {
        return 0;
    }
    run_class(&data().classes, point)
}

/// The full canonical decomposition (NFD) of `point`, `None` when `point`
/// is its own NFD. Hangul syllables decompose algorithmically.
pub(crate) fn canonical_decomposition(point: u32) -> Option<Vec<u32>> {
    if hangul::is_syllable(point) {
        let mut jamo = Vec::with_capacity(3);
        hangul::decompose(point, &mut jamo);
        return Some(jamo);
    }
    data().canonical.get(&point).map(|parts| parts.to_vec())
}

/// The code points other than Hangul syllables that have a canonical
/// decomposition, ascending.
pub(crate) fn canonically_decomposable() -> &'static [u32] {
    &data().decomposable
}

/// The primary composite of `first` followed by `second`, Hangul included.
pub(crate) fn compose_pair(first: u32, second: u32) -> Option<u32> {
    hangul::compose(first, second).or_else(|| data().composites.get(&(first, second)).copied())
}

/// Normalizes a sequence of code points. A value in the surrogate range
/// stands for an unpaired surrogate unit.
pub(crate) fn normalize_code_points(points: &[u32], form: Form) -> Vec<u32> {
    let data = data();
    let table = if form.compatibility() {
        &data.compatibility
    } else {
        &data.canonical
    };
    let mut decomposed = Vec::with_capacity(points.len() + points.len() / 2);
    for &point in points {
        if hangul::is_syllable(point) {
            hangul::decompose(point, &mut decomposed);
        } else if let Some(parts) = table.get(&point) {
            decomposed.extend_from_slice(parts);
        } else {
            decomposed.push(point);
        }
    }
    order_canonically(&mut decomposed);
    if form.composes() {
        compose(&mut decomposed);
    }
    decomposed
}

/// Puts every maximal run of non-starters in ascending combining-class
/// order, keeping equal classes in their original order (UAX #15 §9).
fn order_canonically(points: &mut [u32]) {
    let mut at = 0;
    while at < points.len() {
        if combining_class(points[at]) == 0 {
            at += 1;
            continue;
        }
        let start = at;
        while at < points.len() && combining_class(points[at]) != 0 {
            at += 1;
        }
        if at - start > 1 {
            points[start..at].sort_by_key(|&point| combining_class(point));
        }
    }
}

/// Canonical composition (UAX #15 §1.3, D117): each character joins the
/// nearest preceding starter when no character between them blocks it,
/// that is when none between has class 0 or a class not below its own.
fn compose(points: &mut Vec<u32>) {
    let mut out = 0;
    // The index in the output of the last starter, if one can still compose.
    let mut starter: Option<usize> = None;
    // The highest class written since that starter (0: nothing written).
    // Anything of class 0 written after it would have become the starter.
    let mut highest_since = 0_u8;
    for read in 0..points.len() {
        let point = points[read];
        let class = combining_class(point);
        if let Some(at) = starter {
            let unblocked = out == at + 1 || highest_since < class;
            if unblocked && let Some(composite) = compose_pair(points[at], point) {
                points[at] = composite;
                continue;
            }
        }
        if class == 0 {
            starter = Some(out);
            highest_since = 0;
        } else {
            highest_since = highest_since.max(class);
        }
        points[out] = point;
        out += 1;
    }
    points.truncate(out);
}

/// `Normalizer.normalize(text, form)` over UTF-16 units.
pub(crate) fn normalize_utf16(units: &[u16], form: Form) -> Vec<u16> {
    to_utf16(&normalize_code_points(&code_points(units), form))
}

/// `Normalizer.normalize(text, form)` over well-formed text.
pub(crate) fn normalize(text: &str, form: Form) -> String {
    let points: Vec<u32> = text.chars().map(u32::from).collect();
    normalize_code_points(&points, form)
        .into_iter()
        .map(|point| char::from_u32(point).expect("normalizing scalar values yields scalar values"))
        .collect()
}

#[cfg(test)]
mod tests;
