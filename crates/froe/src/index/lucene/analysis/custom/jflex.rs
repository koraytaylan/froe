//! The runtime of the `JFlex` 1.5 scanners Lucene 4.7.2 generated, driven by
//! their own tables.
//!
//! Lucene's `StandardTokenizer`, `ClassicTokenizer`,
//! `UAX29URLEmailTokenizer` and `WikipediaTokenizer` (one scanner per
//! grammar version) and `HTMLStripCharFilter` are `JFlex` scanners: a DFA in
//! packed tables, and a `getNextToken()` loop that walks it with the
//! longest-match rule over a growing buffer. Everything observable — which
//! text matched, `yychar`, how much is read from the input per call and
//! when — follows from the tables and that loop, so the port keeps both
//! as they are: `data/jflex/*.bin` holds each scanner's packed tables,
//! extracted from the generated `.java` sources by `jflex_tables.py` in
//! the test fixture directory, and [`Scanner`] is the generated loop with
//! the actions left to the caller.

use std::sync::OnceLock;

use super::error::{AnalysisResult, JavaException};
use super::reader::CharStream;
use super::stream::TokenizerInput;

/// One generated scanner class, whose tables the port carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Grammar {
    /// `ClassicTokenizerImpl`.
    Classic,
    /// `StandardTokenizerImpl31`.
    Standard31,
    /// `StandardTokenizerImpl34`.
    Standard34,
    /// `StandardTokenizerImpl40`.
    Standard40,
    /// `StandardTokenizerImpl` (4.7).
    Standard,
    /// `UAX29URLEmailTokenizerImpl31`.
    UrlEmail31,
    /// `UAX29URLEmailTokenizerImpl34`.
    UrlEmail34,
    /// `UAX29URLEmailTokenizerImpl36`.
    UrlEmail36,
    /// `UAX29URLEmailTokenizerImpl40`.
    UrlEmail40,
    /// `UAX29URLEmailTokenizerImpl` (4.7).
    UrlEmail,
    /// `WikipediaTokenizerImpl`.
    Wikipedia,
    /// `HTMLStripCharFilter`.
    HtmlStrip,
}

/// The packed tables, in [`Grammar`] order.
static PACKED: [&[u8]; 12] = [
    include_bytes!("data/jflex/classic.bin"),
    include_bytes!("data/jflex/standard31.bin"),
    include_bytes!("data/jflex/standard34.bin"),
    include_bytes!("data/jflex/standard40.bin"),
    include_bytes!("data/jflex/standard.bin"),
    include_bytes!("data/jflex/uax29_31.bin"),
    include_bytes!("data/jflex/uax29_34.bin"),
    include_bytes!("data/jflex/uax29_36.bin"),
    include_bytes!("data/jflex/uax29_40.bin"),
    include_bytes!("data/jflex/uax29.bin"),
    include_bytes!("data/jflex/wikipedia.bin"),
    include_bytes!("data/jflex/html_strip.bin"),
];

/// The unpacked tables, built on first use.
static UNPACKED: [OnceLock<Tables>; 12] = [const { OnceLock::new() }; 12];

impl Grammar {
    /// The scanner's tables, unpacked as its static initializer does.
    pub(crate) fn tables(self) -> &'static Tables {
        let index = self as usize;
        UNPACKED[index].get_or_init(|| Tables::decode(PACKED[index]))
    }
}

/// A generated scanner's static tables.
pub(crate) struct Tables {
    /// `ZZ_BUFFERSIZE`.
    buffer_size: usize,
    /// `ZZ_LEXSTATE`.
    lexical_states: Vec<i32>,
    /// `ZZ_CMAP`, over every UTF-16 unit.
    character_map: Vec<u16>,
    /// `ZZ_ACTION`.
    actions: Vec<i32>,
    /// `ZZ_ROWMAP`.
    row_map: Vec<i32>,
    /// `ZZ_TRANS`, with `-1` for no transition.
    transitions: Vec<i32>,
    /// `ZZ_ATTRIBUTE`.
    attributes: Vec<i32>,
}

/// A little-endian reader over a table file.
struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn u32(&mut self) -> usize {
        let value = u32::from_le_bytes([
            self.bytes[self.at],
            self.bytes[self.at + 1],
            self.bytes[self.at + 2],
            self.bytes[self.at + 3],
        ]);
        self.at += 4;
        value as usize
    }

    fn u16(&mut self) -> u16 {
        let value = u16::from_le_bytes([self.bytes[self.at], self.bytes[self.at + 1]]);
        self.at += 2;
        value
    }

    /// A section: its declared size and its packed UTF-16 units.
    fn section(&mut self) -> (usize, Vec<u16>) {
        let declared = self.u32();
        let length = self.u32();
        let units = (0..length).map(|_| self.u16()).collect();
        (declared, units)
    }
}

/// `zzUnpackAction` / `zzUnpackAttribute`, and `zzUnpackTrans` with its
/// `value--`: run-length pairs of (count, value).
fn unpack_runs(packed: &[u16], size: usize, offset: i32) -> Vec<i32> {
    let mut result = Vec::with_capacity(size);
    for pair in packed.as_chunks::<2>().0 {
        let value = i32::from(pair[1]) + offset;
        result.extend(std::iter::repeat_n(value, usize::from(pair[0]).max(1)));
    }
    assert_eq!(
        result.len(),
        size,
        "a JFlex table unpacks to its declared size"
    );
    result
}

impl Tables {
    /// Unpacks a table file `jflex_tables.py` wrote.
    fn decode(bytes: &[u8]) -> Self {
        assert_eq!(&bytes[..4], b"JFLX", "a JFlex table file");
        let mut cursor = Cursor { bytes, at: 4 };
        let buffer_size = cursor.u32();
        let states = cursor.u32();
        let lexical_states = (0..states).map(|_| cursor.u32() as i32).collect();
        let (bound, packed_map) = cursor.section();
        let mut character_map = Vec::with_capacity(0x10000);
        for pair in packed_map[..bound].as_chunks::<2>().0 {
            character_map.extend(std::iter::repeat_n(pair[1], usize::from(pair[0]).max(1)));
        }
        character_map.resize(0x10000, 0);
        let (size, packed) = cursor.section();
        let actions = unpack_runs(&packed, size, 0);
        let (size, packed) = cursor.section();
        let row_map: Vec<i32> = packed
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| (i32::from(pair[0]) << 16) | i32::from(pair[1]))
            .collect();
        assert_eq!(
            row_map.len(),
            size,
            "a JFlex row map unpacks to its declared size"
        );
        let (size, packed) = cursor.section();
        let transitions = unpack_runs(&packed, size, -1);
        let (size, packed) = cursor.section();
        let attributes = unpack_runs(&packed, size, 0);
        Self {
            buffer_size,
            lexical_states,
            character_map,
            actions,
            row_map,
            transitions,
            attributes,
        }
    }
}

/// `zzReader`: what a scanner reads from.
pub(crate) trait ScannerInput {
    /// `read(buffer, offset, length)`; `None` is `-1`.
    fn read(&mut self, buffer: &mut [u16]) -> AnalysisResult<Option<usize>>;

    /// `read()`; `None` is `-1`.
    fn read_unit(&mut self) -> AnalysisResult<Option<u16>>;
}

impl ScannerInput for TokenizerInput {
    fn read(&mut self, buffer: &mut [u16]) -> AnalysisResult<Option<usize>> {
        TokenizerInput::read(self, buffer)
    }

    fn read_unit(&mut self) -> AnalysisResult<Option<u16>> {
        self.reader()?.read_unit()
    }
}

impl ScannerInput for Box<dyn CharStream> {
    fn read(&mut self, buffer: &mut [u16]) -> AnalysisResult<Option<usize>> {
        self.as_mut().read(buffer)
    }

    fn read_unit(&mut self) -> AnalysisResult<Option<u16>> {
        self.as_mut().read_unit()
    }
}

/// What one turn of the scanning loop found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scan {
    /// A match, by its action number (`ZZ_ACTION[state]`); the caller runs
    /// the action and either returns or scans again.
    Action(i32),
    /// The end of the input, with nothing left to match: the default
    /// branch, which has just set `zzAtEOF`.
    EndOfInput,
}

/// A generated scanner's instance state: the buffer and its positions,
/// `yychar` and the lexical state.
pub(crate) struct Scanner {
    tables: &'static Tables,
    buffer: Vec<u16>,
    marked_position: usize,
    current_position: usize,
    start_read: usize,
    end_read: usize,
    yychar: i32,
    lexical_state: usize,
    at_eof: bool,
}

/// `ZZ_ERROR_MSG[ZZ_NO_MATCH]`, which no grammar here can reach: each has a
/// catch-all rule.
fn no_match() -> JavaException {
    JavaException::new("java.lang.Error", "Error: could not match input")
}

impl Scanner {
    /// A new scanner of `grammar`.
    pub(crate) fn new(grammar: Grammar) -> Self {
        let tables = grammar.tables();
        Self {
            tables,
            buffer: vec![0; tables.buffer_size],
            marked_position: 0,
            current_position: 0,
            start_read: 0,
            end_read: 0,
            yychar: 0,
            lexical_state: 0,
            at_eof: false,
        }
    }

    /// `yyreset(reader)`, the reader being the caller's: every position back
    /// to zero, `YYINITIAL`, and a grown buffer replaced by a fresh one.
    pub(crate) fn reset(&mut self) {
        self.at_eof = false;
        self.end_read = 0;
        self.start_read = 0;
        self.current_position = 0;
        self.marked_position = 0;
        self.yychar = 0;
        self.lexical_state = 0;
        if self.buffer.len() > self.tables.buffer_size {
            self.buffer = vec![0; self.tables.buffer_size];
        }
    }

    /// `yyclose()` but the reader's `close()`, which is the caller's.
    pub(crate) fn close(&mut self) {
        self.at_eof = true;
        self.end_read = self.start_read;
    }

    /// `zzAtEOF`.
    pub(crate) fn at_eof(&self) -> bool {
        self.at_eof
    }

    /// `yystate()`.
    pub(crate) fn state(&self) -> usize {
        self.lexical_state
    }

    /// `yybegin(state)`.
    pub(crate) fn begin(&mut self, state: usize) {
        self.lexical_state = state;
    }

    /// `yychar`: the offset of the current match in the input.
    pub(crate) fn yychar(&self) -> i32 {
        self.yychar
    }

    /// `yylength()`.
    pub(crate) fn length(&self) -> usize {
        self.marked_position - self.start_read
    }

    /// The matched text, as `getText` copies it.
    pub(crate) fn text(&self) -> &[u16] {
        &self.buffer[self.start_read..self.marked_position]
    }

    /// `yycharat(position)`.
    pub(crate) fn char_at(&self, position: usize) -> u16 {
        self.buffer[self.start_read + position]
    }

    /// `yypushback(count)`. The generated actions never push back more
    /// than they matched.
    pub(crate) fn push_back(&mut self, count: usize) {
        debug_assert!(count <= self.length(), "pushback value was too large");
        self.marked_position -= count.min(self.length());
    }

    /// `zzMarkedPos = zzStartRead + length`: the fixed-base-length lookahead
    /// rules' trim.
    pub(crate) fn keep(&mut self, length: usize) {
        self.marked_position = self.start_read + length;
    }

    /// `zzRefill()`: `true` at the end of the input.
    fn refill(&mut self, input: &mut dyn ScannerInput) -> AnalysisResult<bool> {
        if self.start_read > 0 {
            self.buffer.copy_within(self.start_read..self.end_read, 0);
            self.end_read -= self.start_read;
            self.current_position -= self.start_read;
            self.marked_position -= self.start_read;
            self.start_read = 0;
        }
        if self.current_position >= self.buffer.len() {
            self.buffer.resize(self.current_position * 2, 0);
        }
        match input.read(&mut self.buffer[self.end_read..])? {
            Some(count) if count > 0 => {
                self.end_read += count;
                Ok(false)
            }
            Some(_) => match input.read_unit()? {
                Some(unit) => {
                    self.buffer[self.end_read] = unit;
                    self.end_read += 1;
                    Ok(false)
                }
                None => Ok(true),
            },
            None => Ok(true),
        }
    }

    /// The next input unit, refilling as the generated loop does; `None` at
    /// the end of the input. `position` and `marked` are the loop's cached
    /// copies, which a refill translates.
    fn next_input(
        &mut self,
        input: &mut dyn ScannerInput,
        position: &mut usize,
        marked: &mut usize,
    ) -> AnalysisResult<Option<u16>> {
        if *position < self.end_read {
            *position += 1;
            return Ok(Some(self.buffer[*position - 1]));
        }
        if self.at_eof {
            return Ok(None);
        }
        self.current_position = *position;
        self.marked_position = *marked;
        let end = self.refill(input)?;
        *position = self.current_position;
        *marked = self.marked_position;
        if end {
            return Ok(None);
        }
        *position += 1;
        Ok(Some(self.buffer[*position - 1]))
    }

    /// One turn of `getNextToken()`'s loop: the longest match from the
    /// current position in the current lexical state.
    pub(crate) fn next_match(&mut self, input: &mut dyn ScannerInput) -> AnalysisResult<Scan> {
        let tables = self.tables;
        let mut marked = self.marked_position;
        self.yychar = self.yychar.wrapping_add((marked - self.start_read) as i32);
        let mut action = -1;
        let mut position = marked;
        self.current_position = marked;
        self.start_read = marked;
        let mut state = tables.lexical_states[self.lexical_state] as usize;
        if tables.attributes[state] & 1 == 1 {
            action = state as i32;
        }
        let mut at_end = false;
        loop {
            let Some(unit) = self.next_input(input, &mut position, &mut marked)? else {
                at_end = true;
                break;
            };
            let row = tables.row_map[state] as usize;
            let next =
                tables.transitions[row + usize::from(tables.character_map[usize::from(unit)])];
            if next == -1 {
                break;
            }
            state = next as usize;
            let attributes = tables.attributes[state];
            if attributes & 1 == 1 {
                action = state as i32;
                marked = position;
                if attributes & 8 == 8 {
                    break;
                }
            }
        }
        self.marked_position = marked;
        if action >= 0 {
            return Ok(Scan::Action(tables.actions[action as usize]));
        }
        if at_end && self.start_read == self.current_position {
            self.at_eof = true;
            return Ok(Scan::EndOfInput);
        }
        Err(no_match().into())
    }
}
