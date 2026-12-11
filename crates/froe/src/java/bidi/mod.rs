//! `java.text.Bidi` as the pinned image's JDK answers it, for the calls
//! `PDFBox`'s `PDFTextStripper.handleDirection` makes: `new Bidi(text,
//! flags)`, `getBaseLevel`, `isMixed`, the runs and the static
//! `reorderVisually`; plus `getLevelAt`, `isLeftToRight` and
//! `isRightToLeft`, which the probes read.
//!
//! The algorithm is UAX #9 revision 46 (Unicode 15.0) over the image's
//! `Bidi_Class` data ([`data`]), with what the image's engine does beyond
//! the reference algorithm, each found by probe:
//!
//! - **Uniform text keeps the paragraph level.** When the classes present
//!   (with each paragraph's own direction) are all of one direction, every
//!   character takes its paragraph's level and nothing is resolved — so
//!   an AN with no neutral beside it in an LTR paragraph stays at the
//!   paragraph level, unlike I1 ([`direction_of`]).
//! - **The characters X9 removes** take the level of the next character
//!   that is not removed in their paragraph, or the paragraph level at
//!   the end.
//! - **Several paragraphs** (B ends one; CR LF is one separator) are
//!   resolved separately, each with its own P2/P3 level; the base level
//!   is the first paragraph's. The previous paragraph still leaks into a
//!   paragraph's first sequence ([`line`]), and an FSI left open before a
//!   later paragraph lends the overall direction the class, and the
//!   levels, it would have from the strong character after it anywhere in
//!   the text ([`paragraph`]); after it, every later paragraph at an even
//!   level lends L, and any LRE or LRO in the text lends its class.
//!   Paragraph separators lend no level parity.
//! - **Nonspacing marks opening a sequence** take their type only after
//!   W7, so W2–W7 do not see them.
//! - **Isolate controls ignore overrides**: an isolate initiator or PDI
//!   under LRO/RLO keeps its own type.
//! - **Paired brackets** have no BD16 stack limit, and a U+2329/U+3008
//!   pair closed around no strong type stays open to the canonically
//!   equivalent closing bracket; brackets are found by their original
//!   class even under an override, and a nonspacing mark after a resolved
//!   bracket stays neutral ([`sequence`]).
//!
//! Spec: `docs/clean-room/spec-java-bidi.md`. Public references: UAX #9
//! (revision 46), `DerivedBidiClass.txt` and `BidiBrackets.txt` 15.0, the
//! Java SE 21 Javadoc of `java.text.Bidi`. Probe corpus:
//! `tests/fixtures/clean-room/wp10-bidi/` (`BidiProbe.java`).
//!
//! Written clean-room; no JDK or prior-port source consulted.

mod data;
mod line;
mod paragraph;
mod sequence;
#[cfg(test)]
mod tests;

use data::Class;

#[cfg(test)]
pub(crate) use data::class;

/// `Bidi.DIRECTION_LEFT_TO_RIGHT`; `PDFBox` passes only the default
/// directions, the probes pass every one.
#[cfg(test)]
pub(crate) const DIRECTION_LEFT_TO_RIGHT: i32 = 0;
/// `Bidi.DIRECTION_RIGHT_TO_LEFT`.
pub(crate) const DIRECTION_RIGHT_TO_LEFT: i32 = 1;
/// `Bidi.DIRECTION_DEFAULT_LEFT_TO_RIGHT`.
pub(crate) const DIRECTION_DEFAULT_LEFT_TO_RIGHT: i32 = -2;
/// `Bidi.DIRECTION_DEFAULT_RIGHT_TO_LEFT`.
pub(crate) const DIRECTION_DEFAULT_RIGHT_TO_LEFT: i32 = -1;

/// The overall direction of a text, as `isLeftToRight` and
/// `isRightToLeft` report it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Direction {
    LeftToRight,
    RightToLeft,
    Mixed,
}

/// One `java.text.Bidi` over a whole text (one line).
#[derive(Debug)]
pub(crate) struct Bidi {
    /// The resolved level of every UTF-16 unit.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "only the probe conformance tests read getLevelAt")
    )]
    levels: Vec<u8>,
    base_level: u8,
    direction: Direction,
    /// `(start, limit, level)` in logical order.
    runs: Vec<(usize, usize, u8)>,
}

/// The classes whose presence makes a text right-to-left.
fn is_right_to_left_class(class: Class) -> bool {
    matches!(
        class,
        Class::R | Class::AL | Class::RLE | Class::RLO | Class::RLI
    )
}

/// The classes whose presence makes a text left-to-right.
fn is_left_to_right_class(class: Class) -> bool {
    matches!(
        class,
        Class::L | Class::EN | Class::AN | Class::LRE | Class::LRO | Class::LRI
    )
}

/// The classes whose presence anywhere in the text makes an AN count as
/// right-to-left.
fn is_possibly_neutral(class: Class) -> bool {
    matches!(
        class,
        Class::ON
            | Class::CS
            | Class::ES
            | Class::ET
            | Class::B
            | Class::S
            | Class::WS
            | Class::BN
            | Class::LRE
            | Class::LRO
            | Class::RLE
            | Class::RLO
            | Class::PDF
            | Class::LRI
            | Class::RLI
            | Class::FSI
            | Class::PDI
    )
}

/// The direction the set of classes present gives a text: left-to-right
/// unless something is right-to-left (an AN counting as such only when a
/// class that may be neutral is also present, anywhere in the text, not
/// necessarily next to it), right-to-left unless something is
/// left-to-right, mixed otherwise.
fn direction_of(present: &[bool; 23]) -> Direction {
    let has = |test: fn(Class) -> bool| {
        Class::ALL
            .iter()
            .zip(present)
            .any(|(&class, &here)| here && test(class))
    };
    let arabic_number = present[Class::ALL
        .iter()
        .position(|&class| class == Class::AN)
        .expect("AN is a class")];
    if !(has(is_right_to_left_class) || (arabic_number && has(is_possibly_neutral))) {
        Direction::LeftToRight
    } else if !has(is_left_to_right_class) {
        Direction::RightToLeft
    } else {
        Direction::Mixed
    }
}

fn class_index(class: Class) -> usize {
    usize::from(class.java_directionality())
}

/// L for an even level, R for an odd one.
fn parity_class(level: u8) -> Class {
    if level % 2 == 1 { Class::R } else { Class::L }
}

/// The code points of `text` and the first unit of each, plus the end.
fn decode(text: &[u16]) -> (Vec<u32>, Vec<usize>) {
    let mut points = Vec::with_capacity(text.len());
    let mut starts = Vec::with_capacity(text.len() + 1);
    let mut at = 0;
    while at < text.len() {
        let unit = text[at];
        starts.push(at);
        if (0xD800..0xDC00).contains(&unit)
            && let Some(&next) = text.get(at + 1)
            && (0xDC00..0xE000).contains(&next)
        {
            points.push(0x1_0000 + ((u32::from(unit) - 0xD800) << 10) + (u32::from(next) - 0xDC00));
            at += 2;
        } else {
            points.push(u32::from(unit));
            at += 1;
        }
    }
    starts.push(text.len());
    (points, starts)
}

/// The paragraphs as `(start, limit, level)`: a B ends one, except a CR
/// right before an LF; each takes its own P2/P3 level under `flags`.
fn paragraphs(classes: &[Class], points: &[u32], flags: i32) -> Vec<(usize, usize, u8)> {
    let mut paragraphs: Vec<(usize, usize, u8)> = Vec::new();
    let mut start = 0;
    for at in 0..classes.len() {
        let ends =
            classes[at] == Class::B && !(points[at] == 0x0D && points.get(at + 1) == Some(&0x0A));
        if ends || at + 1 == classes.len() {
            paragraphs.push((start, at + 1, 0));
            start = at + 1;
        }
    }
    for paragraph in &mut paragraphs {
        let classes = &classes[paragraph.0..paragraph.1];
        paragraph.2 = match flags {
            DIRECTION_RIGHT_TO_LEFT => 1,
            DIRECTION_DEFAULT_LEFT_TO_RIGHT | DIRECTION_DEFAULT_RIGHT_TO_LEFT => {
                match paragraph::first_strong(classes) {
                    Some(Class::L) => 0,
                    Some(_) => 1,
                    None => u8::from(flags == DIRECTION_DEFAULT_RIGHT_TO_LEFT),
                }
            }
            _ => 0,
        };
    }
    paragraphs
}

/// The text after X1–X8: types, embedding levels and matching PDIs.
struct Explicit {
    types: Vec<Class>,
    levels: Vec<u8>,
    matching_pdi: Vec<Option<usize>>,
}

/// X1–X8 paragraph by paragraph, marking in `present` what each code point
/// lends the text's direction.
fn explicit_pass(
    classes: &[Class],
    paragraphs: &[(usize, usize, u8)],
    levels: Vec<u8>,
    present: &mut [bool; 23],
) -> Explicit {
    let mut out = Explicit {
        types: classes.to_vec(),
        levels,
        matching_pdi: vec![None; classes.len()],
    };
    // After a paragraph that left an FSI pending, every later paragraph at
    // an even level lends L (an odd one lends nothing).
    let mut after_pending = false;
    let mut any_pending = false;
    for &(start, limit, level) in paragraphs {
        if after_pending && level % 2 == 0 {
            present[class_index(Class::L)] = true;
        }
        let explicit = paragraph::explicit(&classes[start..limit], level, &classes[limit..]);
        after_pending |= explicit.pending;
        out.types[start..limit].copy_from_slice(&explicit.types);
        out.levels[start..limit].copy_from_slice(&explicit.levels);
        if explicit.pending {
            any_pending = true;
        }
        for (offset, pdi) in explicit.matching_pdi.iter().enumerate() {
            out.matching_pdi[start + offset] = pdi.map(|pdi| start + pdi);
        }
        // A kept character lends its level's parity where the level
        // changes from the previous kept one's (the paragraph level before
        // the first); isolate controls always do.
        let mut previous_level = level;
        for (offset, &class) in explicit.direction_classes.iter().enumerate() {
            present[class_index(class)] = true;
            if matches!(class, Class::BN | Class::B) {
                continue;
            }
            let own = explicit.flag_levels[offset];
            let isolate_control = classes[start + offset].is_isolate_initiator()
                || classes[start + offset] == Class::PDI;
            if own != previous_level || isolate_control {
                present[class_index(parity_class(own))] = true;
            }
            previous_level = own;
        }
    }
    // A pending FSI anywhere lets LRE and LRO lend their own classes (RLE
    // and RLO do not).
    if any_pending {
        for &class in classes {
            if matches!(class, Class::LRE | Class::LRO) {
                present[class_index(class)] = true;
            }
        }
    }
    out
}

/// The runs of UTF-16 `levels`; a uniform text is one run at the base
/// level, whatever its paragraphs' levels.
fn runs_of(levels: &[u8], direction: Direction, base_level: u8) -> Vec<(usize, usize, u8)> {
    if levels.is_empty() {
        return Vec::new();
    }
    if direction != Direction::Mixed {
        return vec![(0, levels.len(), base_level)];
    }
    let mut runs: Vec<(usize, usize, u8)> = Vec::new();
    for (at, &level) in levels.iter().enumerate() {
        match runs.last_mut() {
            Some(run) if run.2 == level => run.1 = at + 1,
            _ => runs.push((at, at + 1, level)),
        }
    }
    runs
}

impl Bidi {
    /// `new Bidi(text, flags)`.
    pub(crate) fn new(text: &[u16], flags: i32) -> Self {
        let (points, starts) = decode(text);
        let classes: Vec<Class> = points.iter().map(|&point| data::class(point)).collect();
        let paragraphs = paragraphs(&classes, &points, flags);
        let base_level = match paragraphs.first() {
            Some(paragraph) => paragraph.2,
            None => u8::from(matches!(
                flags,
                DIRECTION_RIGHT_TO_LEFT | DIRECTION_DEFAULT_RIGHT_TO_LEFT
            )),
        };

        let mut paragraph_levels = vec![0u8; points.len()];
        let mut paragraph_of = vec![0usize; points.len()];
        for (index, &(start, limit, level)) in paragraphs.iter().enumerate() {
            paragraph_levels[start..limit].fill(level);
            paragraph_of[start..limit].fill(index);
        }
        let mut present = [false; 23];
        // The engine works on UTF-16 units, the first of a surrogate pair
        // counting as BN.
        if points.iter().any(|&point| point >= 0x1_0000) {
            present[class_index(Class::BN)] = true;
        }

        // X1–X8, paragraph by paragraph, unless the text has no explicit
        // formatting character at all.
        let explicit_codes = classes.iter().any(|class| {
            class.is_isolate_initiator()
                || matches!(
                    class,
                    Class::LRE | Class::RLE | Class::LRO | Class::RLO | Class::PDF | Class::PDI
                )
        });
        let Explicit {
            mut types,
            mut levels,
            matching_pdi,
        } = if explicit_codes {
            present[class_index(parity_class(base_level))] = true;
            explicit_pass(
                &classes,
                &paragraphs,
                paragraph_levels.clone(),
                &mut present,
            )
        } else {
            for &level in &paragraph_levels {
                present[class_index(parity_class(level))] = true;
            }
            for &class in &classes {
                present[class_index(class)] = true;
            }
            Explicit {
                types: classes.clone(),
                levels: paragraph_levels.clone(),
                matching_pdi: vec![None; points.len()],
            }
        };
        let direction = direction_of(&present);

        let point_levels = if direction == Direction::Mixed {
            line::resolve(
                &line::Line {
                    original: &classes,
                    points: &points,
                    paragraph_levels: &paragraph_levels,
                    paragraphs: &paragraph_of,
                    explicit: explicit_codes,
                    matching_pdi: &matching_pdi,
                },
                &mut types,
                &mut levels,
            )
        } else {
            paragraph_levels
        };

        let mut levels = vec![0u8; text.len()];
        for (index, &level) in point_levels.iter().enumerate() {
            levels[starts[index]..starts[index + 1]].fill(level);
        }
        let runs = runs_of(&levels, direction, base_level);
        Bidi {
            levels,
            base_level,
            direction,
            runs,
        }
    }

    /// `getBaseLevel()`.
    pub(crate) fn base_level(&self) -> u8 {
        self.base_level
    }

    /// `isLeftToRight()`.
    pub(crate) fn is_left_to_right(&self) -> bool {
        self.direction == Direction::LeftToRight && self.base_level.is_multiple_of(2)
    }

    /// `isRightToLeft()`.
    pub(crate) fn is_right_to_left(&self) -> bool {
        self.direction == Direction::RightToLeft && !self.base_level.is_multiple_of(2)
    }

    /// `isMixed()`.
    pub(crate) fn is_mixed(&self) -> bool {
        !self.is_left_to_right() && !self.is_right_to_left()
    }

    /// `getLevelAt(offset)` for an offset inside the text.
    #[cfg(test)]
    pub(crate) fn level_at(&self, offset: usize) -> u8 {
        self.levels[offset]
    }

    /// `getRunCount()`.
    pub(crate) fn run_count(&self) -> usize {
        self.runs.len()
    }

    /// `getRunStart(run)`.
    pub(crate) fn run_start(&self, run: usize) -> usize {
        self.runs[run].0
    }

    /// `getRunLimit(run)`.
    pub(crate) fn run_limit(&self, run: usize) -> usize {
        self.runs[run].1
    }

    /// `getRunLevel(run)`.
    pub(crate) fn run_level(&self, run: usize) -> u8 {
        self.runs[run].2
    }
}

/// The deepest level `Bidi.reorderVisually` accepts (one above the
/// deepest explicit level).
const MAX_REORDER_LEVEL: i32 = paragraph::MAX_DEPTH as i32 + 1;

/// `Bidi.reorderVisually(levels, 0, objects, 0, objects.len())` (UAX #9
/// L2): from the highest level down to the lowest odd one, every maximal
/// stretch at or above the level is reversed.
///
/// # Panics
///
/// When `levels` and `objects` differ in length, or a level is outside
/// what Java accepts (0 to 126; see [`check_reorder`]).
pub(crate) fn reorder_visually<T: Copy>(levels: &[i32], objects: &mut [T]) {
    assert_eq!(levels.len(), objects.len(), "one level per object");
    assert!(
        levels
            .iter()
            .all(|level| (0..=MAX_REORDER_LEVEL).contains(level)),
        "Bidi.reorderVisually levels are 0 to {MAX_REORDER_LEVEL}"
    );
    let Some(&highest) = levels.iter().max() else {
        return;
    };
    let lowest_odd = levels
        .iter()
        .copied()
        .filter(|level| level % 2 == 1)
        .min()
        .unwrap_or(highest + 1);
    // `order[visual] = logical`.
    let mut order: Vec<usize> = (0..levels.len()).collect();
    for level in (lowest_odd..=highest).rev() {
        let mut at = 0;
        while at < order.len() {
            if levels[order[at]] < level {
                at += 1;
                continue;
            }
            let start = at;
            while at < order.len() && levels[order[at]] >= level {
                at += 1;
            }
            order[start..at].reverse();
        }
    }
    let logical = objects.to_vec();
    for (visual, &index) in order.iter().enumerate() {
        objects[visual] = logical[index];
    }
}

/// What `Bidi.reorderVisually(levels, 0, objects, 0, levels.length)`
/// throws, as `(class, message)`, when it rejects `levels`.
#[cfg(test)]
pub(crate) fn check_reorder(levels: &[i32]) -> Option<(&'static str, String)> {
    if levels.is_empty() {
        return Some((
            "java.lang.IllegalArgumentException",
            "Value levelStart 0 is out of range 0 to -1".to_owned(),
        ));
    }
    if levels
        .iter()
        .any(|level| !(0..=MAX_REORDER_LEVEL).contains(level))
    {
        return Some((
            "java.lang.NullPointerException",
            "Cannot load from int array because \"indexMap\" is null".to_owned(),
        ));
    }
    None
}
