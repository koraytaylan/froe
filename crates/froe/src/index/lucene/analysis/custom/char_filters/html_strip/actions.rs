//! The 53 actions of `HTMLStripCharFilter.nextChar()`, and `zzDoEOF()`.
//!
//! Many actions are one body with different constants (the start and end
//! tag names, the quoted strings inside script and style, the four
//! surrogate-pair spellings), so each action number maps to an [`Action`]
//! and the bodies are written once.

use super::super::super::error::{AnalysisResult, JavaException};
use super::super::super::jdk_character::{is_high_surrogate, is_low_surrogate};
use super::entities::entity_value;
use super::{HtmlStripCharFilter, Output};

// The scanner's lexical states.
const YYINITIAL: usize = 0;
const AMPERSAND: usize = 2;
const NUMERIC_CHARACTER: usize = 4;
const CHARACTER_REFERENCE_TAIL: usize = 6;
const LEFT_ANGLE_BRACKET: usize = 8;
const BANG: usize = 10;
const COMMENT: usize = 12;
const SCRIPT: usize = 14;
const SCRIPT_COMMENT: usize = 16;
const LEFT_ANGLE_BRACKET_SLASH: usize = 18;
const LEFT_ANGLE_BRACKET_SPACE: usize = 20;
const CDATA: usize = 22;
const SERVER_SIDE_INCLUDE: usize = 24;
const SINGLE_QUOTED_STRING: usize = 26;
const DOUBLE_QUOTED_STRING: usize = 28;
const END_TAG_TAIL_INCLUDE: usize = 30;
const END_TAG_TAIL_EXCLUDE: usize = 32;
const END_TAG_TAIL_SUBSTITUTE: usize = 34;
const START_TAG_TAIL_INCLUDE: usize = 36;
const START_TAG_TAIL_EXCLUDE: usize = 38;
const START_TAG_TAIL_SUBSTITUTE: usize = 40;
const STYLE: usize = 42;
const STYLE_COMMENT: usize = 44;

/// The replacement of a block-level tag, `<br>`, a script and a style.
const NEW_LINE: i32 = 0x0A;

/// `REPLACEMENT_CHARACTER`.
const REPLACEMENT_CHARACTER: u16 = 0xFFFD;

/// How one half of a numeric surrogate pair reference is spelled.
#[derive(Clone, Copy)]
enum Radix {
    Hexadecimal,
    Decimal,
}

/// The distinct action bodies.
#[derive(Clone, Copy)]
enum Action {
    /// `return zzBuffer[zzStartRead]`.
    ReturnFirst,
    /// Start of markup: remember where, and collect it from `unit`.
    Open(u16, usize),
    /// Not markup after all: replay what was collected.
    ReplayInput,
    /// `inputSegment.append(unit); yybegin(state)`.
    AppendBegin(u16, usize),
    /// A decimal character reference's digits.
    Decimal,
    /// A hexadecimal character reference's `x` and digits.
    Hexadecimal,
    /// A named character reference.
    Entity,
    /// The end of a character reference: substitute it.
    EndReference,
    /// A tag name: escaped (first state) or not (second).
    TagName(usize, usize),
    /// `inputSegment.write(match); yybegin(state)`.
    WriteBegin(usize),
    /// `inputSegment.write(match)`.
    Write,
    /// `inputSegment.append(zzBuffer[zzStartRead])`.
    AppendFirst,
    /// Remove the collected markup and the match, then `yybegin(state)`;
    /// the flag also makes the input segment the output segment.
    Drop(usize, bool),
    /// Remove everything since the markup started and the match.
    DropSince,
    /// Remove the match.
    DropMatch,
    /// Nothing.
    Nothing,
    /// `yybegin(state)`.
    Begin(usize),
    /// `restoreState = restore; yybegin(state)`.
    Restore(usize, usize),
    /// A quoted string in a server-side include.
    IncludeString(usize),
    /// `yybegin(restoreState); restoreState = previousRestoreState`.
    Unwind,
    /// `yybegin(restoreState)`.
    BeginRestore,
    /// An escaped tag: replay it.
    Include,
    /// A block-level tag: one new line.
    Block,
    /// `<br>` or `</br>`.
    Break,
    /// The start of a style (`true`) or script.
    OpenRaw(bool),
    /// The end of a style (`true`) or script.
    CloseRaw(bool),
    /// A surrogate pair as two numeric references.
    Surrogates(Radix, Radix),
}

/// `ZZ_ACTION`'s case numbers 1..=53, in order.
const ACTIONS: [Action; 53] = [
    Action::ReturnFirst,
    Action::Open(b'<' as u16, LEFT_ANGLE_BRACKET),
    Action::Open(b'&' as u16, AMPERSAND),
    Action::ReplayInput,
    Action::AppendBegin(b'#' as u16, NUMERIC_CHARACTER),
    Action::Decimal,
    Action::EndReference,
    Action::TagName(START_TAG_TAIL_INCLUDE, START_TAG_TAIL_SUBSTITUTE),
    Action::TagName(START_TAG_TAIL_INCLUDE, START_TAG_TAIL_EXCLUDE),
    Action::AppendBegin(b'!' as u16, BANG),
    Action::WriteBegin(LEFT_ANGLE_BRACKET_SPACE),
    Action::AppendBegin(b'/' as u16, LEFT_ANGLE_BRACKET_SLASH),
    Action::AppendFirst,
    Action::Drop(YYINITIAL, false),
    Action::Nothing,
    Action::Restore(SCRIPT_COMMENT, SINGLE_QUOTED_STRING),
    Action::Restore(SCRIPT_COMMENT, DOUBLE_QUOTED_STRING),
    Action::TagName(END_TAG_TAIL_INCLUDE, END_TAG_TAIL_SUBSTITUTE),
    Action::TagName(END_TAG_TAIL_INCLUDE, END_TAG_TAIL_EXCLUDE),
    Action::Write,
    Action::IncludeString(SINGLE_QUOTED_STRING),
    Action::IncludeString(DOUBLE_QUOTED_STRING),
    Action::Unwind,
    Action::Include,
    Action::Block,
    Action::Drop(YYINITIAL, true),
    Action::Block,
    Action::Restore(STYLE_COMMENT, SINGLE_QUOTED_STRING),
    Action::Restore(STYLE_COMMENT, DOUBLE_QUOTED_STRING),
    Action::Entity,
    Action::Hexadecimal,
    Action::Begin(COMMENT),
    Action::Break,
    Action::DropSince,
    Action::Begin(SCRIPT),
    Action::Break,
    Action::DropMatch,
    Action::BeginRestore,
    Action::Begin(STYLE),
    Action::Begin(SCRIPT_COMMENT),
    Action::Begin(STYLE_COMMENT),
    Action::Restore(COMMENT, SERVER_SIDE_INCLUDE),
    Action::Restore(SCRIPT_COMMENT, SERVER_SIDE_INCLUDE),
    Action::Restore(STYLE_COMMENT, SERVER_SIDE_INCLUDE),
    Action::OpenRaw(true),
    Action::OpenRaw(false),
    Action::Drop(CDATA, false),
    Action::CloseRaw(true),
    Action::CloseRaw(false),
    Action::Surrogates(Radix::Hexadecimal, Radix::Hexadecimal),
    Action::Surrogates(Radix::Hexadecimal, Radix::Decimal),
    Action::Surrogates(Radix::Decimal, Radix::Hexadecimal),
    Action::Surrogates(Radix::Decimal, Radix::Decimal),
];

/// `Integer.parseInt(text, radix)` of the ASCII digits the grammar
/// matched; the generated code asserts it cannot fail and keeps `0` if it
/// does.
fn parse(text: &[u16], radix: u32) -> i32 {
    let digits: String = text.iter().map(|&unit| char::from(unit as u8)).collect();
    i32::from_str_radix(&digits, radix).unwrap_or(0)
}

impl HtmlStripCharFilter {
    /// Runs action `number`; `Some` is the unit it returns.
    pub(super) fn act(&mut self, number: i32) -> AnalysisResult<Option<i32>> {
        let Some(&action) = usize::try_from(number - 1)
            .ok()
            .and_then(|index| ACTIONS.get(index))
        else {
            return Err(
                JavaException::new("java.lang.Error", "Error: could not match input").into(),
            );
        };
        match action {
            Action::ReturnFirst => Ok(Some(i32::from(self.scanner.char_at(0)))),
            Action::Open(unit, state) => {
                self.input_start = self.scanner.yychar();
                self.input_segment.clear();
                self.input_segment.push(unit);
                self.scanner.begin(state);
                Ok(None)
            }
            Action::ReplayInput => {
                self.scanner.push_back(1);
                self.output = Output::Input;
                self.input_segment.position = 0;
                self.scanner.begin(YYINITIAL);
                Ok(Some(self.input_segment.next_char()))
            }
            Action::AppendBegin(unit, state) => {
                self.input_segment.push(unit);
                self.scanner.begin(state);
                Ok(None)
            }
            Action::Decimal => Ok(self.numeric_reference(10, 7, 0)),
            Action::Hexadecimal => Ok(self.numeric_reference(16, 6, 1)),
            Action::Entity => self.entity(),
            Action::EndReference => Ok(Some(self.end_reference())),
            Action::TagName(escaped, otherwise) => {
                self.input_segment.write(self.scanner.text());
                let state = if self.escapes.contains(self.scanner.text()) {
                    escaped
                } else {
                    otherwise
                };
                self.scanner.begin(state);
                Ok(None)
            }
            Action::WriteBegin(state) => {
                self.input_segment.write(self.scanner.text());
                self.scanner.begin(state);
                Ok(None)
            }
            Action::Write => {
                self.input_segment.write(self.scanner.text());
                Ok(None)
            }
            Action::AppendFirst => {
                self.input_segment.push(self.scanner.char_at(0));
                Ok(None)
            }
            _ => Ok(self.act_on_markup(action)),
        }
    }

    /// The actions on tags, comments, scripts and styles.
    fn act_on_markup(&mut self, action: Action) -> Option<i32> {
        match action {
            Action::Drop(state, replay_input) => {
                self.drop_collected();
                if replay_input {
                    self.output = Output::Input;
                }
                self.scanner.begin(state);
                None
            }
            Action::DropSince => {
                self.cumulative_difference = self
                    .cumulative_difference
                    .wrapping_add(self.scanner.yychar().wrapping_sub(self.input_start))
                    .wrapping_add(self.match_length());
                self.correct_at(self.output_char_count);
                self.input_segment.clear();
                self.scanner.begin(YYINITIAL);
                None
            }
            Action::DropMatch => {
                self.cumulative_difference =
                    self.cumulative_difference.wrapping_add(self.match_length());
                self.correct_at(self.output_char_count);
                self.scanner.begin(YYINITIAL);
                None
            }
            Action::Begin(state) => {
                self.scanner.begin(state);
                None
            }
            Action::Restore(restore, state) => {
                self.restore_state = restore;
                self.scanner.begin(state);
                None
            }
            Action::IncludeString(state) => {
                self.previous_restore_state = self.restore_state;
                self.restore_state = SERVER_SIDE_INCLUDE;
                self.scanner.begin(state);
                None
            }
            Action::Unwind => {
                self.scanner.begin(self.restore_state);
                self.restore_state = self.previous_restore_state;
                None
            }
            Action::BeginRestore => {
                self.scanner.begin(self.restore_state);
                None
            }
            _ => self.act_on_replacement(action),
        }
    }

    /// The actions that return output.
    fn act_on_replacement(&mut self, action: Action) -> Option<i32> {
        match action {
            Action::Include => {
                self.input_segment.write(self.scanner.text());
                self.output = Output::Input;
                self.scanner.begin(YYINITIAL);
                Some(self.input_segment.next_char())
            }
            Action::Block => {
                self.replace_with_new_line();
                self.input_segment.clear();
                self.scanner.begin(YYINITIAL);
                Some(NEW_LINE)
            }
            Action::Break => Some(self.break_tag()),
            Action::OpenRaw(style) => self.open_raw(style),
            Action::CloseRaw(style) => Some(self.close_raw(style)),
            Action::Surrogates(high, low) => self.surrogates(high, low),
            _ => None,
        }
    }

    /// `yylength()`, as Java's `int`.
    fn match_length(&self) -> i32 {
        self.scanner.length() as i32
    }

    /// `cumulativeDiff += inputSegment.length() + yylength();
    /// addOffCorrectMap(outputCharCount, cumulativeDiff); inputSegment.clear()`.
    fn drop_collected(&mut self) {
        self.cumulative_difference = self
            .cumulative_difference
            .wrapping_add(self.input_segment.length as i32)
            .wrapping_add(self.match_length());
        self.correct_at(self.output_char_count);
        self.input_segment.clear();
    }

    /// The correction for markup replaced by one unit.
    fn replace_with_new_line(&mut self) {
        self.cumulative_difference = self
            .cumulative_difference
            .wrapping_add(self.input_segment.length as i32)
            .wrapping_add(self.match_length())
            .wrapping_sub(1);
        self.correct_at(self.output_char_count.wrapping_add(1));
    }

    /// Actions 6 and 31: a numeric character reference's digits, `skip`
    /// units into the match (the `x` of a hexadecimal one).
    fn numeric_reference(&mut self, radix: u32, longest: usize, skip: usize) -> Option<i32> {
        let length = self.scanner.length();
        self.input_segment.write(self.scanner.text());
        if length <= longest {
            let point = parse(&self.scanner.text()[skip..], radix);
            if point <= 0x0010_FFFF {
                self.output = Output::Entity;
                self.entity_segment.clear();
                if (0xD800..=0xDFFF).contains(&point) {
                    self.entity_segment.push(REPLACEMENT_CHARACTER);
                } else if let Some(character) = char::from_u32(point as u32) {
                    let mut units = [0u16; 2];
                    self.entity_segment
                        .write(character.encode_utf16(&mut units));
                }
                self.scanner.begin(CHARACTER_REFERENCE_TAIL);
                return None;
            }
        }
        self.output = Output::Input;
        self.scanner.begin(YYINITIAL);
        Some(self.input_segment.next_char())
    }

    /// Action 30: a named reference, `entityValues.get(...).charValue()`.
    fn entity(&mut self) -> AnalysisResult<Option<i32>> {
        self.input_segment.write(self.scanner.text());
        self.entity_segment.clear();
        let Some(value) = entity_value(self.scanner.text()) else {
            return Err(JavaException::null_pointer().into());
        };
        self.entity_segment.push(value);
        self.output = Output::Entity;
        self.scanner.begin(CHARACTER_REFERENCE_TAIL);
        Ok(None)
    }

    /// Action 7: substitute the reference with the output segment.
    fn end_reference(&mut self) -> i32 {
        let substitution = self.output().length as i32;
        self.cumulative_difference = self
            .cumulative_difference
            .wrapping_add(self.input_segment.length as i32)
            .wrapping_add(self.match_length())
            .wrapping_sub(substitution);
        self.correct_at(self.output_char_count.wrapping_add(substitution));
        self.scanner.begin(YYINITIAL);
        self.output().next_char()
    }

    /// Actions 33 and 36: `<br>` and `</br>`.
    fn break_tag(&mut self) -> i32 {
        self.scanner.begin(YYINITIAL);
        if self.escapes.br {
            self.input_segment.write(self.scanner.text());
            self.output = Output::Input;
            return self.input_segment.next_char();
        }
        self.replace_with_new_line();
        self.input_segment.reset();
        NEW_LINE
    }

    /// Actions 45 and 46: the start tag of a style or a script.
    fn open_raw(&mut self, style: bool) -> Option<i32> {
        self.scanner.begin(if style { STYLE } else { SCRIPT });
        let escaped = if style {
            self.escapes.style
        } else {
            self.escapes.script
        };
        if !escaped {
            return None;
        }
        self.input_segment.write(self.scanner.text());
        self.output = Output::Input;
        self.input_start = self
            .input_start
            .wrapping_add(1)
            .wrapping_add(self.match_length());
        Some(self.input_segment.next_char())
    }

    /// Actions 48 and 49: the end tag of a style or a script.
    fn close_raw(&mut self, style: bool) -> i32 {
        self.input_segment.clear();
        self.scanner.begin(YYINITIAL);
        self.cumulative_difference = self
            .cumulative_difference
            .wrapping_add(self.scanner.yychar().wrapping_sub(self.input_start));
        let mut position = self.output_char_count;
        let escaped = if style {
            self.escapes.style
        } else {
            self.escapes.script
        };
        let unit = if escaped {
            self.input_segment.write(self.scanner.text());
            self.output = Output::Input;
            self.input_segment.next_char()
        } else {
            self.cumulative_difference = self
                .cumulative_difference
                .wrapping_add(self.match_length())
                .wrapping_sub(1);
            position = position.wrapping_add(1);
            NEW_LINE
        };
        self.correct_at(position);
        unit
    }

    /// Actions 50 to 53: `&#xD83D;&#xDE00;` and its decimal spellings. A
    /// decimal half must be a surrogate of its kind; if not, only the `#`
    /// is consumed and the rest scans as an ordinary reference.
    fn surrogates(&mut self, high_radix: Radix, low_radix: Radix) -> Option<i32> {
        let text = self.scanner.text();
        let (high, high_checked) = match high_radix {
            Radix::Hexadecimal => (parse(&text[2..6], 16) as u16, true),
            Radix::Decimal => {
                let high = parse(&text[1..6], 10) as u16;
                (high, is_high_surrogate(high))
            }
        };
        let (low, low_checked) = match low_radix {
            Radix::Hexadecimal => (parse(&text[10..14], 16) as u16, true),
            Radix::Decimal => {
                let low = parse(&text[9..14], 10) as u16;
                (low, is_low_surrogate(low))
            }
        };
        if high_checked && low_checked {
            self.output = Output::Entity;
            self.entity_segment.clear();
            self.entity_segment.push(low);
            self.cumulative_difference = self
                .cumulative_difference
                .wrapping_add(self.input_segment.length as i32)
                .wrapping_add(self.match_length())
                .wrapping_sub(2);
            self.correct_at(self.output_char_count.wrapping_add(2));
            self.input_segment.clear();
            self.scanner.begin(YYINITIAL);
            return Some(i32::from(high));
        }
        self.scanner.push_back(self.scanner.length() - 1);
        self.input_segment.push(u16::from(b'#'));
        self.scanner.begin(NUMERIC_CHARACTER);
        None
    }

    /// `zzDoEOF()`: the end of the input in the middle of markup.
    pub(super) fn end_of_input(&mut self) {
        if self.eof_done {
            return;
        }
        self.eof_done = true;
        match self.scanner.state() {
            SCRIPT
            | COMMENT
            | SCRIPT_COMMENT
            | STYLE
            | STYLE_COMMENT
            | SINGLE_QUOTED_STRING
            | DOUBLE_QUOTED_STRING
            | END_TAG_TAIL_EXCLUDE
            | END_TAG_TAIL_SUBSTITUTE
            | START_TAG_TAIL_EXCLUDE
            | SERVER_SIDE_INCLUDE
            | START_TAG_TAIL_SUBSTITUTE => {
                self.cumulative_difference = self
                    .cumulative_difference
                    .wrapping_add(self.scanner.yychar().wrapping_sub(self.input_start));
                self.correct_at(self.output_char_count);
                self.output().clear();
                self.eof_return_value = -1;
            }
            CHARACTER_REFERENCE_TAIL => {
                let substitution = self.output().length as i32;
                self.cumulative_difference = self
                    .cumulative_difference
                    .wrapping_add(self.input_segment.length as i32)
                    .wrapping_sub(substitution);
                self.correct_at(self.output_char_count.wrapping_add(substitution));
                self.eof_return_value = self.output().next_char();
            }
            BANG
            | CDATA
            | AMPERSAND
            | NUMERIC_CHARACTER
            | END_TAG_TAIL_INCLUDE
            | START_TAG_TAIL_INCLUDE
            | LEFT_ANGLE_BRACKET
            | LEFT_ANGLE_BRACKET_SLASH
            | LEFT_ANGLE_BRACKET_SPACE => {
                self.output = Output::Input;
                self.eof_return_value = self.input_segment.next_char();
            }
            _ => self.eof_return_value = -1,
        }
    }
}
