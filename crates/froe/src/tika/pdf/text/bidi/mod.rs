//! `java.text.Bidi` as JDK 21 runs it — `jdk.internal.icu.text.BidiBase`
//! and `BidiLine`, ICU's implementation of UAX #9 — for what
//! `PDFTextStripper.handleDirection` asks of it: `new Bidi(word,
//! DIRECTION_DEFAULT_LEFT_TO_RIGHT)`, `isMixed`, `getBaseLevel`, the runs and
//! `Bidi.reorderVisually`. Only the default reordering mode without options
//! is ported, which is all `java.text.Bidi` uses.
//!
//! The port follows `BidiBase` step by step, with Java's byte arithmetic
//! (levels are `i8`, the override flag is the sign bit): `getDirProps`
//! ([`explicit`]: paragraphs, their levels, first-strong isolates),
//! `resolveExplicitLevels` (X1–X9, with the paired-bracket pass of
//! [`brackets`]), `resolveImplicitLevels` over ICU's state tables
//! ([`implicit`]: W1–I2) and `adjustWSLevels` (L1).
//!
//! The data comes from the image's JVM ([`tables`]): `UBiDiProps`'s classes
//! and paired brackets, `Character.isMirrored`, and `PDFBox`'s
//! `BidiMirroring.txt` map.

mod brackets;
mod explicit;
mod implicit;
mod tables;

#[cfg(test)]
mod tests;

use super::strings::reverse;

/// `L`.
const L: u8 = 0;
/// `R`.
const R: u8 = 1;
/// `EN`.
const EN: u8 = 2;
/// `ES`.
const ES: u8 = 3;
/// `ET`.
const ET: u8 = 4;
/// `AN`.
const AN: u8 = 5;
/// `CS`.
const CS: u8 = 6;
/// `B`.
const B: u8 = 7;
/// `S`.
const S: u8 = 8;
/// `WS`.
const WS: u8 = 9;
/// `ON`.
const ON: u8 = 10;
/// `LRE`.
const LRE: u8 = 11;
/// `LRO`.
const LRO: u8 = 12;
/// `AL`.
const AL: u8 = 13;
/// `RLE`.
const RLE: u8 = 14;
/// `RLO`.
const RLO: u8 = 15;
/// `PDF`.
const PDF: u8 = 16;
/// `NSM`.
const NSM: u8 = 17;
/// `BN`.
const BN: u8 = 18;
/// `FSI`.
const FSI: u8 = 19;
/// `LRI`.
const LRI: u8 = 20;
/// `RLI`.
const RLI: u8 = 21;
/// `PDI`.
const PDI: u8 = 22;
/// `ENL`: EN after W7.
const ENL: u8 = 23;
/// `ENR`: EN not subject to W7.
const ENR: u8 = 24;
/// `CHAR_DIRECTION_COUNT`: classes from 23 up read as ON.
const CHAR_DIRECTION_COUNT: u8 = 23;

/// `MAX_EXPLICIT_LEVEL`.
const MAX_EXPLICIT_LEVEL: i8 = 125;
/// `LEVEL_OVERRIDE` (the sign bit of a level).
const LEVEL_OVERRIDE: i8 = i8::MIN;
/// `LEVEL_DEFAULT_LTR`.
const LEVEL_DEFAULT_LTR: i8 = 0x7e;
/// `ISOLATE`: added to the stack entries of isolates.
const ISOLATE: i16 = 0x0100;

/// `LTR` direction.
const LTR: u8 = 0;
/// `RTL` direction.
const RTL: u8 = 1;
/// `MIXED` direction.
const MIXED: u8 = 2;

/// `DirPropFlag(dir)`.
const fn flag(dir: u8) -> u32 {
    1 << dir
}

/// `DirPropFlagMultiRuns`.
const MULTI_RUNS: u32 = 1 << 31;
/// `MASK_LTR`.
const MASK_LTR: u32 =
    flag(L) | flag(EN) | flag(ENL) | flag(ENR) | flag(AN) | flag(LRE) | flag(LRO) | flag(LRI);
/// `MASK_RTL`.
const MASK_RTL: u32 = flag(R) | flag(AL) | flag(RLE) | flag(RLO) | flag(RLI);
/// `MASK_EXPLICIT`.
const MASK_EXPLICIT: u32 = flag(LRE) | flag(LRO) | flag(RLE) | flag(RLO) | flag(PDF);
/// `MASK_BN_EXPLICIT`.
const MASK_BN_EXPLICIT: u32 = flag(BN) | MASK_EXPLICIT;
/// `MASK_ISO`.
const MASK_ISO: u32 = flag(LRI) | flag(RLI) | flag(FSI) | flag(PDI);
/// `MASK_B_S`.
const MASK_B_S: u32 = flag(B) | flag(S);
/// `MASK_WS`.
const MASK_WS: u32 = MASK_B_S | flag(WS) | MASK_BN_EXPLICIT | MASK_ISO;
/// `MASK_POSSIBLE_N`.
const MASK_POSSIBLE_N: u32 = flag(ON) | flag(CS) | flag(ES) | flag(ET) | MASK_WS;
/// `MASK_EMBEDDING`.
const MASK_EMBEDDING: u32 = flag(NSM) | MASK_POSSIBLE_N;

/// `NoOverride(level)`.
const fn no_override(level: i8) -> i8 {
    level & 0x7f
}

/// `GetLRFromLevel(level)`.
const fn lr_from_level(level: i8) -> u8 {
    (level & 1).cast_unsigned()
}

/// `DirPropFlagLR(level)`.
const fn flag_lr(level: i8) -> u32 {
    if level & 1 == 0 { flag(L) } else { flag(R) }
}

/// `DirPropFlagE(level)`.
const fn flag_embedding(level: i8) -> u32 {
    if level & 1 == 0 { flag(LRE) } else { flag(RLE) }
}

/// `DirPropFlagO(level)`.
const fn flag_override(level: i8) -> u32 {
    if level & 1 == 0 { flag(LRO) } else { flag(RLO) }
}

/// Looks a code point up in a `(first, last, value)` run table.
fn run_value(table: &[(u32, u32, u8)], code_point: u32) -> Option<u8> {
    let index = table.partition_point(|run| run.1 < code_point);
    let &(first, last, value) = table.get(index)?;
    (first <= code_point && code_point <= last).then_some(value)
}

/// `getCustomizedClass(c)`: `UBiDiProps.getClass`, ON past the known
/// classes.
fn class_of(code_point: u32) -> u8 {
    let class = run_value(tables::CLASSES, code_point).unwrap_or(L);
    if class >= CHAR_DIRECTION_COUNT {
        ON
    } else {
        class
    }
}

/// `getPairedBracketType(c)` (1 open, 2 close, 0 none) and
/// `getPairedBracket(c)` (`c` itself when none).
fn paired_bracket(code_point: u32) -> (u8, u32) {
    match tables::BRACKETS.binary_search_by_key(&code_point, |entry| entry.0) {
        Ok(index) => (tables::BRACKETS[index].1, tables::BRACKETS[index].2),
        Err(_) => (0, code_point),
    }
}

/// `Character.isMirrored(codePoint)`.
fn is_mirrored(code_point: u32) -> bool {
    run_value(tables::MIRRORED, code_point).is_some()
}

/// `PDFTextStripper.MIRRORING_CHAR_MAP.get(character)`.
fn mirror(unit: u16) -> Option<u16> {
    tables::MIRRORING
        .binary_search_by_key(&unit, |entry| entry.0)
        .ok()
        .map(|index| tables::MIRRORING[index].1)
}

/// `String.codePointAt(index)`: a pair starting at the index, else the unit.
fn code_point_at(text: &[u16], index: usize) -> u32 {
    let unit = text[index];
    if (0xD800..=0xDBFF).contains(&unit)
        && let Some(&next) = text.get(index + 1)
        && (0xDC00..=0xDFFF).contains(&next)
    {
        return 0x10000 + ((u32::from(unit) - 0xD800) << 10) + (u32::from(next) - 0xDC00);
    }
    u32::from(unit)
}

/// A paragraph: `paras_limit` and `paras_level`.
#[derive(Clone, Copy, Debug)]
struct Paragraph {
    /// The index after its last unit (its `B` included).
    limit: usize,
    /// Its level.
    level: i8,
}

/// `Isolate`: the implicit-resolution state saved at an isolate initiator.
#[derive(Clone, Copy, Debug, Default)]
struct Isolate {
    /// `startON`.
    start_on: i32,
    /// `start1`.
    start1: usize,
    /// `stateImp`.
    state_implicit: usize,
    /// `state`.
    state: usize,
}

/// `BidiBase` after `setPara(text, LEVEL_DEFAULT_LTR, null)`.
#[derive(Debug)]
pub(crate) struct Bidi<'a> {
    /// `text`.
    text: &'a [u16],
    /// `dirProps`.
    dir_props: Vec<u8>,
    /// `levels`.
    levels: Vec<i8>,
    /// `flags`.
    flags: u32,
    /// `paraLevel`.
    para_level: i8,
    /// `paras_limit`, `paras_level`.
    paragraphs: Vec<Paragraph>,
    /// `direction`.
    direction: u8,
    /// `trailingWSStart`.
    trailing_ws_start: usize,
    /// `isolateCount`.
    isolate_count: i32,
    /// `isolates`.
    isolates: Vec<Isolate>,
}

/// A run: logical start, limit and level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Run {
    /// `getRunStart`.
    pub(crate) start: usize,
    /// `getRunLimit`.
    pub(crate) limit: usize,
    /// `getRunLevel`.
    pub(crate) level: i8,
}

impl<'a> Bidi<'a> {
    /// `new Bidi(text, Bidi.DIRECTION_DEFAULT_LEFT_TO_RIGHT)`.
    pub(crate) fn new(text: &'a [u16]) -> Self {
        let mut bidi = Self {
            text,
            dir_props: vec![0; text.len()],
            levels: vec![0; text.len()],
            flags: 0,
            para_level: LEVEL_DEFAULT_LTR,
            paragraphs: vec![Paragraph { limit: 0, level: 0 }],
            direction: lr_from_level(LEVEL_DEFAULT_LTR),
            trailing_ws_start: 0,
            isolate_count: 0,
            isolates: Vec::new(),
        };
        if text.is_empty() {
            bidi.para_level &= 1;
            bidi.flags = flag_lr(bidi.para_level);
            bidi.paragraphs.clear();
            return bidi;
        }
        bidi.dir_props();
        bidi.trailing_ws_start = text.len();
        bidi.direction = bidi.resolve_explicit_levels();
        bidi.isolate_count = -1;
        if bidi.direction == MIXED {
            bidi.resolve_runs();
            bidi.adjust_ws_levels();
        } else {
            bidi.trailing_ws_start = 0;
        }
        bidi
    }

    /// The text's length.
    fn length(&self) -> usize {
        self.text.len()
    }

    /// `GetParaLevelAt(index)`.
    fn para_level_at(&self, index: usize) -> i8 {
        if self
            .paragraphs
            .first()
            .is_none_or(|first| index < first.limit)
        {
            return self.para_level;
        }
        self.paragraphs
            .iter()
            .skip(1)
            .find(|paragraph| index < paragraph.limit)
            .or(self.paragraphs.last())
            .map_or(self.para_level, |paragraph| paragraph.level)
    }

    /// The (X10) loop of `setPara`: each level run resolved with its `sor`
    /// and `eor`, or the whole text at once when there is one paragraph
    /// and a single level.
    fn resolve_runs(&mut self) {
        let length = self.length();
        if self.paragraphs.len() <= 1 && self.flags & MULTI_RUNS == 0 {
            let sor = lr_from_level(self.para_level_at(0));
            let eor = lr_from_level(self.para_level_at(length - 1));
            self.resolve_implicit_levels(0, length, sor, eor);
            return;
        }
        let level = self.para_level_at(0);
        let mut next_level = self.levels[0];
        let mut eor = if level < next_level {
            lr_from_level(next_level)
        } else {
            lr_from_level(level)
        };
        let mut limit = 0;
        loop {
            let mut start = limit;
            let level = next_level;
            let sor = if start > 0 && self.dir_props[start - 1] == B {
                lr_from_level(self.para_level_at(start))
            } else {
                eor
            };
            limit += 1;
            while limit < length
                && (self.levels[limit] == level
                    || flag(self.dir_props[limit]) & MASK_BN_EXPLICIT != 0)
            {
                limit += 1;
            }
            next_level = if limit < length {
                self.levels[limit]
            } else {
                self.para_level_at(length - 1)
            };
            eor = if no_override(level) < no_override(next_level) {
                lr_from_level(next_level)
            } else {
                lr_from_level(level)
            };
            if level & LEVEL_OVERRIDE == 0 {
                self.resolve_implicit_levels(start, limit, sor, eor);
            } else {
                while start < limit {
                    self.levels[start] &= 0x7f;
                    start += 1;
                }
            }
            if limit >= length {
                break;
            }
        }
    }

    /// `adjustWSLevels` (L1, and the levels of the characters X9 removes):
    /// white space before a paragraph or segment separator or the end at the
    /// paragraph level, `BN` and embedding codes at the level of the
    /// character after them.
    fn adjust_ws_levels(&mut self) {
        if self.flags & MASK_WS == 0 {
            return;
        }
        let mut index = self.trailing_ws_start;
        while index > 0 {
            while index > 0 && flag(self.dir_props[index - 1]) & MASK_WS != 0 {
                index -= 1;
                self.levels[index] = self.para_level_at(index);
            }
            while index > 0 {
                index -= 1;
                let current = flag(self.dir_props[index]);
                if current & MASK_BN_EXPLICIT != 0 {
                    self.levels[index] = self.levels[index + 1];
                } else if current & MASK_B_S != 0 {
                    self.levels[index] = self.para_level_at(index);
                    break;
                }
            }
        }
    }

    /// `getBaseLevel()`.
    pub(crate) fn base_level(&self) -> i8 {
        self.para_level
    }

    /// `isMixed()`: neither left-to-right nor right-to-left throughout.
    pub(crate) fn is_mixed(&self) -> bool {
        let left_to_right = self.direction == LTR && self.para_level & 1 == 0;
        let right_to_left = self.direction == RTL && self.para_level & 1 == 1;
        !left_to_right && !right_to_left
    }

    /// `getLevelAt(index)`.
    #[cfg(test)]
    pub(crate) fn level_at(&self, index: usize) -> i8 {
        if index >= self.length() {
            return self.para_level;
        }
        if self.direction != MIXED || index >= self.trailing_ws_start {
            self.para_level_at(index)
        } else {
            self.levels[index]
        }
    }

    /// `getRunCount()` runs in logical order (`getRunStart`,
    /// `getRunLimit`, `getRunLevel`): one run at the paragraph level unless
    /// mixed, else the maximal runs of one level.
    pub(crate) fn runs(&self) -> Vec<Run> {
        let length = self.length();
        if length == 0 {
            return Vec::new();
        }
        if self.direction != MIXED {
            return vec![Run {
                start: 0,
                limit: length,
                level: self.para_level,
            }];
        }
        let mut runs: Vec<Run> = Vec::new();
        for (index, &level) in self.levels.iter().enumerate() {
            match runs.last_mut() {
                Some(run) if run.level == level => run.limit = index + 1,
                _ => runs.push(Run {
                    start: index,
                    limit: index + 1,
                    level,
                }),
            }
        }
        runs
    }
}

/// `BidiLine.reorderVisual(levels)`, the index map `Bidi.reorderVisually`
/// applies: sequences at or above each level from the highest down to the
/// lowest odd one reversed.
pub(crate) fn reorder_visual(levels: &[i8]) -> Vec<usize> {
    let mut index_map: Vec<usize> = (0..levels.len()).collect();
    let (Some(&minimum), Some(&maximum)) = (levels.iter().min(), levels.iter().max()) else {
        return index_map;
    };
    if minimum == maximum && minimum & 1 == 0 {
        return index_map;
    }
    let lowest = minimum | 1;
    let mut level = maximum;
    while level >= lowest {
        let mut start = 0;
        loop {
            while start < levels.len() && levels[start] < level {
                start += 1;
            }
            if start >= levels.len() {
                break;
            }
            let mut limit = start + 1;
            while limit < levels.len() && levels[limit] >= level {
                limit += 1;
            }
            index_map[start..limit].reverse();
            if limit == levels.len() {
                break;
            }
            start = limit + 1;
        }
        level -= 1;
    }
    index_map
}

/// `PDFTextStripper.handleDirection(word)`: a word with mixed or
/// right-to-left text as its runs in visual order, the right-to-left ones
/// reversed with mirrored characters swapped by `BidiMirroring.txt`.
pub(crate) fn handle_direction(word: &[u16]) -> Vec<u16> {
    let bidi = Bidi::new(word);
    if !bidi.is_mixed() && bidi.base_level() == 0 {
        return word.to_vec();
    }
    let runs = bidi.runs();
    let levels: Vec<i8> = runs.iter().map(|run| run.level).collect();
    let mut result = Vec::with_capacity(word.len());
    for index in reorder_visual(&levels) {
        let run = runs[index];
        if levels[index] & 1 == 0 {
            result.extend_from_slice(&word[run.start..run.limit]);
            continue;
        }
        for position in (run.start..run.limit).rev() {
            let unit = word[position];
            let mirrored = is_mirrored(code_point_at(word, position))
                .then(|| mirror(unit))
                .flatten();
            result.push(mirrored.unwrap_or(unit));
        }
    }
    result
}

/// `TextPosition.getVisuallyOrderedUnicode()`: the text reversed when it
/// holds a right-to-left (`Character.getDirectionality` R or AL) code point
/// and is more than that one code point.
pub(crate) fn visually_ordered_unicode(text: &[u16]) -> Vec<u16> {
    use crate::tika::pdf::font_data::unicode::{
        RIGHT_TO_LEFT, RIGHT_TO_LEFT_ARABIC, character_directionality,
    };
    let mut index = 0;
    while index < text.len() {
        let code_point = code_point_at(text, index);
        let next = index + if code_point > 0xFFFF { 2 } else { 1 };
        let right_to_left = matches!(
            character_directionality(code_point),
            Some(RIGHT_TO_LEFT | RIGHT_TO_LEFT_ARABIC)
        );
        if right_to_left && (index != 0 || next < text.len()) {
            return reverse(text);
        }
        index = next;
    }
    text.to_vec()
}
