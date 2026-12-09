//! `HTMLStripCharFilter`: a `JFlex` scanner that is a reader.
//!
//! Each `read()` returns one unit of output: a pending unit of the segment
//! being replayed (an entity's value, or markup that turned out not to be
//! markup), or else whatever the next scanner action returns — the actions
//! that remove markup record an offset correction and scan on. The filter
//! is read one unit at a time even through `read(char[], int, int)`, and
//! the corrections are recorded as the output is produced, which is why
//! the port drives the generated scanner rather than stripping a value
//! eagerly.

mod actions;
mod entities;

use std::collections::HashSet;

use super::super::arguments::{Arguments, equals_ignore_case};
use super::super::char_array_set::CharArraySet;
use super::super::error::{AnalysisResult, JavaException};
use super::super::factory::CharFilterFactory;
use super::super::jflex::{Grammar, Scan, Scanner};
use super::super::reader::{CharStream, OffsetCorrections, chain_correction};
use super::super::version::Version;

/// `INITIAL_INPUT_SEGMENT_SIZE`.
const INITIAL_INPUT_SEGMENT_SIZE: usize = 1024;

/// A `TextSegment`: an `OpenStringBuilder` with a read position.
struct Segment {
    buffer: Vec<u16>,
    length: usize,
    position: usize,
}

impl Segment {
    fn new(size: usize) -> Self {
        Self {
            buffer: vec![0; size],
            length: 0,
            position: 0,
        }
    }

    /// `reserve(count)`, with `resize`'s doubling.
    fn reserve(&mut self, count: usize) {
        if self.length + count > self.buffer.len() {
            let size = (self.buffer.len() << 1).max(self.length + count);
            self.buffer.resize(size, 0);
        }
    }

    /// `append(char)` / `unsafeWrite(char)`.
    fn push(&mut self, unit: u16) {
        self.reserve(1);
        self.buffer[self.length] = unit;
        self.length += 1;
    }

    /// `write(char[], offset, length)`.
    fn write(&mut self, units: &[u16]) {
        self.reserve(units.len());
        self.buffer[self.length..self.length + units.len()].copy_from_slice(units);
        self.length += units.len();
    }

    /// `reset()`: the length only.
    fn reset(&mut self) {
        self.length = 0;
    }

    /// `clear()`: the length and the read position.
    fn clear(&mut self) {
        self.length = 0;
        self.position = 0;
    }

    /// `isRead()`.
    fn is_read(&self) -> bool {
        self.position >= self.length
    }

    /// `nextChar()`. Java asserts the segment is not read; with assertions
    /// off (as Oak runs) a read segment returns what its array still holds.
    fn next_char(&mut self) -> i32 {
        let unit = self.buffer.get(self.position).copied().unwrap_or(0);
        self.position += 1;
        i32::from(unit)
    }
}

/// Which segment `outputSegment` is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Output {
    Input,
    Entity,
}

/// The tags a filter leaves in place: `escapedTags`, with `BR`, `SCRIPT`
/// and `STYLE` as flags.
#[derive(Default)]
struct Escapes {
    tags: Option<CharArraySet>,
    br: bool,
    script: bool,
    style: bool,
}

impl Escapes {
    /// `HTMLStripCharFilter(source, escapedTags)`'s loop.
    fn of(tags: &[String]) -> Self {
        let mut escapes = Self::default();
        for tag in tags {
            if equals_ignore_case(tag, "BR") {
                escapes.br = true;
            } else if equals_ignore_case(tag, "SCRIPT") {
                escapes.script = true;
            } else if equals_ignore_case(tag, "STYLE") {
                escapes.style = true;
            } else {
                escapes
                    .tags
                    .get_or_insert_with(|| CharArraySet::new(Version::LuceneCurrent, true))
                    .add_str(tag);
            }
        }
        escapes
    }

    /// `null != escapedTags && escapedTags.contains(text)`.
    fn contains(&self, text: &[u16]) -> bool {
        self.tags.as_ref().is_some_and(|tags| tags.contains(text))
    }
}

/// `HTMLStripCharFilter`.
pub(crate) struct HtmlStripCharFilter {
    input: Box<dyn CharStream>,
    scanner: Scanner,
    corrections: OffsetCorrections,
    escapes: Escapes,
    input_start: i32,
    cumulative_difference: i32,
    restore_state: usize,
    previous_restore_state: usize,
    output_char_count: i32,
    eof_return_value: i32,
    eof_done: bool,
    input_segment: Segment,
    entity_segment: Segment,
    output: Output,
}

impl HtmlStripCharFilter {
    /// `new HTMLStripCharFilter(source)`, or with `escapedTags`.
    pub(crate) fn new(input: Box<dyn CharStream>, escaped_tags: Option<&[String]>) -> Self {
        Self {
            input,
            scanner: Scanner::new(Grammar::HtmlStrip),
            corrections: OffsetCorrections::default(),
            escapes: escaped_tags.map(Escapes::of).unwrap_or_default(),
            input_start: 0,
            cumulative_difference: 0,
            restore_state: 0,
            previous_restore_state: 0,
            output_char_count: 0,
            eof_return_value: 0,
            eof_done: false,
            input_segment: Segment::new(INITIAL_INPUT_SEGMENT_SIZE),
            entity_segment: Segment::new(2),
            output: Output::Input,
        }
    }

    /// `outputSegment`.
    fn output(&mut self) -> &mut Segment {
        match self.output {
            Output::Input => &mut self.input_segment,
            Output::Entity => &mut self.entity_segment,
        }
    }

    /// `addOffCorrectMap(offset, cumulativeDiff)`.
    fn correct_at(&mut self, offset: i32) {
        self.corrections.add(offset, self.cumulative_difference);
    }

    /// `read()`.
    fn read_one(&mut self) -> AnalysisResult<i32> {
        if self.output().is_read() {
            if self.scanner.at_eof() {
                return Ok(-1);
            }
            let unit = self.next_char()?;
            self.output_char_count = self.output_char_count.wrapping_add(1);
            return Ok(unit);
        }
        let unit = self.output().next_char();
        self.output_char_count = self.output_char_count.wrapping_add(1);
        Ok(unit)
    }

    /// The generated `nextChar()`: scan until an action returns.
    fn next_char(&mut self) -> AnalysisResult<i32> {
        loop {
            match self.scanner.next_match(&mut self.input)? {
                Scan::EndOfInput => {
                    self.end_of_input();
                    return Ok(self.eof_return_value);
                }
                Scan::Action(action) => {
                    if let Some(unit) = self.act(action)? {
                        return Ok(unit);
                    }
                }
            }
        }
    }
}

impl CharStream for HtmlStripCharFilter {
    fn read(&mut self, buffer: &mut [u16]) -> AnalysisResult<Option<usize>> {
        let mut count = 0;
        while count < buffer.len() {
            let unit = self.read_one()?;
            if unit == -1 {
                break;
            }
            buffer[count] = unit as u16;
            count += 1;
        }
        if count > 0 || buffer.is_empty() {
            Ok(Some(count))
        } else {
            Ok(None)
        }
    }

    fn read_unit(&mut self) -> AnalysisResult<Option<u16>> {
        let unit = self.read_one()?;
        Ok((unit != -1).then_some(unit as u16))
    }

    fn correct_offset(&self, offset: i32) -> i32 {
        chain_correction(self.corrections.correct(offset), self.input.as_ref())
    }

    fn close(&mut self) -> AnalysisResult<()> {
        self.scanner.close();
        self.input.close()
    }
}

/// `HTMLStripCharFilterFactory`: `escapedTags`, split on commas and
/// whitespace.
pub(crate) struct HtmlStripCharFilterFactory {
    escaped_tags: Option<Vec<String>>,
}

impl HtmlStripCharFilterFactory {
    /// `HTMLStripCharFilterFactory(args)`.
    pub(crate) fn construct(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn CharFilterFactory>, JavaException> {
        let escaped_tags: Option<HashSet<String>> = arguments.get_set("escapedTags");
        arguments.ensure_consumed()?;
        Ok(Box::new(Self {
            escaped_tags: escaped_tags.map(|tags| tags.into_iter().collect()),
        }))
    }
}

impl CharFilterFactory for HtmlStripCharFilterFactory {
    fn create(&self, input: Box<dyn CharStream>) -> AnalysisResult<Box<dyn CharStream>> {
        Ok(Box::new(HtmlStripCharFilter::new(
            input,
            self.escaped_tags.as_deref(),
        )))
    }
}
