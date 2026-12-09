//! `BidiBase.getDirProps` (P1–P3 with first-strong isolates) and
//! `resolveExplicitLevels` (X1–X9).

use super::brackets::BracketData;
use super::{
    AL, AN, B, BN, Bidi, FSI, ISOLATE, L, LEVEL_OVERRIDE, LRE, LRI, LRO, LTR, MASK_EMBEDDING,
    MASK_EXPLICIT, MASK_ISO, MASK_LTR, MASK_POSSIBLE_N, MASK_RTL, MAX_EXPLICIT_LEVEL, MIXED,
    MULTI_RUNS, ON, PDF, PDI, Paragraph, R, RLE, RLI, RLO, RTL, WS, class_of, flag, flag_embedding,
    flag_lr, flag_override, no_override,
};

/// `CR`.
const CR: u16 = 0x0D;
/// `LF`.
const LF: u16 = 0x0A;
/// The capacity of `getDirProps`' isolate stacks (`MAX_EXPLICIT_LEVEL + 1`).
const STACK_SIZE: usize = 126;

/// `getDirProps`' search state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seeking {
    /// `NOT_SEEKING_STRONG`.
    Nothing,
    /// `SEEKING_STRONG_FOR_PARA`.
    Paragraph,
    /// `SEEKING_STRONG_FOR_FSI`.
    FirstStrongIsolate,
    /// `LOOKING_FOR_PDI`.
    PopDirectionalIsolate,
}

/// `getDirProps`' isolate stacks.
struct Scan {
    /// `state`.
    state: Seeking,
    /// `isolateStartStack`.
    isolate_starts: [usize; STACK_SIZE],
    /// `previousStateStack`.
    previous_states: [Seeking; STACK_SIZE],
    /// `stackLast`.
    stack_last: i32,
}

impl Scan {
    /// The top entry, when within the stacks' capacity.
    fn top(&self) -> Option<usize> {
        usize::try_from(self.stack_last)
            .ok()
            .filter(|&top| top < STACK_SIZE)
    }
}

/// The explicit stack of `resolveExplicitLevels`, with its counters.
struct Explicit {
    /// `embeddingLevel`.
    embedding_level: i8,
    /// `previousLevel`.
    previous_level: i8,
    /// `lastCcPos`.
    last_cc_position: usize,
    /// `stack`.
    stack: [i16; STACK_SIZE + 1],
    /// `stackLast`.
    stack_last: usize,
    /// `overflowIsolateCount`.
    overflow_isolates: i32,
    /// `overflowEmbeddingCount`.
    overflow_embeddings: i32,
    /// `validIsolateCount`.
    valid_isolates: i32,
}

/// The least greater even level (LRE, LRO, LRI).
fn even_above(level: i8) -> i8 {
    ((i32::from(level) + 2) & 0x7e) as i8
}

/// The least greater odd level (RLE, RLO, RLI).
fn odd_above(level: i8) -> i8 {
    ((i32::from(no_override(level)) + 1) | 1) as i8
}

impl Bidi<'_> {
    /// `getDirProps()`: each unit's class (a pair's lead unit as `BN`), the
    /// flags, the paragraphs and their default levels, FSI resolved to LRI or
    /// RLI.
    pub(super) fn dir_props(&mut self) {
        let length = self.length();
        let mut scan = Scan {
            state: Seeking::Paragraph,
            isolate_starts: [0; STACK_SIZE],
            previous_states: [Seeking::Nothing; STACK_SIZE],
            stack_last: -1,
        };
        let mut index = 0;
        while index < length {
            let start = index;
            let code_point = super::code_point_at(self.text, index);
            index += if code_point > 0xFFFF { 2 } else { 1 };
            let last = index - 1;
            let class = class_of(code_point);
            self.flags |= flag(class);
            self.dir_props[last] = class;
            if last > start {
                self.flags |= flag(BN);
                self.dir_props[start] = BN;
            }
            self.scan_class(&mut scan, class, index);
        }
        if scan.stack_last > i32::from(MAX_EXPLICIT_LEVEL) {
            scan.stack_last = i32::from(MAX_EXPLICIT_LEVEL);
            scan.state = Seeking::FirstStrongIsolate;
        }
        while let Some(top) = scan.top() {
            if scan.state == Seeking::FirstStrongIsolate {
                self.flags |= flag(LRI);
                break;
            }
            scan.state = scan.previous_states[top];
            scan.stack_last -= 1;
        }
        if let Some(paragraph) = self.paragraphs.last_mut() {
            paragraph.limit = length;
        }
        self.para_level = self.paragraphs[0].level;
        for paragraph in &self.paragraphs {
            self.flags |= flag_lr(paragraph.level);
        }
    }

    /// The part of `getDirProps`' loop after a code point's class is set;
    /// `next` is the index after it.
    fn scan_class(&mut self, scan: &mut Scan, class: u8, next: usize) {
        match class {
            L | R | AL => {
                if scan.state == Seeking::Paragraph {
                    let level = i8::from(class != L);
                    if let Some(paragraph) = self.paragraphs.last_mut() {
                        paragraph.level = level;
                    }
                    scan.state = Seeking::Nothing;
                } else if scan.state == Seeking::FirstStrongIsolate {
                    if let Some(top) = scan.top() {
                        if class == L {
                            self.flags |= flag(LRI);
                        } else {
                            self.dir_props[scan.isolate_starts[top]] = RLI;
                            self.flags |= flag(RLI);
                        }
                    }
                    scan.state = Seeking::PopDirectionalIsolate;
                }
            }
            FSI | LRI | RLI => {
                scan.stack_last += 1;
                if let Some(top) = scan.top() {
                    scan.isolate_starts[top] = next - 1;
                    scan.previous_states[top] = scan.state;
                }
                if class == FSI {
                    self.dir_props[next - 1] = LRI;
                    scan.state = Seeking::FirstStrongIsolate;
                } else {
                    scan.state = Seeking::PopDirectionalIsolate;
                }
            }
            PDI => {
                if scan.state == Seeking::FirstStrongIsolate && scan.top().is_some() {
                    self.flags |= flag(LRI);
                }
                if scan.stack_last >= 0 {
                    if let Some(top) = scan.top() {
                        scan.state = scan.previous_states[top];
                    }
                    scan.stack_last -= 1;
                }
            }
            B => self.scan_paragraph_end(scan, next),
            _ => {}
        }
    }

    /// A paragraph separator in `getDirProps` (a CR before LF does not
    /// count): the paragraph ends, and a new one starts unless at the end.
    fn scan_paragraph_end(&mut self, scan: &mut Scan, next: usize) {
        if next < self.length() && self.text[next - 1] == CR && self.text[next] == LF {
            return;
        }
        if let Some(paragraph) = self.paragraphs.last_mut() {
            paragraph.limit = next;
        }
        if next < self.length() {
            self.paragraphs.push(Paragraph { limit: 0, level: 0 });
            scan.state = Seeking::Paragraph;
            scan.stack_last = -1;
        }
    }

    /// `directionFromFlags()`.
    pub(super) fn direction_from_flags(&self) -> u8 {
        let flags = self.flags;
        if !(flags & MASK_RTL != 0 || (flags & flag(AN) != 0 && flags & MASK_POSSIBLE_N != 0)) {
            LTR
        } else if flags & MASK_LTR == 0 {
            RTL
        } else {
            MIXED
        }
    }

    /// `resolveExplicitLevels()`: the direction, and when mixed every
    /// unit's explicit level with the paired brackets resolved.
    pub(super) fn resolve_explicit_levels(&mut self) -> u8 {
        self.isolate_count = 0;
        let direction = self.direction_from_flags();
        if direction != MIXED {
            return direction;
        }
        let mut brackets = BracketData::new(self.para_level_at(0));
        if self.flags & (MASK_EXPLICIT | MASK_ISO) == 0 {
            self.paragraph_levels_only(&mut brackets);
            return direction;
        }
        let level = self.para_level_at(0);
        let mut explicit = Explicit {
            embedding_level: level,
            previous_level: level,
            last_cc_position: 0,
            stack: [0; STACK_SIZE + 1],
            stack_last: 0,
            overflow_isolates: 0,
            overflow_embeddings: 0,
            valid_isolates: 0,
        };
        explicit.stack[0] = i16::from(level);
        self.flags = 0;
        for index in 0..self.length() {
            self.explicit_unit(&mut explicit, &mut brackets, index);
        }
        if self.flags & MASK_EMBEDDING != 0 {
            self.flags |= flag_lr(self.para_level);
        }
        self.direction_from_flags()
    }

    /// The branch of `resolveExplicitLevels` for text without explicit
    /// codes: each paragraph at its level, brackets still matched.
    fn paragraph_levels_only(&mut self, brackets: &mut BracketData) {
        let mut start = 0;
        for paragraph_index in 0..self.paragraphs.len() {
            let Paragraph { limit, level } = self.paragraphs[paragraph_index];
            for index in start..limit {
                self.levels[index] = level;
                match self.dir_props[index] {
                    BN => {}
                    B => {
                        if index + 1 < self.length() {
                            if self.text[index] == CR && self.text[index + 1] == LF {
                                continue;
                            }
                            brackets.process_paragraph(level);
                        }
                    }
                    _ => self.bracket_process_char(brackets, index),
                }
            }
            start = limit;
        }
    }

    /// One unit of `resolveExplicitLevels`' (Xn) loop.
    fn explicit_unit(&mut self, explicit: &mut Explicit, brackets: &mut BracketData, index: usize) {
        match self.dir_props[index] {
            LRE | RLE | LRO | RLO => self.explicit_embedding(explicit, index),
            PDF => {
                self.flags |= flag(BN);
                self.levels[index] = explicit.previous_level;
                if explicit.overflow_isolates > 0 {
                    // An overflowing isolate's PDF does nothing.
                } else if explicit.overflow_embeddings > 0 {
                    explicit.overflow_embeddings -= 1;
                } else if explicit.stack_last > 0 && explicit.stack[explicit.stack_last] < ISOLATE {
                    explicit.last_cc_position = index;
                    explicit.stack_last -= 1;
                    explicit.embedding_level = explicit.stack[explicit.stack_last] as i8;
                }
            }
            LRI | RLI => self.explicit_isolate(explicit, brackets, index),
            PDI => self.explicit_pop_isolate(explicit, brackets, index),
            B => self.explicit_paragraph(explicit, brackets, index),
            BN => {
                self.levels[index] = explicit.previous_level;
                self.flags |= flag(BN);
            }
            _ => {
                let embedding = explicit.embedding_level;
                if no_override(embedding) != no_override(explicit.previous_level) {
                    brackets.process_boundary(
                        &self.dir_props,
                        explicit.last_cc_position,
                        explicit.previous_level,
                        embedding,
                    );
                    self.flags |= MULTI_RUNS;
                    self.flags |= if embedding & LEVEL_OVERRIDE != 0 {
                        flag_override(embedding)
                    } else {
                        flag_embedding(embedding)
                    };
                }
                explicit.previous_level = embedding;
                self.levels[index] = embedding;
                self.bracket_process_char(brackets, index);
                self.flags |= flag(self.dir_props[index]);
            }
        }
    }

    /// LRE, RLE, LRO, RLO (X2–X5).
    fn explicit_embedding(&mut self, explicit: &mut Explicit, index: usize) {
        let class = self.dir_props[index];
        self.flags |= flag(BN);
        self.levels[index] = explicit.previous_level;
        let new_level = if class == LRE || class == LRO {
            even_above(explicit.embedding_level)
        } else {
            odd_above(explicit.embedding_level)
        };
        if new_level <= MAX_EXPLICIT_LEVEL
            && explicit.overflow_isolates == 0
            && explicit.overflow_embeddings == 0
        {
            explicit.last_cc_position = index;
            explicit.embedding_level = new_level;
            if class == LRO || class == RLO {
                explicit.embedding_level |= LEVEL_OVERRIDE;
            }
            explicit.stack_last += 1;
            explicit.stack[explicit.stack_last] = i16::from(explicit.embedding_level);
        } else if explicit.overflow_isolates == 0 {
            explicit.overflow_embeddings += 1;
        }
    }

    /// LRI, RLI (X5a, X5b).
    fn explicit_isolate(
        &mut self,
        explicit: &mut Explicit,
        brackets: &mut BracketData,
        index: usize,
    ) {
        let class = self.dir_props[index];
        let embedding = explicit.embedding_level;
        self.flags |= flag(ON) | flag_lr(embedding);
        self.levels[index] = no_override(embedding);
        if no_override(embedding) != no_override(explicit.previous_level) {
            brackets.process_boundary(
                &self.dir_props,
                explicit.last_cc_position,
                explicit.previous_level,
                embedding,
            );
            self.flags |= MULTI_RUNS;
        }
        explicit.previous_level = embedding;
        let new_level = if class == LRI {
            even_above(embedding)
        } else {
            odd_above(embedding)
        };
        if new_level <= MAX_EXPLICIT_LEVEL
            && explicit.overflow_isolates == 0
            && explicit.overflow_embeddings == 0
        {
            self.flags |= flag(class);
            explicit.last_cc_position = index;
            explicit.valid_isolates += 1;
            self.isolate_count = self.isolate_count.max(explicit.valid_isolates);
            explicit.embedding_level = new_level;
            explicit.stack_last += 1;
            explicit.stack[explicit.stack_last] = i16::from(new_level) + ISOLATE;
            brackets.process_isolate(new_level);
        } else {
            self.dir_props[index] = WS;
            explicit.overflow_isolates += 1;
        }
    }

    /// PDI (X6a).
    fn explicit_pop_isolate(
        &mut self,
        explicit: &mut Explicit,
        brackets: &mut BracketData,
        index: usize,
    ) {
        if no_override(explicit.embedding_level) != no_override(explicit.previous_level) {
            brackets.process_boundary(
                &self.dir_props,
                explicit.last_cc_position,
                explicit.previous_level,
                explicit.embedding_level,
            );
            self.flags |= MULTI_RUNS;
        }
        if explicit.overflow_isolates > 0 {
            explicit.overflow_isolates -= 1;
            self.dir_props[index] = WS;
        } else if explicit.valid_isolates > 0 {
            self.flags |= flag(PDI);
            explicit.last_cc_position = index;
            explicit.overflow_embeddings = 0;
            while explicit.stack[explicit.stack_last] < ISOLATE {
                explicit.stack_last -= 1;
            }
            explicit.stack_last -= 1;
            explicit.valid_isolates -= 1;
            brackets.process_pop_isolate();
        } else {
            self.dir_props[index] = WS;
        }
        explicit.embedding_level = (explicit.stack[explicit.stack_last] & !ISOLATE) as i8;
        self.flags |= flag(ON) | flag_lr(explicit.embedding_level);
        explicit.previous_level = explicit.embedding_level;
        self.levels[index] = no_override(explicit.embedding_level);
    }

    /// B: the paragraph level, and the stack reset for the next paragraph.
    fn explicit_paragraph(
        &mut self,
        explicit: &mut Explicit,
        brackets: &mut BracketData,
        index: usize,
    ) {
        self.flags |= flag(B);
        self.levels[index] = self.para_level_at(index);
        if index + 1 < self.length() {
            if self.text[index] == CR && self.text[index + 1] == LF {
                return;
            }
            explicit.overflow_embeddings = 0;
            explicit.overflow_isolates = 0;
            explicit.valid_isolates = 0;
            explicit.stack_last = 0;
            let level = self.para_level_at(index + 1);
            explicit.previous_level = level;
            explicit.embedding_level = level;
            explicit.stack[0] = i16::from(level);
            brackets.process_paragraph(level);
        }
    }
}
