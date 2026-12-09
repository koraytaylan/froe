//! `WikipediaTokenizer` as `WikipediaTokenizerFactory` builds it:
//! `TOKENS_ONLY` with no untokenized types, so every match is one token
//! and the collapsing paths never run.

use super::super::super::arguments::Arguments;
use super::super::super::error::{AnalysisResult, JavaException};
use super::super::super::factory::TokenizerFactory;
use super::super::super::jflex::{Grammar, Scan, Scanner};
use super::super::super::reader::CharStream;
use super::super::super::stream::{Attributes, TokenStream, TokenizerInput, default_end};
use super::super::super::version::Version;

/// `WikipediaTokenizer.TOKEN_TYPES`.
const TYPES: [&str; 18] = [
    "<ALPHANUM>",
    "<APOSTROPHE>",
    "<ACRONYM>",
    "<COMPANY>",
    "<EMAIL>",
    "<HOST>",
    "<NUM>",
    "<CJ>",
    "il",
    "el",
    "ci",
    "c",
    "b",
    "i",
    "bi",
    "h",
    "sh",
    "elu",
];

// `WikipediaTokenizer`'s token numbers.
const ALPHANUM: usize = 0;
const APOSTROPHE: usize = 1;
const ACRONYM: usize = 2;
const COMPANY: usize = 3;
const EMAIL: usize = 4;
const HOST: usize = 5;
const NUM: usize = 6;
const CJ: usize = 7;
const INTERNAL_LINK: usize = 8;
const EXTERNAL_LINK: usize = 9;
const CITATION: usize = 10;
const CATEGORY: usize = 11;
const BOLD: usize = 12;
const ITALICS: usize = 13;
const BOLD_ITALICS: usize = 14;
const HEADING: usize = 15;
const SUB_HEADING: usize = 16;
const EXTERNAL_LINK_URL: usize = 17;

// `WikipediaTokenizerImpl`'s lexical states.
const YYINITIAL: usize = 0;
const CATEGORY_STATE: usize = 2;
const INTERNAL_LINK_STATE: usize = 4;
const EXTERNAL_LINK_STATE: usize = 6;
const TWO_SINGLE_QUOTES_STATE: usize = 8;
const THREE_SINGLE_QUOTES_STATE: usize = 10;
const FIVE_SINGLE_QUOTES_STATE: usize = 12;
const DOUBLE_EQUALS_STATE: usize = 14;
const DOUBLE_BRACE_STATE: usize = 16;
const STRING: usize = 18;

/// One statement of the scanner's actions.
#[derive(Clone, Copy)]
enum Step {
    /// `numWikiTokensSeen = 0`.
    SeenReset,
    /// `numWikiTokensSeen++`.
    SeenUp,
    /// `positionInc = n`.
    Position(i32),
    /// `currentTokType = t`.
    Current(usize),
    /// `yybegin(state)`.
    Begin(usize),
    /// `numLinkToks = 0`.
    LinksReset,
    /// `numLinkToks++`.
    LinksUp,
    /// `numBalanced = 0`.
    BalancedReset,
    /// `if (numLinkToks == 0) positionInc = 0; else positionInc = 1`.
    LinkPosition,
    /// `if (numBalanced == 0) { numBalanced++; yybegin(TWO_SINGLE_QUOTES_STATE); }
    /// else numBalanced = 0`.
    Balance,
    /// `return t`.
    Return(usize),
    /// `return currentTokType`.
    ReturnCurrent,
}

use Step::{
    Balance, BalancedReset, Begin, Current, LinkPosition, LinksReset, LinksUp, Position, Return,
    ReturnCurrent, SeenReset, SeenUp,
};

/// The 46 actions of `WikipediaTokenizerImpl.getNextToken()`, in order.
static ACTIONS: [&[Step]; 46] = [
    &[SeenReset, Position(1)],
    &[Position(1), Return(ALPHANUM)],
    &[Position(1), Return(CJ)],
    &[
        SeenReset,
        Position(1),
        Current(EXTERNAL_LINK_URL),
        Begin(EXTERNAL_LINK_STATE),
    ],
    &[Position(1)],
    &[Begin(CATEGORY_STATE), SeenUp, ReturnCurrent],
    &[Begin(INTERNAL_LINK_STATE), SeenUp, ReturnCurrent],
    &[],
    &[
        LinkPosition,
        SeenUp,
        Current(EXTERNAL_LINK),
        Begin(EXTERNAL_LINK_STATE),
        LinksUp,
        ReturnCurrent,
    ],
    &[LinksReset, Position(0), Begin(YYINITIAL)],
    &[Current(BOLD), Begin(THREE_SINGLE_QUOTES_STATE)],
    &[Current(ITALICS), SeenUp, Begin(STRING), ReturnCurrent],
    &[
        Current(EXTERNAL_LINK),
        SeenReset,
        Begin(EXTERNAL_LINK_STATE),
    ],
    &[Begin(STRING), SeenUp, ReturnCurrent],
    &[Current(SUB_HEADING), SeenReset, Begin(STRING)],
    &[
        Current(HEADING),
        Begin(DOUBLE_EQUALS_STATE),
        SeenUp,
        ReturnCurrent,
    ],
    &[Begin(DOUBLE_BRACE_STATE), SeenReset, ReturnCurrent],
    &[],
    &[Begin(STRING), SeenUp, ReturnCurrent],
    &[
        BalancedReset,
        SeenReset,
        Current(EXTERNAL_LINK),
        Begin(EXTERNAL_LINK_STATE),
    ],
    &[Begin(STRING), ReturnCurrent],
    &[SeenReset, Position(1), Balance],
    &[SeenReset, Position(1), Begin(DOUBLE_EQUALS_STATE)],
    &[
        SeenReset,
        Position(1),
        Current(INTERNAL_LINK),
        Begin(INTERNAL_LINK_STATE),
    ],
    &[
        SeenReset,
        Position(1),
        Current(CITATION),
        Begin(DOUBLE_BRACE_STATE),
    ],
    &[Begin(YYINITIAL)],
    &[LinksReset, Begin(YYINITIAL)],
    &[
        Current(INTERNAL_LINK),
        SeenReset,
        Begin(INTERNAL_LINK_STATE),
    ],
    &[
        Current(INTERNAL_LINK),
        SeenReset,
        Begin(INTERNAL_LINK_STATE),
    ],
    &[Begin(YYINITIAL)],
    &[BalancedReset, Current(ALPHANUM), Begin(YYINITIAL)],
    &[
        BalancedReset,
        SeenReset,
        Current(INTERNAL_LINK),
        Begin(INTERNAL_LINK_STATE),
    ],
    &[Position(1), Return(APOSTROPHE)],
    &[Position(1), Return(HOST)],
    &[Position(1), Return(NUM)],
    &[Position(1), Return(COMPANY)],
    &[Current(BOLD_ITALICS), Begin(FIVE_SINGLE_QUOTES_STATE)],
    &[BalancedReset, Current(ALPHANUM), Begin(YYINITIAL)],
    &[BalancedReset, Current(ALPHANUM), Begin(YYINITIAL)],
    &[Position(1), Return(ACRONYM)],
    &[Position(1), Return(EMAIL)],
    &[BalancedReset, Current(ALPHANUM), Begin(YYINITIAL)],
    &[
        Position(1),
        SeenUp,
        Begin(EXTERNAL_LINK_STATE),
        ReturnCurrent,
    ],
    &[
        SeenReset,
        Position(1),
        Current(CATEGORY),
        Begin(CATEGORY_STATE),
    ],
    &[Current(CATEGORY), SeenReset, Begin(CATEGORY_STATE)],
    &[
        BalancedReset,
        SeenReset,
        Current(CATEGORY),
        Begin(CATEGORY_STATE),
    ],
];

/// `WikipediaTokenizerImpl`'s user fields.
#[derive(Default)]
struct WikiState {
    current_type: usize,
    balanced: i32,
    position_increment: i32,
    link_tokens: i32,
    wiki_tokens_seen: i32,
}

impl WikiState {
    /// `WikipediaTokenizerImpl.reset()`.
    fn reset(&mut self) {
        *self = Self {
            position_increment: 1,
            ..Self::default()
        };
    }

    /// Runs one action; `Some` is its `return`.
    fn run(&mut self, steps: &[Step], scanner: &mut Scanner) -> Option<usize> {
        for step in steps {
            match *step {
                SeenReset => self.wiki_tokens_seen = 0,
                SeenUp => self.wiki_tokens_seen += 1,
                Position(increment) => self.position_increment = increment,
                Current(token) => self.current_type = token,
                Begin(state) => scanner.begin(state),
                LinksReset => self.link_tokens = 0,
                LinksUp => self.link_tokens += 1,
                BalancedReset => self.balanced = 0,
                LinkPosition => self.position_increment = i32::from(self.link_tokens != 0),
                Balance => self.balance(scanner),
                Return(token) => return Some(token),
                ReturnCurrent => return Some(self.current_type),
            }
        }
        None
    }

    fn balance(&mut self, scanner: &mut Scanner) {
        if self.balanced == 0 {
            self.balanced += 1;
            scanner.begin(TWO_SINGLE_QUOTES_STATE);
        } else {
            self.balanced = 0;
        }
    }
}

/// `WikipediaTokenizer` with `TOKENS_ONLY`.
pub(crate) struct WikipediaTokenizer {
    input: TokenizerInput,
    scanner: Scanner,
    state: WikiState,
    first: bool,
}

impl WikipediaTokenizer {
    /// `new WikipediaTokenizer(reader, TOKENS_ONLY, emptySet())`.
    pub(crate) fn new() -> Self {
        Self {
            input: TokenizerInput::default(),
            scanner: Scanner::new(Grammar::Wikipedia),
            state: WikiState {
                position_increment: 1,
                ..WikiState::default()
            },
            first: false,
        }
    }

    /// `scanner.getNextToken()`.
    fn next_token(&mut self) -> AnalysisResult<Option<usize>> {
        loop {
            match self.scanner.next_match(&mut self.input)? {
                Scan::EndOfInput => return Ok(None),
                Scan::Action(action) => {
                    let steps = ACTIONS[action as usize - 1];
                    if let Some(token) = self.state.run(steps, &mut self.scanner) {
                        return Ok(Some(token));
                    }
                }
            }
        }
    }
}

impl TokenStream for WikipediaTokenizer {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        attributes.clear();
        let Some(token) = self.next_token()? else {
            return Ok(false);
        };
        attributes.term.clear();
        attributes.term.extend_from_slice(self.scanner.text());
        let start = self.scanner.yychar();
        let end = start.wrapping_add(attributes.term.len() as i32);
        let corrected_start = self.input.correct_offset(start);
        let corrected_end = self.input.correct_offset(end);
        attributes.set_offset(corrected_start, corrected_end)?;
        let mut increment = self.state.position_increment;
        if self.first && increment == 0 {
            increment = 1;
        }
        attributes.set_position_increment(increment)?;
        attributes.set_type(TYPES[token]);
        self.first = false;
        Ok(true)
    }

    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset();
        self.scanner.reset();
        self.state.reset();
        self.first = true;
        Ok(())
    }

    fn end(&mut self, attributes: &mut Attributes) -> AnalysisResult<()> {
        default_end(attributes);
        let end = self
            .scanner
            .yychar()
            .wrapping_add(self.scanner.length() as i32);
        let final_offset = self.input.correct_offset(end);
        attributes.set_offset(final_offset, final_offset)
    }

    fn close(&mut self) -> AnalysisResult<()> {
        self.input.close()?;
        self.scanner.reset();
        Ok(())
    }

    fn set_reader(&mut self, reader: Box<dyn CharStream>) -> AnalysisResult<()> {
        self.input.set_reader(reader)
    }
}

/// `WikipediaTokenizerFactory`, which takes no arguments of its own.
pub(crate) struct WikipediaTokenizerFactory;

impl WikipediaTokenizerFactory {
    /// `WikipediaTokenizerFactory(args)`.
    pub(crate) fn construct(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn TokenizerFactory>, JavaException> {
        arguments.ensure_consumed()?;
        Ok(Box::new(Self))
    }
}

impl TokenizerFactory for WikipediaTokenizerFactory {
    fn create(&self) -> AnalysisResult<Box<dyn TokenStream>> {
        Ok(Box::new(WikipediaTokenizer::new()))
    }
}
