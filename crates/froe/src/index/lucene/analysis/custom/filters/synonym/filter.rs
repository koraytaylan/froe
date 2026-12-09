//! `SynonymFilter`: the FST-based synonym filter of Lucene 4.7.2.
//!
//! It looks ahead for the longest rule matching at the current position,
//! buffering the input tokens it reads (as captured states) and the
//! outputs it will emit in two rolling arrays of `1 + maxHorizontalContext`
//! positions, then replays them: at each position the original token
//! (unless a match consumed it without `keepOrig`), then the outputs that
//! start there, at increment 0.

use std::sync::Arc;

use super::super::super::error::AnalysisResult;
use super::super::super::jdk_character::{char_count, code_point_at, to_lower_case};
use super::super::super::stream::{Attributes, TokenStream, delegate_to_input_except_reset};
use super::map::{SynonymMap, WORD_SEPARATOR};

/// `SynonymFilter.TYPE_SYNONYM`.
const TYPE_SYNONYM: &str = "SYNONYM";

/// `SynonymFilter.PendingInput`.
#[derive(Debug)]
struct PendingInput {
    term: Vec<u16>,
    state: Option<Attributes>,
    keep_orig: bool,
    matched: bool,
    consumed: bool,
    start_offset: i32,
    end_offset: i32,
}

impl Default for PendingInput {
    fn default() -> Self {
        Self {
            term: Vec::new(),
            state: None,
            keep_orig: false,
            matched: false,
            consumed: true,
            start_offset: 0,
            end_offset: 0,
        }
    }
}

impl PendingInput {
    /// `reset()`.
    fn reset(&mut self) {
        self.state = None;
        self.consumed = true;
        self.keep_orig = false;
        self.matched = false;
    }
}

/// One buffered output word: its term, end offset (`-1` for the input's)
/// and position length.
#[derive(Debug)]
struct PendingOutput {
    term: Vec<u16>,
    end_offset: i32,
    position_length: i32,
}

/// `SynonymFilter.PendingOutputs`.
#[derive(Debug)]
struct PendingOutputs {
    outputs: Vec<PendingOutput>,
    upto: usize,
    position_increment: i32,
    last_end_offset: i32,
    last_position_length: i32,
}

impl Default for PendingOutputs {
    fn default() -> Self {
        Self {
            outputs: Vec::new(),
            upto: 0,
            position_increment: 1,
            last_end_offset: 0,
            last_position_length: 0,
        }
    }
}

impl PendingOutputs {
    /// `reset()`.
    fn reset(&mut self) {
        self.outputs.clear();
        self.upto = 0;
        self.position_increment = 1;
    }

    /// Whether an output is left to pull.
    fn has_next(&self) -> bool {
        self.upto < self.outputs.len()
    }

    /// `pullNext()`.
    fn pull_next(&mut self) -> Vec<u16> {
        let next = &self.outputs[self.upto];
        self.last_end_offset = next.end_offset;
        self.last_position_length = next.position_length;
        let term = next.term.clone();
        self.upto += 1;
        self.position_increment = 0;
        if self.upto == self.outputs.len() {
            self.reset();
        }
        term
    }
}

/// The longest match `parse()` found.
struct Match {
    state: usize,
    input_length: usize,
    end_offset: i32,
}

/// `SynonymFilter`.
pub(crate) struct SynonymFilter {
    input: Box<dyn TokenStream>,
    map: Arc<SynonymMap>,
    ignore_case: bool,
    input_skip_count: usize,
    future_inputs: Vec<PendingInput>,
    future_outputs: Vec<PendingOutputs>,
    next_write: usize,
    next_read: usize,
    finished: bool,
    last_start_offset: i32,
    last_end_offset: i32,
}

impl SynonymFilter {
    /// The Java constructor.
    pub(crate) fn new(
        input: Box<dyn TokenStream>,
        map: Arc<SynonymMap>,
        ignore_case: bool,
    ) -> Self {
        let roll_buffer_size = 1 + map.max_horizontal_context;
        Self {
            input,
            map,
            ignore_case,
            input_skip_count: 0,
            future_inputs: (0..roll_buffer_size)
                .map(|_| PendingInput::default())
                .collect(),
            future_outputs: (0..roll_buffer_size)
                .map(|_| PendingOutputs::default())
                .collect(),
            next_write: 0,
            next_read: 0,
            finished: false,
            last_start_offset: 0,
            last_end_offset: 0,
        }
    }

    /// `rollIncr`.
    fn roll(&self, count: usize) -> usize {
        let next = count + 1;
        if next == self.future_inputs.len() {
            0
        } else {
            next
        }
    }

    /// `capture()`: the live token into the input buffer.
    fn capture(&mut self, attributes: &Attributes) {
        let input = &mut self.future_inputs[self.next_write];
        input.state = Some(attributes.clone());
        input.consumed = false;
        input.term.clone_from(&attributes.term);
        self.next_write = self.roll(self.next_write);
    }

    /// The next token `parse()` looks at: buffered, or read (and, unless it
    /// is the first, captured). `None` once the input is done.
    fn next_parse_token(
        &mut self,
        current: usize,
        attributes: &mut Attributes,
    ) -> AnalysisResult<Option<(Vec<u16>, i32)>> {
        if current != self.next_write {
            let input = &self.future_inputs[current];
            return Ok(Some((input.term.clone(), input.end_offset)));
        }
        if self.finished {
            return Ok(None);
        }
        if !self.input.increment_token(attributes)? {
            self.finished = true;
            return Ok(None);
        }
        let input = &mut self.future_inputs[self.next_write];
        input.start_offset = attributes.start_offset;
        input.end_offset = attributes.end_offset;
        self.last_start_offset = attributes.start_offset;
        self.last_end_offset = attributes.end_offset;
        if self.next_read == self.next_write {
            input.consumed = false;
        } else {
            self.capture(attributes);
        }
        Ok(Some((attributes.term.to_vec(), attributes.end_offset)))
    }

    /// Walks one token's code points from `state`.
    fn walk(&self, mut state: usize, term: &[u16]) -> Option<usize> {
        let mut at = 0;
        while at < term.len() {
            let point = code_point_at(term, at, term.len());
            let label = if self.ignore_case {
                to_lower_case(point)
            } else {
                point
            };
            state = self.map.step(state, label)?;
            at += char_count(point);
        }
        Some(state)
    }

    /// `parse()`: the longest match at `nextRead`, buffering what it reads.
    fn parse(&mut self, attributes: &mut Attributes) -> AnalysisResult<()> {
        let mut current = self.next_read;
        let mut found: Option<Match> = None;
        let mut state = SynonymMap::ROOT;
        let mut token_count = 0;
        while let Some((term, end_offset)) = self.next_parse_token(current, attributes)? {
            token_count += 1;
            let Some(next) = self.walk(state, &term) else {
                break;
            };
            state = next;
            if self.map.output(state).is_some() {
                found = Some(Match {
                    state,
                    input_length: token_count,
                    end_offset,
                });
            }
            let Some(next) = self.map.step(state, u32::from(WORD_SEPARATOR)) else {
                break;
            };
            state = next;
            if self.next_read == self.next_write {
                self.capture(attributes);
            }
            current = self.roll(current);
        }
        if self.next_read == self.next_write && !self.finished {
            self.next_write = self.roll(self.next_write);
        }
        if let Some(found) = found {
            self.input_skip_count = found.input_length;
            self.add_output(&found);
        } else if self.next_read != self.next_write {
            self.input_skip_count = 1;
        }
        Ok(())
    }

    /// `addOutput`: each output's words into the positions from `nextRead`
    /// on, and the matched inputs marked.
    fn add_output(&mut self, found: &Match) {
        let map = Arc::clone(&self.map);
        let Some(output) = map.output(found.state) else {
            return;
        };
        for &ordinal in &output.ordinals {
            let word = &map.words[ordinal];
            let pieces: Vec<&[u16]> = word.split(|&unit| unit == WORD_SEPARATOR).collect();
            let single = pieces.len() == 1;
            let mut output_upto = self.next_read;
            for piece in pieces {
                let (end_offset, position_length) = if single {
                    let length = if output.keep_orig {
                        found.input_length
                    } else {
                        1
                    };
                    (found.end_offset, i32::try_from(length).unwrap_or(i32::MAX))
                } else {
                    (-1, 1)
                };
                self.future_outputs[output_upto]
                    .outputs
                    .push(PendingOutput {
                        term: piece.to_vec(),
                        end_offset,
                        position_length,
                    });
                output_upto = self.roll(output_upto);
            }
        }
        let mut upto = self.next_read;
        for _ in 0..found.input_length {
            let input = &mut self.future_inputs[upto];
            input.keep_orig |= output.keep_orig;
            input.matched = true;
            upto = self.roll(upto);
        }
    }

    /// One step of the replay at `nextRead`: `Some(true)` for a token,
    /// `None` to move on.
    fn replay(&mut self, attributes: &mut Attributes) -> AnalysisResult<Option<bool>> {
        let read = self.next_read;
        let input = &mut self.future_inputs[read];
        let outputs = &mut self.future_outputs[read];
        if !input.consumed && (input.keep_orig || !input.matched) {
            if let Some(state) = &input.state {
                attributes.restore(state.clone());
            }
            input.reset();
            if outputs.has_next() {
                outputs.position_increment = 0;
            } else {
                self.advance();
            }
            return Ok(Some(true));
        }
        if outputs.has_next() {
            input.reset();
            let position_increment = outputs.position_increment;
            let term = outputs.pull_next();
            attributes.clear();
            *attributes.term = term;
            attributes.set_type(TYPE_SYNONYM);
            let end_offset = if outputs.last_end_offset == -1 {
                input.end_offset
            } else {
                outputs.last_end_offset
            };
            attributes.set_offset(input.start_offset, end_offset)?;
            attributes.set_position_increment(position_increment)?;
            attributes.set_position_length(outputs.last_position_length)?;
            if outputs.outputs.is_empty() {
                self.advance();
            }
            return Ok(Some(true));
        }
        input.reset();
        self.advance();
        Ok(None)
    }

    /// Past the position at `nextRead`.
    fn advance(&mut self) {
        self.next_read = self.roll(self.next_read);
        self.input_skip_count -= 1;
    }

    /// The outputs left past the last input, once the input is done.
    fn trailing_output(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        let read = self.next_read;
        let outputs = &mut self.future_outputs[read];
        if !outputs.has_next() {
            return Ok(false);
        }
        let position_increment = outputs.position_increment;
        let term = outputs.pull_next();
        let drained = outputs.outputs.is_empty();
        self.future_inputs[read].reset();
        if drained {
            self.next_read = self.roll(read);
            self.next_write = self.next_read;
        }
        attributes.clear();
        attributes.set_offset(self.last_start_offset, self.last_end_offset)?;
        *attributes.term = term;
        attributes.set_type(TYPE_SYNONYM);
        attributes.set_position_increment(position_increment)?;
        Ok(true)
    }
}

impl TokenStream for SynonymFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        loop {
            while self.input_skip_count != 0 {
                if let Some(emitted) = self.replay(attributes)? {
                    return Ok(emitted);
                }
            }
            if self.finished && self.next_read == self.next_write {
                return self.trailing_output(attributes);
            }
            self.parse(attributes)?;
        }
    }

    /// `reset()`.
    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset()?;
        self.finished = false;
        self.input_skip_count = 0;
        self.next_read = 0;
        self.next_write = 0;
        for input in &mut self.future_inputs {
            input.reset();
        }
        for outputs in &mut self.future_outputs {
            outputs.reset();
        }
        Ok(())
    }

    delegate_to_input_except_reset!();
}
