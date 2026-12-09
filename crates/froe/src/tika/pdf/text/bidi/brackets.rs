//! `BidiBase`'s paired-bracket handling (BD16, N0), done while the
//! explicit levels are resolved: `bracketInit`, `bracketProcessB`,
//! `bracketProcessBoundary`, `bracketProcessLRI_RLI`, `bracketProcessPDI`,
//! `bracketAddOpening`, `fixN0c`, `bracketProcessClosing` and
//! `bracketProcessChar`.

use super::{
    AL, AN, Bidi, EN, ENL, ENR, L, LEVEL_OVERRIDE, MASK_ISO, NSM, ON, R, S, WS, flag, no_override,
    paired_bracket,
};

/// `FOUND_L`.
const FOUND_L: u16 = 1 << L;
/// `FOUND_R`.
const FOUND_R: u16 = 1 << R;
/// `BidiPairedBracketType.OPEN`.
const OPEN: u8 = 1;

/// `Opening`: a pending opening bracket.
#[derive(Clone, Copy, Debug, Default)]
struct Opening {
    /// `position`.
    position: usize,
    /// `match`: the closing character, `-position` of the closing bracket
    /// for an unstable N0c match, 0 once neutralised.
    matching: i64,
    /// `contextPos`.
    context_position: usize,
    /// `flags`: `FOUND_L`/`FOUND_R` inside the pair.
    flags: u16,
    /// `contextDir`.
    context_direction: u8,
}

/// `IsoRun`: the bracket state of one isolate nesting level.
#[derive(Clone, Copy, Debug, Default)]
struct IsoRun {
    /// `contextPos`.
    context_position: usize,
    /// `start`: the first openings entry.
    start: usize,
    /// `limit`: after the last openings entry.
    limit: usize,
    /// `level`.
    level: i8,
    /// `lastStrong`.
    last_strong: u8,
    /// `lastBase`.
    last_base: u8,
    /// `contextDir`.
    context_direction: u8,
}

/// `BracketData`.
#[derive(Debug)]
pub(super) struct BracketData {
    /// `openings`.
    openings: Vec<Opening>,
    /// `isoRuns`.
    iso_runs: Vec<IsoRun>,
    /// `isoRunLast`.
    iso_run_last: usize,
}

impl BracketData {
    /// `bracketInit`, with the first paragraph's level.
    pub(super) fn new(level: i8) -> Self {
        let direction = (level & 1).cast_unsigned();
        Self {
            openings: Vec::new(),
            iso_runs: vec![IsoRun {
                context_position: 0,
                start: 0,
                limit: 0,
                level,
                last_strong: direction,
                last_base: direction,
                context_direction: direction,
            }],
            iso_run_last: 0,
        }
    }

    /// The current isolate run.
    fn run(&mut self) -> &mut IsoRun {
        &mut self.iso_runs[self.iso_run_last]
    }

    /// `bracketProcessB`: a new paragraph at `level`.
    pub(super) fn process_paragraph(&mut self, level: i8) {
        self.iso_run_last = 0;
        let direction = (level & 1).cast_unsigned();
        let run = self.run();
        run.limit = 0;
        run.level = level;
        run.last_strong = direction;
        run.last_base = direction;
        run.context_direction = direction;
        run.context_position = 0;
    }

    /// `bracketProcessBoundary`: LRE, LRO, RLE, RLO or PDF took effect.
    pub(super) fn process_boundary(
        &mut self,
        dir_props: &[u8],
        last_cc_position: usize,
        context_level: i8,
        embedding_level: i8,
    ) {
        if flag(dir_props[last_cc_position]) & MASK_ISO != 0 {
            return;
        }
        let context = if no_override(embedding_level) > no_override(context_level) {
            embedding_level
        } else {
            context_level
        };
        let direction = (context & 1).cast_unsigned();
        let run = self.run();
        run.limit = run.start;
        run.level = embedding_level;
        run.last_strong = direction;
        run.last_base = direction;
        run.context_direction = direction;
        run.context_position = last_cc_position;
    }

    /// `bracketProcessLRI_RLI`: an isolate at `level` starts.
    pub(super) fn process_isolate(&mut self, level: i8) {
        let last_limit = {
            let run = self.run();
            run.last_base = ON;
            run.limit
        };
        self.iso_run_last += 1;
        if self.iso_runs.len() <= self.iso_run_last {
            self.iso_runs.push(IsoRun::default());
        }
        let direction = (level & 1).cast_unsigned();
        let run = self.run();
        run.start = last_limit;
        run.limit = last_limit;
        run.level = level;
        run.last_strong = direction;
        run.last_base = direction;
        run.context_direction = direction;
        run.context_position = 0;
    }

    /// `bracketProcessPDI`.
    pub(super) fn process_pop_isolate(&mut self) {
        self.iso_run_last -= 1;
        self.run().last_base = ON;
    }

    /// `bracketAddOpening`.
    fn add_opening(&mut self, matching: u16, position: usize) {
        let run = self.iso_runs[self.iso_run_last];
        let opening = Opening {
            position,
            matching: i64::from(matching),
            context_position: run.context_position,
            flags: 0,
            context_direction: run.context_direction,
        };
        if run.limit < self.openings.len() {
            self.openings[run.limit] = opening;
        } else {
            self.openings.push(opening);
        }
        self.run().limit += 1;
    }
}

impl Bidi<'_> {
    /// `fixN0c`: N0c pairs after a bracket resolved to the embedding
    /// direction take that direction too.
    fn fix_n0c(
        &mut self,
        brackets: &mut BracketData,
        opening_index: usize,
        new_position: usize,
        new_prop: u8,
    ) {
        let limit = brackets.iso_runs[brackets.iso_run_last].limit;
        for index in opening_index + 1..limit {
            let opening = brackets.openings[index];
            if opening.matching >= 0 {
                continue;
            }
            if new_position < opening.context_position {
                break;
            }
            if new_position >= opening.position {
                continue;
            }
            if new_prop == opening.context_direction {
                break;
            }
            let closing = usize::try_from(-opening.matching).unwrap_or(0);
            self.dir_props[opening.position] = new_prop;
            self.dir_props[closing] = new_prop;
            brackets.openings[index].matching = 0;
            self.fix_n0c(brackets, index, opening.position, new_prop);
            self.fix_n0c(brackets, index, closing, new_prop);
        }
    }

    /// `bracketProcessClosing`: the pair's direction (N0b, N0c), or ON
    /// (N0d) with the pair forgotten.
    fn bracket_process_closing(
        &mut self,
        brackets: &mut BracketData,
        open_index: usize,
        position: usize,
    ) -> u8 {
        let run = brackets.iso_runs[brackets.iso_run_last];
        let opening = brackets.openings[open_index];
        let direction = (run.level & 1).cast_unsigned();
        let mut stable = true;
        let new_prop;
        if (direction == 0 && opening.flags & FOUND_L > 0)
            || (direction == 1 && opening.flags & FOUND_R > 0)
        {
            new_prop = direction;
        } else if opening.flags & (FOUND_L | FOUND_R) != 0 {
            stable = open_index == run.start;
            new_prop = if direction == opening.context_direction {
                direction
            } else {
                opening.context_direction
            };
        } else {
            brackets.run().limit = open_index;
            return ON;
        }
        self.dir_props[opening.position] = new_prop;
        self.dir_props[position] = new_prop;
        self.fix_n0c(brackets, open_index, opening.position, new_prop);
        if stable {
            let start = run.start;
            let mut limit = open_index;
            while limit > start && brackets.openings[limit - 1].position == opening.position {
                limit -= 1;
            }
            brackets.run().limit = limit;
        } else {
            brackets.openings[open_index].matching = -i64::try_from(position).unwrap_or(0);
            let mut index = open_index;
            while index > run.start && brackets.openings[index - 1].position == opening.position {
                index -= 1;
                brackets.openings[index].matching = 0;
            }
            let limit = brackets.iso_runs[brackets.iso_run_last].limit;
            for later in open_index + 1..limit {
                if brackets.openings[later].position >= position {
                    break;
                }
                if brackets.openings[later].matching > 0 {
                    brackets.openings[later].matching = 0;
                }
            }
        }
        new_prop
    }

    /// The closing-bracket half of `bracketProcessChar` for an ON unit:
    /// `true` when it closed a pair (the rest of the method is skipped),
    /// else whether it may still open one.
    fn bracket_close(&mut self, brackets: &mut BracketData, position: usize) -> (bool, bool) {
        let unit = self.text[position];
        let run = brackets.iso_runs[brackets.iso_run_last];
        for open_index in (run.start..run.limit).rev() {
            if brackets.openings[open_index].matching != i64::from(unit) {
                continue;
            }
            let new_prop = self.bracket_process_closing(brackets, open_index, position);
            if new_prop == ON {
                return (false, false);
            }
            let run = brackets.run();
            run.last_base = ON;
            run.context_direction = new_prop;
            run.context_position = position;
            let level = self.levels[position];
            if level & LEVEL_OVERRIDE != 0 {
                let new_prop = (level & 1).cast_unsigned();
                run.last_strong = new_prop;
                let start = run.start;
                for index in start..open_index {
                    brackets.openings[index].flags |= 1 << new_prop;
                }
                self.levels[position] &= 0x7f;
            }
            self.levels[brackets.openings[open_index].position] &= 0x7f;
            return (true, false);
        }
        (false, true)
    }

    /// `bracketProcessChar`: brackets matched, the run's strong context
    /// tracked, and EN, AN and NSM prepared for N0 (W2, W7).
    pub(super) fn bracket_process_char(&mut self, brackets: &mut BracketData, position: usize) {
        let dir_prop = self.dir_props[position];
        if dir_prop == ON {
            let (closed, may_open) = self.bracket_close(brackets, position);
            if closed {
                return;
            }
            let unit = self.text[position];
            let (kind, matching) = if may_open {
                paired_bracket(u32::from(unit))
            } else {
                (0, 0)
            };
            let matching = matching as u16;
            if may_open && matching != unit && kind == OPEN {
                if matching == 0x232A {
                    brackets.add_opening(0x3009, position);
                } else if matching == 0x3009 {
                    brackets.add_opening(0x232A, position);
                }
                brackets.add_opening(matching, position);
            }
        }
        let new_prop = self.bracket_context(brackets, position, dir_prop);
        if new_prop <= R || new_prop == AL {
            let found = if new_prop == L { FOUND_L } else { FOUND_R };
            let run = brackets.iso_runs[brackets.iso_run_last];
            for index in run.start..run.limit {
                if position > brackets.openings[index].position {
                    brackets.openings[index].flags |= found;
                }
            }
        }
    }

    /// The second half of `bracketProcessChar`: the run's last strong and
    /// base classes and context, and the property the unit stands for.
    fn bracket_context(&mut self, brackets: &mut BracketData, position: usize, dir_prop: u8) -> u8 {
        let level = self.levels[position];
        let run = brackets.run();
        if level & LEVEL_OVERRIDE != 0 {
            let new_prop = (level & 1).cast_unsigned();
            if dir_prop != S && dir_prop != WS && dir_prop != ON {
                self.dir_props[position] = new_prop;
            }
            run.last_base = new_prop;
            run.last_strong = new_prop;
            run.context_direction = new_prop;
            run.context_position = position;
            return new_prop;
        }
        match dir_prop {
            L | R | AL => {
                let new_prop = if dir_prop == L { L } else { R };
                run.last_base = dir_prop;
                run.last_strong = dir_prop;
                run.context_direction = new_prop;
                run.context_position = position;
                new_prop
            }
            EN => {
                run.last_base = EN;
                run.context_position = position;
                if run.last_strong == L {
                    self.dir_props[position] = ENL;
                    run.context_direction = L;
                    L
                } else {
                    self.dir_props[position] = if run.last_strong == AL { AN } else { ENR };
                    run.context_direction = R;
                    R
                }
            }
            AN => {
                run.last_base = AN;
                run.context_direction = R;
                run.context_position = position;
                R
            }
            NSM => {
                let new_prop = run.last_base;
                if new_prop == ON {
                    self.dir_props[position] = new_prop;
                }
                new_prop
            }
            _ => {
                run.last_base = dir_prop;
                dir_prop
            }
        }
    }
}
