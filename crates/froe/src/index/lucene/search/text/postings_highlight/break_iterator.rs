//! `java.text.BreakIterator.getSentenceInstance(Locale.ROOT)` of the pinned
//! image (Java SE 21), as `PostingsHighlighter` drives it: `setText`,
//! `current`, `next` and `preceding`.
//!
//! Public references: the Java SE 21 Javadoc of `java.text.BreakIterator`
//! (`DONE`, `next`, `preceding`, `current`). Written clean-room; no JDK or
//! prior-port source consulted. Every rule here is a black-box model of the
//! image, recovered by probing its public `BreakIterator`; the generator
//! `crates/froe-cli/tests/interop/judge/SentenceVectors.java` prints the
//! vectors (`tests/fixtures/jdk-sentence-vectors.tsv`) this model replays.
//!
//! # The model
//!
//! * Every code point falls in one of fourteen classes ([`Class`]), which
//!   [`class_of`] derives from `Character.getType`. A lone surrogate is a
//!   one-unit [`Class::Other`]; a surrogate pair is one code point.
//!   [`Class::Open`] (Ps, Pi) reads as [`Class::Other`] forwards; only
//!   stepping back tells them apart.
//! * From a boundary, the next boundary is what a register automaton over
//!   the classes answers ([`TRANSITIONS`]): reading on from the boundary, it
//!   keeps up to two remembered offsets, each either carried over or the
//!   offset just after the code point read; an absorbing state answers a
//!   register at once, and the end of the text answers the state's
//!   register. The automaton was learned by L*-style queries over 75
//!   representative code points and checked against 20 000 random texts.
//! * `preceding(offset)` is not a walk back over the forward boundaries: it
//!   steps back from `offset` to a restart point ([`restart_point`]), walks
//!   forward from there, and answers the last offset of that walk (the
//!   restart point included) before `offset`; the next `next()` continues
//!   the walk. So it can answer an offset `next()` never does, such as
//!   one just before a `.` that a symbol follows. The restart point is what a
//!   second register automaton answers reading the text backwards from
//!   `offset` ([`REVERSE`]), learned the same way from what `preceding`
//!   answers on texts over the classes (the restart point is fixed by the
//!   text before `offset`; the text after it reaches the answer only
//!   through the forward walk). An offset inside a surrogate pair answers
//!   as the pair's end. The learned automaton was checked against 69 166
//!   random queries and replays every vector.
//! * The iterator remembers what `preceding` last answered until the next
//!   `setText`: a later `preceding(offset)` past that answer walks forward
//!   from it instead of stepping back, so it can answer differently from a
//!   fresh iterator. `next()` leaves the remembered answer alone.

use crate::java::unicode::character::{category, general_category};

/// A code point's sentence-break class.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub(crate) enum Class {
    /// Everything no other class takes.
    Other = 0,
    /// Zs, Zl, and the controls `\t`, `\n`, `\f`, `\r`.
    Space = 1,
    /// `!`, `?`, U+3002, U+FF01, U+FF1F.
    STerm = 2,
    /// `"` and `'`.
    Quote = 3,
    /// Pe and Pf.
    Close = 4,
    /// Ll.
    Lower = 5,
    /// `.` and U+FF0E.
    ATerm = 6,
    /// Lu, Lt, Lm, Lo, and some unassigned supplementary ranges.
    Upper = 7,
    /// Mn, Me, Cf (but see [`class_of`] for the supplementary planes).
    Extend = 8,
    /// U+0964 and U+0965.
    Danda = 9,
    /// U+2029.
    ParaSep = 10,
    /// U+FFFF.
    End = 11,
    /// Nd, Nl, No and `,`.
    Number = 12,
    /// Ps and Pi: read as [`Class::Other`] forwards, but not backwards.
    Open = 13,
}

/// The unassigned supplementary ranges the image classes as letters
/// (inclusive bounds).
const UPPER_UNASSIGNED: [(u32, u32); 7] = [
    (0x18CD6, 0x18CFF),
    (0x2A6E0, 0x2A6FF),
    (0x2B73A, 0x2B73F),
    (0x2B81E, 0x2B81F),
    (0x2CEA2, 0x2CEAF),
    (0x2FA1E, 0x2FFFF),
    (0x3134B, 0x3134F),
];

/// Whether the code point is a mark or format character: Mn, Me or Cf.
fn is_mark(point: u32) -> bool {
    matches!(
        general_category(point),
        category::NON_SPACING_MARK | category::ENCLOSING_MARK | category::FORMAT
    )
}

/// The sentence-break class of a code point.
///
/// One irregularity of the image is kept: in the supplementary planes, the
/// last code point of a run of consecutive Mn/Me/Cf code points is a
/// [`Class::Number`] unless the run is exactly two long.
pub(crate) fn class_of(point: u32) -> Class {
    match point {
        0x09 | 0x0A | 0x0C | 0x0D => return Class::Space,
        0x21 | 0x3F | 0x3002 | 0xFF01 | 0xFF1F => return Class::STerm,
        0x22 | 0x27 => return Class::Quote,
        0x2E | 0xFF0E => return Class::ATerm,
        0x2C => return Class::Number,
        0x0964 | 0x0965 => return Class::Danda,
        0x2029 => return Class::ParaSep,
        0xFFFF => return Class::End,
        _ => {}
    }
    let supplementary = point > 0xFFFF;
    match general_category(point) {
        category::SPACE_SEPARATOR | category::LINE_SEPARATOR => Class::Space,
        category::END_PUNCTUATION | category::FINAL_QUOTE_PUNCTUATION => Class::Close,
        category::START_PUNCTUATION | category::INITIAL_QUOTE_PUNCTUATION => Class::Open,
        category::LOWERCASE_LETTER => Class::Lower,
        category::UPPERCASE_LETTER
        | category::TITLECASE_LETTER
        | category::MODIFIER_LETTER
        | category::OTHER_LETTER => Class::Upper,
        category::DECIMAL_DIGIT_NUMBER | category::LETTER_NUMBER | category::OTHER_NUMBER => {
            Class::Number
        }
        category::NON_SPACING_MARK | category::ENCLOSING_MARK | category::FORMAT => {
            if supplementary && !is_mark(point + 1) && mark_run_length(point) != 2 {
                Class::Number
            } else {
                Class::Extend
            }
        }
        category::UNASSIGNED
            if UPPER_UNASSIGNED
                .iter()
                .any(|&(from, to)| (from..=to).contains(&point)) =>
        {
            Class::Upper
        }
        _ => Class::Other,
    }
}

/// How many consecutive Mn/Me/Cf code points end at `point`, up to three
/// (all [`class_of`] needs to know).
fn mark_run_length(point: u32) -> u32 {
    let mut length = 1;
    while length < 3 && is_mark(point - length) {
        length += 1;
    }
    length
}

/// The code point at `at` and how many units it takes: a surrogate pair is
/// one code point; a lone surrogate is itself.
fn code_point_at(text: &[u16], at: usize) -> (u32, usize) {
    let unit = text[at];
    if (0xD800..0xDC00).contains(&unit)
        && let Some(&low) = text.get(at + 1)
        && (0xDC00..0xE000).contains(&low)
    {
        let point = 0x10000 + ((u32::from(unit) - 0xD800) << 10) + (u32::from(low) - 0xDC00);
        return (point, 2);
    }
    (u32::from(unit), 1)
}

/// The forward automaton, one row per state, one cell per [`Class`]
/// ([`Class::Open`] reading as [`Class::Other`]): the
/// next state in the high bits, then two register operations of two bits
/// each — `0` none, `1` the offset after the code point read, `2` and `3`
/// the previous registers 0 and 1. The registers after a transition are
/// the operations' values in order.
#[rustfmt::skip]
const TRANSITIONS: [[u16; 14]; 20] = [
    [20, 20, 36, 20, 20, 20, 52, 20, 20, 68, 84, 100, 20, 20],
    [20, 20, 36, 20, 20, 20, 118, 20, 20, 68, 84, 104, 20, 20],
    [104, 132, 36, 36, 36, 104, 36, 104, 36, 104, 84, 104, 104, 104],
    [152, 166, 36, 182, 118, 20, 118, 20, 118, 152, 84, 104, 20, 152],
    [104, 68, 104, 104, 104, 104, 104, 104, 68, 104, 104, 104, 104, 104],
    [104, 104, 104, 104, 104, 104, 104, 104, 84, 104, 104, 104, 104, 104],
    [104, 104, 104, 104, 104, 104, 104, 104, 104, 104, 104, 104, 104, 104],
    [219, 167, 36, 183, 119, 20, 119, 20, 119, 219, 84, 108, 20, 219],
    [104, 132, 104, 104, 104, 104, 104, 104, 132, 104, 84, 104, 104, 104],
    [152, 20, 36, 152, 20, 104, 118, 104, 152, 152, 84, 104, 20, 152],
    [219, 263, 36, 219, 20, 20, 119, 104, 167, 219, 84, 108, 20, 219],
    [299, 167, 36, 183, 119, 104, 119, 104, 183, 299, 84, 108, 20, 299],
    [152, 20, 36, 152, 20, 104, 118, 104, 152, 152, 84, 104, 20, 152],
    [219, 20, 36, 219, 20, 104, 119, 104, 219, 219, 84, 108, 20, 219],
    [219, 20, 36, 219, 20, 104, 119, 104, 219, 219, 84, 108, 20, 219],
    [152, 20, 36, 152, 20, 104, 118, 104, 152, 152, 84, 104, 20, 152],
    [299, 263, 36, 299, 20, 104, 119, 104, 263, 299, 84, 108, 20, 299],
    [219, 20, 36, 219, 20, 104, 119, 104, 219, 219, 84, 108, 20, 219],
    [219, 108, 108, 219, 108, 104, 108, 104, 299, 219, 108, 108, 108, 219],
    [219, 108, 108, 219, 108, 104, 108, 104, 299, 219, 108, 108, 108, 219],
];

/// The register each state answers at the end of the text (or at once,
/// when [`ABSORBING`]).
const END_REGISTER: [usize; 20] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 0, 0, 1, 1, 1];

/// The states that answer as soon as they are entered.
const ABSORBING: [bool; 20] = [
    false, false, false, false, false, false, true, false, false, false, false, false, false,
    false, false, false, false, false, false, false,
];

/// The boundary after `start` (`start < text.len()`).
fn next_boundary(text: &[u16], start: usize) -> usize {
    let mut state = 0_usize;
    let mut registers = [start; 2];
    let mut at = start;
    while at < text.len() {
        let (point, units) = code_point_at(text, at);
        let cell = TRANSITIONS[state][class_of(point) as usize];
        let after = at + units;
        let previous = registers;
        for (slot, shift) in [(0, 2), (1, 0)] {
            registers[slot] = match (cell >> shift) & 3 {
                1 => after,
                2 => previous[0],
                3 => previous[1],
                _ => registers[slot],
            };
        }
        state = usize::from(cell >> 4);
        at = after;
        if ABSORBING[state] {
            break;
        }
    }
    registers[END_REGISTER[state]]
}

/// A sentence `BreakIterator` after `setText(text)`.
#[derive(Clone, Debug)]
pub(crate) struct SentenceBreakIterator<'text> {
    text: &'text [u16],
    current: usize,
    /// What `preceding` last answered since `setText`: a later `preceding`
    /// past it walks on from there instead of stepping back.
    known: Option<usize>,
}

impl<'text> SentenceBreakIterator<'text> {
    /// `BreakIterator.DONE`.
    pub(crate) const DONE: i32 = -1;

    /// `BreakIterator.getSentenceInstance(Locale.ROOT)` after
    /// `setText(text)`: at the start of the text.
    pub(crate) const fn new(text: &'text [u16]) -> Self {
        Self {
            text,
            current: 0,
            known: None,
        }
    }

    /// `current()`.
    pub(crate) fn current(&self) -> i32 {
        offset(self.current)
    }

    /// `next()`: the boundary after the current one, or [`Self::DONE`] at
    /// the end of the text.
    pub(crate) fn next(&mut self) -> i32 {
        if self.current >= self.text.len() {
            return Self::DONE;
        }
        self.current = next_boundary(self.text, self.current);
        offset(self.current)
    }

    /// `preceding(offset)` for `0 < offset <= text.length()`: the last
    /// offset before `offset` of the forward walk from the restart point
    /// before it, or from the last `preceding` answer when that is before
    /// `offset`.
    pub(crate) fn preceding(&mut self, offset_in: i32) -> i32 {
        let Ok(target) = usize::try_from(offset_in) else {
            return Self::DONE;
        };
        if target == 0 || target > self.text.len() {
            self.current = 0;
            return Self::DONE;
        }
        // Inside a surrogate pair, the image answers as from the pair's end.
        let target = if (0xDC00..0xE000).contains(&self.text.get(target).copied().unwrap_or(0))
            && (0xD800..0xDC00).contains(&self.text[target - 1])
        {
            target + 1
        } else {
            target
        };
        let mut last = match self.known {
            Some(known) if known < target => known,
            _ => restart_point(self.text, target),
        };
        while last < self.text.len() {
            let next = next_boundary(self.text, last);
            if next >= target {
                break;
            }
            last = next;
        }
        self.current = last;
        self.known = Some(last);
        offset(last)
    }
}

/// A UTF-16 offset as Java's `int`.
fn offset(at: usize) -> i32 {
    i32::try_from(at).unwrap_or(i32::MAX)
}

/// The code point that ends at `at` and how many units it takes.
fn code_point_before(text: &[u16], at: usize) -> (u32, usize) {
    let unit = text[at - 1];
    if (0xDC00..0xE000).contains(&unit) && at >= 2 && (0xD800..0xDC00).contains(&text[at - 2]) {
        return code_point_at(text, at - 2);
    }
    (u32::from(unit), 1)
}

/// Where `preceding(target)` restarts its forward walk: what a register
/// automaton answers reading the text backwards from `target`
/// ([`REVERSE`]). Its registers hold distances back from `target`, each
/// either carried over or the distance to the start of the code point just
/// read; an absorbing state answers a register at once, and the start of
/// the text answers the state's register.
fn restart_point(text: &[u16], target: usize) -> usize {
    let mut state = 0_usize;
    let mut registers = [0_usize; 3];
    let mut at = target;
    while at > 0 {
        let (point, units) = code_point_before(text, at);
        at -= units;
        let cell = REVERSE[state][class_of(point) as usize];
        let previous = registers;
        for (slot, shift) in [(0, 6), (1, 3), (2, 0)] {
            registers[slot] = match (cell >> shift) & 7 {
                1 => target - at,
                2 => previous[0],
                3 => previous[1],
                4 => previous[2],
                _ => registers[slot],
            };
        }
        state = (cell >> 9) as usize;
        if REVERSE_ABSORBING[state] {
            break;
        }
    }
    target - registers[REVERSE_END[state]]
}

/// The backward automaton, one row per state, one cell per [`Class`]: the
/// next state above bit 9, then three register operations of three bits
/// each — `0` none, `1` the distance to the start of the code point read,
/// `2` to `4` the previous registers 0 to 2.
#[rustfmt::skip]
const REVERSE: [[u32; 14]; 95] = [
    [576, 1088, 1600, 2112, 1600, 2624, 1600, 3136, 3648, 576, 4160, 4672, 5184, 5696],
    [576, 6224, 4736, 6736, 7248, 2624, 7760, 3136, 8272, 8784, 4736, 4736, 5184, 576],
    [9280, 1088, 1600, 9792, 1600, 2624, 1600, 3136, 10320, 9280, 4736, 4736, 5184, 10816],
    [9280, 11344, 1600, 9792, 1600, 2624, 1600, 3136, 11856, 12368, 4736, 4736, 5184, 10816],
    [576, 11344, 1600, 2112, 1600, 2624, 1600, 3136, 12880, 8784, 4736, 4736, 5184, 5696],
    [13376, 13904, 4736, 14416, 14928, 2624, 14928, 3136, 15440, 4736, 4736, 4736, 5184, 13376],
    [13376, 15952, 4736, 14416, 14928, 2624, 14928, 3136, 16464, 4736, 4736, 4736, 5184, 13376],
    [576, 1088, 1600, 2112, 1600, 2624, 1600, 3136, 3648, 576, 4160, 4736, 5184, 5696],
    [9280, 16976, 1600, 9792, 1600, 2624, 1600, 3136, 17488, 12368, 4736, 4736, 5184, 10816],
    [4736, 4736, 4736, 4736, 4736, 4736, 4736, 4736, 4736, 4736, 4736, 4736, 4736, 4736],
    [9280, 11344, 4736, 18000, 14928, 2624, 14928, 3136, 18512, 12368, 4736, 4736, 5184, 10816],
    [576, 11344, 4736, 19024, 14928, 2624, 14928, 3136, 19536, 8784, 4736, 4736, 5184, 5696],
    [9280, 6232, 4800, 20056, 7256, 2624, 7768, 3136, 20563, 12376, 4736, 4736, 5184, 10816],
    [576, 6224, 4800, 6744, 7256, 2624, 7768, 3136, 21075, 8784, 4736, 4736, 5184, 576],
    [9280, 11344, 4800, 20056, 7256, 2624, 7768, 3136, 21587, 12368, 4736, 4736, 5184, 10816],
    [22096, 22096, 22611, 22096, 22096, 22096, 22096, 22096, 23123, 4736, 4736, 4736, 22096, 22096],
    [576, 6232, 4800, 6744, 7256, 2624, 7768, 3136, 8280, 8792, 4800, 4736, 5184, 576],
    [8792, 23640, 4800, 8792, 24152, 4800, 7768, 4800, 8792, 8792, 4800, 4800, 4800, 8792],
    [576, 24656, 4736, 25168, 7248, 2624, 7760, 3136, 25680, 8784, 4736, 4736, 5184, 576],
    [576, 26192, 1600, 2112, 1600, 2624, 1600, 3136, 26704, 8784, 4736, 4736, 5184, 5696],
    [9280, 1088, 1600, 9792, 1600, 2624, 1600, 3136, 10328, 9280, 4800, 4736, 5184, 10816],
    [576, 26192, 4736, 27216, 14928, 2624, 14928, 3136, 27728, 8784, 4736, 4736, 5184, 5696],
    [9280, 11352, 4800, 18008, 14936, 2624, 14936, 3136, 28243, 12376, 4736, 4736, 5184, 10816],
    [9280, 11352, 1600, 9792, 1600, 2624, 1600, 3136, 11864, 12376, 4800, 4736, 5184, 10816],
    [8792, 24152, 4800, 28760, 24152, 4800, 7768, 4800, 12376, 8792, 4800, 4800, 4800, 8792],
    [576, 11352, 1600, 2112, 1600, 2624, 1600, 3136, 12888, 8792, 4800, 4736, 5184, 5696],
    [13376, 15952, 4736, 14416, 29264, 2624, 4736, 3136, 29776, 4736, 4736, 4736, 5184, 13376],
    [9280, 15960, 4800, 18008, 14936, 2624, 14936, 3136, 30291, 12376, 4736, 4736, 5184, 10816],
    [13376, 15952, 4800, 14424, 29272, 2624, 4800, 3136, 30803, 4736, 4736, 4736, 5184, 13376],
    [9280, 11344, 4800, 18008, 14936, 2624, 14936, 3136, 31315, 12368, 4736, 4736, 5184, 10816],
    [13376, 13912, 4800, 14424, 14936, 2624, 14936, 3136, 15448, 4800, 4800, 4736, 5184, 13376],
    [9280, 15960, 4800, 31832, 29272, 2624, 4800, 3136, 32339, 12376, 4736, 4736, 5184, 10816],
    [13376, 15960, 4800, 14424, 14936, 2624, 14936, 3136, 16472, 4800, 4800, 4736, 5184, 13376],
    [9280, 16984, 1600, 9792, 1600, 2624, 1600, 3136, 32851, 12376, 4736, 4736, 5184, 10816],
    [9280, 16984, 1600, 9792, 1600, 2624, 1600, 3136, 17496, 12376, 4800, 4736, 5184, 10816],
    [576, 26192, 4800, 19032, 14936, 2624, 14936, 3136, 33363, 8784, 4736, 4736, 5184, 5696],
    [9280, 11352, 4800, 18008, 14936, 2624, 14936, 3136, 18520, 12376, 4800, 4736, 5184, 10816],
    [576, 11344, 4800, 19032, 14936, 2624, 14936, 3136, 33875, 8784, 4736, 4736, 5184, 5696],
    [576, 11352, 4800, 19032, 14936, 2624, 14936, 3136, 19544, 8792, 4800, 4736, 5184, 5696],
    [576, 26192, 4800, 34392, 7256, 2624, 7768, 3136, 34899, 8784, 4736, 4736, 5184, 5696],
    [9280, 6240, 4864, 20064, 7264, 2624, 7776, 3136, 20572, 12384, 4800, 4736, 5184, 10816],
    [576, 6232, 4864, 6752, 7264, 2624, 7776, 3136, 21084, 8792, 4800, 4736, 5184, 576],
    [9280, 11352, 4864, 20064, 7264, 2624, 7776, 3136, 21596, 12376, 4800, 4736, 5184, 10816],
    [4800, 4800, 4800, 4800, 4800, 4800, 4800, 4800, 4800, 4800, 4800, 4736, 4800, 4800],
    [4800, 4800, 4800, 4800, 4800, 4800, 4800, 4800, 4800, 4800, 4800, 4864, 4800, 4800],
    [4672, 4672, 4864, 4672, 4672, 4672, 4672, 4672, 23132, 4800, 4800, 4736, 4672, 4672],
    [4800, 23640, 4800, 24152, 24152, 4800, 7768, 4800, 23640, 4800, 4800, 4800, 4800, 4800],
    [4800, 4800, 4800, 24152, 24152, 4800, 7768, 4800, 24152, 4800, 4800, 4800, 4800, 4800],
    [9280, 35416, 4800, 20056, 7256, 2624, 7768, 3136, 35923, 12376, 4736, 4736, 5184, 10816],
    [576, 6224, 4800, 25176, 36440, 2624, 36947, 3136, 37459, 8784, 4736, 4736, 5184, 576],
    [576, 24664, 4800, 25176, 7256, 2624, 7768, 3136, 25688, 8792, 4800, 4736, 5184, 576],
    [9280, 37976, 4800, 18008, 14936, 2624, 14936, 3136, 38483, 12376, 4736, 4736, 5184, 10816],
    [576, 26200, 1600, 2112, 1600, 2624, 1600, 3136, 26712, 8792, 4800, 4736, 5184, 5696],
    [576, 11344, 4800, 27224, 39000, 2624, 39507, 3136, 40019, 8784, 4736, 4736, 5184, 5696],
    [576, 26200, 4800, 27224, 14936, 2624, 14936, 3136, 27736, 8792, 4800, 4736, 5184, 5696],
    [9280, 11360, 4864, 18016, 14944, 2624, 14944, 3136, 28252, 12384, 4800, 4736, 5184, 10816],
    [8792, 23640, 4800, 28760, 4800, 4800, 4800, 4800, 28760, 8792, 4800, 4800, 4800, 8792],
    [9280, 11344, 4800, 31832, 29272, 2624, 4800, 3136, 40531, 12368, 4736, 4736, 5184, 10816],
    [13376, 15960, 4800, 14424, 29272, 2624, 4800, 3136, 29784, 4800, 4800, 4736, 5184, 13376],
    [9280, 15968, 4864, 18016, 14944, 2624, 14944, 3136, 30300, 12384, 4800, 4736, 5184, 10816],
    [13376, 15960, 4864, 14432, 29280, 2624, 4864, 3136, 30812, 4800, 4800, 4736, 5184, 13376],
    [9280, 11352, 4864, 18016, 14944, 2624, 14944, 3136, 31324, 12376, 4800, 4736, 5184, 10816],
    [576, 26192, 4800, 41048, 29272, 2624, 4800, 3136, 41555, 8784, 4736, 4736, 5184, 5696],
    [9280, 15968, 4864, 31840, 29280, 2624, 4864, 3136, 32348, 12384, 4800, 4736, 5184, 10816],
    [9280, 16992, 1600, 9792, 1600, 2624, 1600, 3136, 32860, 12384, 4800, 4736, 5184, 10816],
    [576, 26200, 4864, 19040, 14944, 2624, 14944, 3136, 33372, 8792, 4800, 4736, 5184, 5696],
    [576, 11352, 4864, 19040, 14944, 2624, 14944, 3136, 33884, 8792, 4800, 4736, 5184, 5696],
    [576, 11344, 4800, 34392, 7256, 2624, 7768, 3136, 42067, 8784, 4736, 4736, 5184, 5696],
    [576, 26200, 4864, 34400, 7264, 2624, 7776, 3136, 34908, 8792, 4800, 4736, 5184, 5696],
    [9280, 35416, 4800, 42584, 36440, 2624, 36947, 3136, 43091, 12376, 4736, 4736, 5184, 10816],
    [9280, 35424, 4864, 20064, 7264, 2624, 7776, 3136, 35932, 12384, 4800, 4736, 5184, 10816],
    [9280, 11344, 4800, 42584, 36440, 2624, 36947, 3136, 43603, 12368, 4736, 4736, 5184, 10816],
    [4800, 4800, 22620, 4800, 4800, 4800, 4800, 4800, 44124, 4800, 4800, 4800, 4800, 4800],
    [576, 6232, 4864, 25184, 36448, 2624, 36948, 3136, 37468, 8792, 4800, 4736, 5184, 576],
    [9280, 37976, 4800, 44632, 39000, 2624, 39507, 3136, 45139, 12376, 4736, 4736, 5184, 10816],
    [9280, 37984, 4864, 18016, 14944, 2624, 14944, 3136, 38492, 12384, 4800, 4736, 5184, 10816],
    [9280, 11344, 4800, 44632, 39000, 2624, 39507, 3136, 45651, 12368, 4736, 4736, 5184, 10816],
    [4800, 4800, 4864, 39516, 39516, 4800, 39516, 4800, 39516, 4800, 4800, 4800, 4800, 4800],
    [576, 11352, 4864, 27232, 39008, 2624, 39508, 3136, 40028, 8792, 4800, 4736, 5184, 5696],
    [9280, 11352, 4864, 31840, 29280, 2624, 4864, 3136, 40540, 12376, 4800, 4736, 5184, 10816],
    [576, 11344, 4800, 41048, 29272, 2624, 4800, 3136, 46163, 8784, 4736, 4736, 5184, 5696],
    [576, 26200, 4864, 41056, 29280, 2624, 4864, 3136, 41564, 8792, 4800, 4736, 5184, 5696],
    [576, 11352, 4864, 34400, 7264, 2624, 7776, 3136, 42076, 8792, 4800, 4736, 5184, 5696],
    [576, 26192, 4800, 46680, 36440, 2624, 36947, 3136, 47187, 8784, 4736, 4736, 5184, 5696],
    [9280, 35424, 4864, 42592, 36448, 2624, 36948, 3136, 43100, 12384, 4800, 4736, 5184, 10816],
    [9280, 11352, 4864, 42592, 36448, 2624, 36948, 3136, 43612, 12376, 4800, 4736, 5184, 10816],
    [4800, 4800, 4864, 4800, 4800, 4800, 4800, 4800, 44124, 4800, 4800, 4800, 4800, 4800],
    [576, 26192, 4800, 27224, 39000, 2624, 39507, 3136, 47699, 8784, 4736, 4736, 5184, 5696],
    [9280, 37984, 4864, 44640, 39008, 2624, 39508, 3136, 45148, 12384, 4800, 4736, 5184, 10816],
    [9280, 11352, 4864, 44640, 39008, 2624, 39508, 3136, 45660, 12376, 4800, 4736, 5184, 10816],
    [576, 11352, 4864, 41056, 29280, 2624, 4864, 3136, 46172, 8792, 4800, 4736, 5184, 5696],
    [576, 11344, 4800, 46680, 36440, 2624, 36947, 3136, 48211, 8784, 4736, 4736, 5184, 5696],
    [576, 26200, 4864, 46688, 36448, 2624, 36948, 3136, 47196, 8792, 4800, 4736, 5184, 5696],
    [576, 26200, 4864, 27232, 39008, 2624, 39508, 3136, 47708, 8792, 4800, 4736, 5184, 5696],
    [576, 11352, 4864, 46688, 36448, 2624, 36948, 3136, 48220, 8792, 4800, 4736, 5184, 5696],
];

/// The register each backward state answers at the start of the text (or
/// at once, when [`REVERSE_ABSORBING`]).
const REVERSE_END: [usize; 95] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

/// The backward states that answer as soon as they are entered.
const REVERSE_ABSORBING: [bool; 95] = [
    false, false, false, false, false, false, false, false, false, true, false, false, false,
    false, false, false, false, false, false, false, false, false, false, false, false, false,
    false, false, false, false, false, false, false, false, false, false, false, false, false,
    false, false, false, false, false, false, false, false, false, false, false, false, false,
    false, false, false, false, false, false, false, false, false, false, false, false, false,
    false, false, false, false, false, false, false, false, false, false, false, false, false,
    false, false, false, false, false, false, false, false, false, false, false, false, false,
    false, false, false, false,
];
