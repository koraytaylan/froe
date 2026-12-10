//! `x-ISCII91` (spec §2.3.14): a decoder that takes every byte as one
//! step but holds characters back and combines them with what follows.
//!
//! Its behaviour is the state machine the `machine x-ISCII91` run of
//! `MultiByteProbe.java` explored (`data/iscii.tsv`): from each state,
//! what feeding one byte writes, consumes and reports — with ample output
//! room, room for one unit, and none — and which state it leaves; and
//! what a flush writes. States are told apart by that behaviour; the
//! `iscii` and `fuzz` vectors check the machine on longer inputs.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use std::sync::LazyLock;

use super::CoderResult;
use super::decoder::DecodeLoop;

const MACHINE: &str = include_str!("data/iscii.tsv");

/// What feeding one byte does: units written, whether the byte was
/// consumed, and the result.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Behaviour {
    units: Vec<u16>,
    consumed: bool,
    result: CoderResult,
}

/// One byte from one state: with ample room, room for one unit, none; and
/// the state after.
#[derive(Clone, Debug)]
struct Step {
    by_room: [Behaviour; 3],
    next: usize,
}

struct State {
    flush: Vec<u16>,
    steps: Vec<Step>,
}

static STATES: LazyLock<Vec<State>> = LazyLock::new(|| {
    let mut states = Vec::new();
    for line in MACHINE.lines() {
        let mut fields = line.split('\t');
        let (Some(id), Some(_), Some(result)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let Some(number) = id.strip_prefix("machine/x-ISCII91/") else {
            continue;
        };
        assert_eq!(number.parse::<usize>().ok(), Some(states.len()), "{id}");
        let mut tokens = result.split(' ');
        let flush = tokens
            .next()
            .and_then(|token| token.strip_prefix("flush:"))
            .unwrap_or_else(|| panic!("{id}: no flush"));
        let mut steps = Vec::with_capacity(256);
        for token in tokens {
            let (cell, count) = match token.rsplit_once('*') {
                Some((cell, count)) => (cell, count.parse().expect("a run length")),
                None => (token, 1),
            };
            let step = parse_step(cell);
            steps.extend(std::iter::repeat_n(step, count));
        }
        assert_eq!(steps.len(), 256, "{id}");
        states.push(State {
            flush: units(flush),
            steps,
        });
    }
    states
});

fn units(hex: &str) -> Vec<u16> {
    (0..hex.len())
        .step_by(4)
        .map(|at| u16::from_str_radix(&hex[at..at + 4], 16).expect("hex units"))
        .collect()
}

fn parse_step(cell: &str) -> Step {
    let (behaviours, next) = cell.split_once('>').expect("a next state");
    let mut by_room = behaviours.split(';').map(|behaviour| {
        let mut parts = behaviour.split(',');
        let (Some(written), Some(consumed), Some(result)) =
            (parts.next(), parts.next(), parts.next())
        else {
            panic!("behaviour {behaviour}");
        };
        let result = match result {
            "U" => CoderResult::Underflow,
            "O" => CoderResult::Overflow,
            error => {
                let length = error[1..].parse().expect("an error length");
                if error.starts_with('m') {
                    CoderResult::Malformed(length)
                } else {
                    CoderResult::Unmappable(length)
                }
            }
        };
        Behaviour {
            units: units(written),
            consumed: consumed == "1",
            result,
        }
    });
    let mut next_behaviour = || by_room.next().expect("three behaviours");
    let by_room = [next_behaviour(), next_behaviour(), next_behaviour()];
    Step {
        by_room,
        next: next.parse().expect("a state number"),
    }
}

/// The decoder: its state in the machine.
#[derive(Default)]
pub(super) struct Iscii {
    state: usize,
}

impl DecodeLoop for Iscii {
    fn decode(
        &mut self,
        input: &[u8],
        read: &mut usize,
        output: &mut [u16],
        written: &mut usize,
    ) -> CoderResult {
        let states = &*STATES;
        while let Some(&byte) = input.get(*read) {
            let step = &states[self.state].steps[usize::from(byte)];
            let room = output.len() - *written;
            let behaviour = &step.by_room[match room {
                0 => 2,
                1 => 1,
                _ => 0,
            }];
            let count = behaviour.units.len();
            output[*written..*written + count].copy_from_slice(&behaviour.units);
            *written += count;
            if behaviour.consumed {
                *read += 1;
            }
            match behaviour.result {
                CoderResult::Underflow => self.state = step.next,
                CoderResult::Overflow => {
                    if behaviour.consumed {
                        self.state = step.next;
                    }
                    return CoderResult::Overflow;
                }
                error => {
                    self.state = step.next;
                    return error;
                }
            }
        }
        CoderResult::Underflow
    }

    fn reset(&mut self) {
        self.state = 0;
    }

    fn flush(&mut self, output: &mut [u16], written: &mut usize) -> CoderResult {
        let held = &STATES[self.state].flush;
        if output.len() - *written < held.len() {
            return CoderResult::Overflow;
        }
        output[*written..*written + held.len()].copy_from_slice(held);
        *written += held.len();
        self.state = 0;
        CoderResult::Underflow
    }
}
