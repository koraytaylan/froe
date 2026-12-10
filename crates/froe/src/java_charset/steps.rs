//! The decode loop over a charset's step tables ([`super::trie`]): from
//! the current state's first row, follow the input's bytes until a cell
//! completes the step, then map, report, or shift.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use super::CoderResult;
use super::decoder::DecodeLoop;
use super::trie::{Cell, Trie};

/// A family's states: which step table applies, and what a step leaves.
pub(super) trait States {
    /// The probe's name of the current state.
    fn state(&self) -> &'static str;

    /// After a step (its bytes, as far as the decoder read them) that
    /// mapped, shifted, or was malformed or unmappable: the state it
    /// leaves.
    fn stepped(&mut self, step: &[u8], cell: Cell);

    /// Back to the initial state.
    fn reset(&mut self);
}

/// A stateless charset: one table, no shifts.
pub(super) struct Stateless;

impl States for Stateless {
    fn state(&self) -> &'static str {
        "initial"
    }

    fn stepped(&mut self, step: &[u8], cell: Cell) {
        assert!(
            !matches!(cell, Cell::Shift { .. }),
            "a stateless charset has no shift {step:02x?}"
        );
    }

    fn reset(&mut self) {}
}

/// A decoder that walks step tables.
pub(super) struct Steps<S> {
    trie: &'static Trie,
    states: S,
    /// The last state looked up, and its first row.
    root: (&'static str, u32),
}

impl<S: States> Steps<S> {
    pub(super) fn new(trie: &'static Trie, states: S) -> Self {
        let state = states.state();
        Self {
            trie,
            root: (state, trie.root(state)),
            states,
        }
    }
}

/// GB18030's linear index of a four-byte form.
fn linear_index(step: &[u8]) -> u32 {
    let [b1, b2, b3, b4] = [step[0], step[1], step[2], step[3]].map(u32::from);
    (((b1 - 0x81) * 10 + (b2 - 0x30)) * 126 + (b3 - 0x81)) * 10 + (b4 - 0x30)
}

impl<S: States> DecodeLoop for Steps<S> {
    fn decode(
        &mut self,
        input: &[u8],
        read: &mut usize,
        output: &mut [u16],
        written: &mut usize,
    ) -> CoderResult {
        loop {
            let start = *read;
            if start == input.len() {
                return CoderResult::Underflow;
            }
            let full = *written == output.len();
            let state = self.states.state();
            if !std::ptr::eq(state, self.root.0) {
                self.root = (state, self.trie.root(state));
            }
            let mut row = self.root.1;
            let mut waits_full_first = false;
            let mut length = 0;
            let cell = loop {
                let Some(&byte) = input.get(start + length) else {
                    // An incomplete step: wait, unless the output is full
                    // and this decoder looks at room first.
                    return if waits_full_first && full {
                        CoderResult::Overflow
                    } else {
                        CoderResult::Underflow
                    };
                };
                length += 1;
                match self.trie.row(row)[usize::from(byte)] {
                    Cell::Need {
                        row: next,
                        full_first,
                    } => {
                        row = next;
                        waits_full_first = full_first;
                    }
                    Cell::Linear => break self.trie.linear(linear_index(&input[start..start + 4])),
                    cell => break cell,
                }
            };
            let step = &input[start..start + length];
            match cell {
                Cell::Map { units, count } => {
                    let count = usize::from(count);
                    if output.len() - *written < count {
                        return CoderResult::Overflow;
                    }
                    output[*written..*written + count].copy_from_slice(&units[..count]);
                    *written += count;
                    *read = start + length;
                    self.states.stepped(step, cell);
                }
                Cell::Error {
                    malformed,
                    length,
                    full_first,
                } => {
                    if full_first && full {
                        return CoderResult::Overflow;
                    }
                    self.states.stepped(step, cell);
                    let length = usize::from(length);
                    return if malformed {
                        CoderResult::Malformed(length)
                    } else {
                        CoderResult::Unmappable(length)
                    };
                }
                Cell::Shift { full_first } => {
                    if full_first && full {
                        return CoderResult::Overflow;
                    }
                    *read = start + length;
                    self.states.stepped(step, cell);
                }
                Cell::Need { .. } | Cell::Linear => unreachable!("a completed step"),
            }
        }
    }

    fn reset(&mut self) {
        self.states.reset();
    }
}
