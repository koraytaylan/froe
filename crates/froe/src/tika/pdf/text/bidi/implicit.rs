//! `BidiBase.resolveImplicitLevels` and `processPropertySeq` (W1–W7,
//! N1–N2, I1–I2) over ICU's state tables for the default reordering mode.

use super::{B, Bidi, Isolate, LRI, MASK_BN_EXPLICIT, NSM, PDI, RLI, flag};

/// `groupProp`: each class's column in [`PROPERTIES`].
const GROUP: [u8; 25] = [
    0, 1, 2, 7, 8, 3, 9, 6, 5, 4, 4, 10, 10, 12, 10, 10, 10, 11, 10, 4, 4, 4, 4, 13, 14,
];

/// `_ON`, the reduced property of a neutral sequence.
const REDUCED_ON: u8 = 4;
/// `IMPTABPROPS_RES`.
const PROPERTIES_RESULT: usize = 15;
/// `IMPTABLEVELS_RES`.
const LEVELS_RESULT: usize = 7;

/// `impTabProps`: bits 0–4 the next state, 5–7 the action; the last column
/// is the reduced property of the sequence.
#[rustfmt::skip]
const PROPERTIES: [[u8; 16]; 24] = [
    [1, 2, 4, 5, 7, 15, 17, 7, 9, 7, 0, 7, 3, 18, 21, 4],
    [1, 32 + 2, 32 + 4, 32 + 5, 32 + 7, 32 + 15, 32 + 17, 32 + 7, 32 + 9, 32 + 7, 1, 1, 32 + 3, 32 + 18, 32 + 21, 0],
    [32 + 1, 2, 32 + 4, 32 + 5, 32 + 7, 32 + 15, 32 + 17, 32 + 7, 32 + 9, 32 + 7, 2, 2, 32 + 3, 32 + 18, 32 + 21, 1],
    [32 + 1, 32 + 2, 32 + 6, 32 + 6, 32 + 8, 32 + 16, 32 + 17, 32 + 8, 32 + 8, 32 + 8, 3, 3, 3, 32 + 18, 32 + 21, 1],
    [32 + 1, 32 + 2, 4, 32 + 5, 32 + 7, 32 + 15, 32 + 17, 64 + 10, 11, 64 + 10, 4, 4, 32 + 3, 18, 21, 2],
    [32 + 1, 32 + 2, 32 + 4, 5, 32 + 7, 32 + 15, 32 + 17, 32 + 7, 32 + 9, 64 + 12, 5, 5, 32 + 3, 32 + 18, 32 + 21, 3],
    [32 + 1, 32 + 2, 6, 6, 32 + 8, 32 + 16, 32 + 17, 32 + 8, 32 + 8, 64 + 13, 6, 6, 32 + 3, 18, 21, 3],
    [32 + 1, 32 + 2, 32 + 4, 32 + 5, 7, 32 + 15, 32 + 17, 7, 64 + 14, 7, 7, 7, 32 + 3, 32 + 18, 32 + 21, 4],
    [32 + 1, 32 + 2, 32 + 6, 32 + 6, 8, 32 + 16, 32 + 17, 8, 8, 8, 8, 8, 32 + 3, 32 + 18, 32 + 21, 4],
    [32 + 1, 32 + 2, 4, 32 + 5, 7, 32 + 15, 32 + 17, 7, 9, 7, 9, 9, 32 + 3, 18, 21, 4],
    [96 + 1, 96 + 2, 4, 96 + 5, 128 + 7, 96 + 15, 96 + 17, 128 + 7, 128 + 14, 128 + 7, 10, 128 + 7, 96 + 3, 18, 21, 2],
    [32 + 1, 32 + 2, 4, 32 + 5, 32 + 7, 32 + 15, 32 + 17, 32 + 7, 11, 32 + 7, 11, 11, 32 + 3, 18, 21, 2],
    [96 + 1, 96 + 2, 96 + 4, 5, 128 + 7, 96 + 15, 96 + 17, 128 + 7, 128 + 14, 128 + 7, 12, 128 + 7, 96 + 3, 96 + 18, 96 + 21, 3],
    [96 + 1, 96 + 2, 6, 6, 128 + 8, 96 + 16, 96 + 17, 128 + 8, 128 + 8, 128 + 8, 13, 128 + 8, 96 + 3, 18, 21, 3],
    [32 + 1, 32 + 2, 128 + 4, 32 + 5, 7, 32 + 15, 32 + 17, 7, 14, 7, 14, 14, 32 + 3, 128 + 18, 128 + 21, 4],
    [32 + 1, 32 + 2, 32 + 4, 32 + 5, 32 + 7, 15, 32 + 17, 32 + 7, 32 + 9, 32 + 7, 15, 32 + 7, 32 + 3, 32 + 18, 32 + 21, 5],
    [32 + 1, 32 + 2, 32 + 6, 32 + 6, 32 + 8, 16, 32 + 17, 32 + 8, 32 + 8, 32 + 8, 16, 32 + 8, 32 + 3, 32 + 18, 32 + 21, 5],
    [32 + 1, 32 + 2, 32 + 4, 32 + 5, 32 + 7, 32 + 15, 17, 32 + 7, 32 + 9, 32 + 7, 17, 32 + 7, 32 + 3, 32 + 18, 32 + 21, 6],
    [32 + 1, 32 + 2, 18, 32 + 5, 32 + 7, 32 + 15, 32 + 17, 64 + 19, 20, 64 + 19, 18, 18, 32 + 3, 18, 21, 0],
    [96 + 1, 96 + 2, 18, 96 + 5, 128 + 7, 96 + 15, 96 + 17, 128 + 7, 128 + 14, 128 + 7, 19, 128 + 7, 96 + 3, 18, 21, 0],
    [32 + 1, 32 + 2, 18, 32 + 5, 32 + 7, 32 + 15, 32 + 17, 32 + 7, 20, 32 + 7, 20, 20, 32 + 3, 18, 21, 0],
    [32 + 1, 32 + 2, 21, 32 + 5, 32 + 7, 32 + 15, 32 + 17, 64 + 22, 23, 64 + 22, 21, 21, 32 + 3, 18, 21, 3],
    [96 + 1, 96 + 2, 21, 96 + 5, 128 + 7, 96 + 15, 96 + 17, 128 + 7, 128 + 14, 128 + 7, 22, 128 + 7, 96 + 3, 18, 21, 3],
    [32 + 1, 32 + 2, 21, 32 + 5, 32 + 7, 32 + 15, 32 + 17, 32 + 7, 23, 32 + 7, 23, 23, 32 + 3, 18, 21, 3],
];

/// `impTabL_DEFAULT` (even runs) and `impTabR_DEFAULT` (odd runs): bits
/// 0–3 the next state, 4–7 the action (`impAct0` maps them to
/// themselves); the last column is the level increment.
#[rustfmt::skip]
const LEVELS: [[[u8; 8]; 6]; 2] = [
    [
        [0, 1, 0, 2, 0, 0, 0, 0],
        [0, 1, 3, 3, 0x14, 0x14, 0, 1],
        [0, 1, 0, 2, 0x15, 0x15, 0, 2],
        [0, 1, 3, 3, 0x14, 0x14, 0, 2],
        [0, 0x21, 0x33, 0x33, 4, 4, 0, 0],
        [0, 0x21, 0, 0x32, 5, 5, 0, 0],
    ],
    [
        [1, 0, 2, 2, 0, 0, 0, 0],
        [1, 0, 1, 3, 0x14, 0x14, 0, 1],
        [1, 0, 2, 2, 0, 0, 0, 1],
        [1, 0, 1, 3, 5, 5, 0, 1],
        [0x21, 0, 0x21, 3, 4, 4, 0, 0],
        [1, 0, 1, 3, 5, 5, 0, 0],
    ],
];

/// `LevState`.
struct LevelState {
    /// `impTab`: [`LEVELS`] for the run's direction.
    table: &'static [[u8; 8]; 6],
    /// `startON`.
    start_on: i32,
    /// `runStart`.
    run_start: usize,
    /// `state`.
    state: usize,
    /// `runLevel`.
    run_level: i8,
}

/// `start_on` as an index (it is set whenever an action reads it).
fn index_of(position: i32) -> usize {
    usize::try_from(position).unwrap_or(0)
}

impl Bidi<'_> {
    /// `setLevelsOutsideIsolates`.
    fn set_levels_outside_isolates(&mut self, start: usize, limit: usize, level: i8) {
        let mut depth = 0;
        for index in start..limit {
            let dir_prop = self.dir_props[index];
            if dir_prop == PDI {
                depth -= 1;
            }
            if depth == 0 {
                self.levels[index] = level;
            }
            if dir_prop == LRI || dir_prop == RLI {
                depth += 1;
            }
        }
    }

    /// `processPropertySeq`: a sequence of one reduced property through the
    /// levels table.
    fn process_property_sequence(
        &mut self,
        state: &mut LevelState,
        property: u8,
        start: usize,
        limit: usize,
    ) {
        let start0 = start;
        let mut start = start;
        let cell = state.table[state.state][usize::from(property)];
        state.state = usize::from(cell & 0x0f);
        let add_level = state.table[state.state][LEVELS_RESULT];
        match cell >> 4 {
            1 => state.start_on = i32::try_from(start0).unwrap_or(i32::MAX),
            2 => start = index_of(state.start_on),
            3 => {
                let level = state.run_level + 1;
                self.set_levels_outside_isolates(index_of(state.start_on), start0, level);
            }
            4 => {
                let level = state.run_level + 2;
                self.set_levels_outside_isolates(index_of(state.start_on), start0, level);
            }
            _ => {}
        }
        if add_level != 0 || start < start0 {
            let level = state.run_level + add_level.cast_signed();
            if start >= state.run_start {
                self.levels[start..limit].fill(level);
            } else {
                self.set_levels_outside_isolates(start, limit, level);
            }
        }
    }

    /// The last unit of `start..limit` that is not `BN` or an embedding
    /// code (`start` at the least).
    fn last_real(&self, start: usize, limit: usize) -> usize {
        let mut index = limit - 1;
        while index > start && flag(self.dir_props[index]) & MASK_BN_EXPLICIT != 0 {
            index -= 1;
        }
        index
    }

    /// `resolveImplicitLevels(start, limit, sor, eor)`: the weak, neutral
    /// and implicit rules over one isolating run sequence part.
    pub(super) fn resolve_implicit_levels(&mut self, start: usize, limit: usize, sor: u8, eor: u8) {
        let run_level = self.levels[start];
        let mut state = LevelState {
            table: &LEVELS[usize::from((run_level & 1).cast_unsigned())],
            start_on: -1,
            run_start: start,
            state: 0,
            run_level,
        };
        let mut start1 = start;
        let mut state_implicit;
        if self.dir_props[start] == PDI {
            let saved = self.isolates[index_of(self.isolate_count)];
            state.start_on = saved.start_on;
            start1 = saved.start1;
            state_implicit = saved.state_implicit;
            state.state = saved.state;
            self.isolate_count -= 1;
        } else {
            state_implicit = if self.dir_props[start] == NSM {
                1 + usize::from(sor)
            } else {
                0
            };
            self.process_property_sequence(&mut state, sor, start, start);
        }
        let mut start2 = start;
        for index in start..=limit {
            let group = if index >= limit {
                let last = self.dir_props[self.last_real(start, limit)];
                if last == LRI || last == RLI {
                    break;
                }
                eor
            } else {
                let property = self.dir_props[index];
                if property == B {
                    self.isolate_count = -1;
                }
                GROUP[usize::from(property)]
            };
            let old_state = state_implicit;
            let cell = PROPERTIES[old_state][usize::from(group)];
            state_implicit = usize::from(cell & 0x1f);
            let mut action = cell >> 5;
            if index == limit && action == 0 {
                action = 1;
            }
            let result = PROPERTIES[old_state][PROPERTIES_RESULT];
            match action {
                1 => {
                    self.process_property_sequence(&mut state, result, start1, index);
                    start1 = index;
                }
                2 => start2 = index,
                3 => {
                    self.process_property_sequence(&mut state, result, start1, start2);
                    self.process_property_sequence(&mut state, REDUCED_ON, start2, index);
                    start1 = index;
                }
                4 => {
                    self.process_property_sequence(&mut state, result, start1, start2);
                    start1 = start2;
                    start2 = index;
                }
                _ => {}
            }
        }
        let last = self.dir_props[self.last_real(start, limit)];
        if (last == LRI || last == RLI) && limit < self.length() {
            self.isolate_count += 1;
            let saved = Isolate {
                start_on: state.start_on,
                start1,
                state_implicit,
                state: state.state,
            };
            let slot = index_of(self.isolate_count);
            if slot < self.isolates.len() {
                self.isolates[slot] = saved;
            } else {
                self.isolates.push(saved);
            }
        } else {
            self.process_property_sequence(&mut state, eor, limit, limit);
        }
    }
}
