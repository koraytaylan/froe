//! `StandardTokenizer`, `ClassicTokenizer` and `UAX29URLEmailTokenizer`:
//! one tokenizer body over the `JFlex` scanner its match version selects.
//!
//! The three Java classes share their whole body — skip a match longer than
//! `maxTokenLength` (counting the skipped positions into the next token's
//! increment and `end()`'s), correct the offsets of what is kept, map the
//! scanner's token number to a type — and differ only in the scanner and
//! the type table, so the port has one tokenizer and a table per grammar.

mod wikipedia;

pub(crate) use wikipedia::WikipediaTokenizerFactory;

use super::super::arguments::Arguments;
use super::super::error::{AnalysisResult, JavaException};
use super::super::factory::TokenizerFactory;
use super::super::jflex::{Grammar, Scan, Scanner};
use super::super::reader::CharStream;
use super::super::stream::{Attributes, TokenStream, TokenizerInput, default_end};
use super::super::version::Version;

/// `StandardAnalyzer.DEFAULT_MAX_TOKEN_LENGTH`.
pub(crate) const DEFAULT_MAX_TOKEN_LENGTH: i32 = 255;

/// `StandardTokenizer.TOKEN_TYPES` (which `ClassicTokenizer`'s equals).
pub(crate) const STANDARD_TYPES: [&str; 14] = [
    "<ALPHANUM>",
    "<APOSTROPHE>",
    "<ACRONYM>",
    "<COMPANY>",
    "<EMAIL>",
    "<HOST>",
    "<NUM>",
    "<CJ>",
    "<ACRONYM_DEP>",
    "<SOUTHEAST_ASIAN>",
    "<IDEOGRAPHIC>",
    "<HIRAGANA>",
    "<KATAKANA>",
    "<HANGUL>",
];

/// `UAX29URLEmailTokenizer.TOKEN_TYPES`.
const URL_EMAIL_TYPES: [&str; 9] = [
    "<ALPHANUM>",
    "<NUM>",
    "<SOUTHEAST_ASIAN>",
    "<IDEOGRAPHIC>",
    "<HIRAGANA>",
    "<KATAKANA>",
    "<HANGUL>",
    "<URL>",
    "<EMAIL>",
];

/// `StandardTokenizer.ACRONYM_DEP`, which the tokenizer reports as `HOST`
/// without its trailing dot.
const ACRONYM_DEP: usize = 8;

/// `StandardTokenizer.HOST`.
const HOST: usize = 5;

/// What a rule's action ends with.
#[derive(Clone, Copy)]
enum Outcome {
    /// Nothing: scan on.
    Skip,
    /// `return` this token number.
    Token(usize),
    /// `yypushback(yylength())`: scan the same text again, in the state
    /// just entered.
    Rescan,
}

/// One generated action of the tokenizer grammars, as the order of its
/// steps: a fixed `yypushback`, a fixed-base-length trim, a `yybegin`,
/// then the outcome.
#[derive(Clone, Copy)]
struct Rule {
    push_back: usize,
    keep: Option<usize>,
    begin: Option<usize>,
    outcome: Outcome,
}

const fn rule(outcome: Outcome) -> Rule {
    Rule {
        push_back: 0,
        keep: None,
        begin: None,
        outcome,
    }
}

const fn initial(outcome: Outcome) -> Rule {
    Rule {
        push_back: 0,
        keep: None,
        begin: Some(0),
        outcome,
    }
}

/// `StandardTokenizerImpl{31,34,40,}`: skip, then `WORD_TYPE`, `NUMERIC_TYPE`,
/// `KATAKANA_TYPE`, `SOUTH_EAST_ASIAN_TYPE`, `IDEOGRAPHIC_TYPE`,
/// `HIRAGANA_TYPE`, `HANGUL_TYPE` as `StandardTokenizer` numbers them.
const STANDARD_RULES: [Rule; 8] = [
    rule(Outcome::Skip),
    rule(Outcome::Token(0)),
    rule(Outcome::Token(6)),
    rule(Outcome::Token(12)),
    rule(Outcome::Token(9)),
    rule(Outcome::Token(10)),
    rule(Outcome::Token(11)),
    rule(Outcome::Token(13)),
];

/// `ClassicTokenizerImpl`: skip, `ALPHANUM`, `CJ`, `HOST`, `NUM`,
/// `APOSTROPHE`, `COMPANY`, `ACRONYM_DEP`, `ACRONYM`, `EMAIL`.
const CLASSIC_RULES: [Rule; 10] = [
    rule(Outcome::Skip),
    rule(Outcome::Token(0)),
    rule(Outcome::Token(7)),
    rule(Outcome::Token(5)),
    rule(Outcome::Token(6)),
    rule(Outcome::Token(1)),
    rule(Outcome::Token(3)),
    rule(Outcome::Token(8)),
    rule(Outcome::Token(2)),
    rule(Outcome::Token(4)),
];

/// `UAX29URLEmailTokenizerImpl{31,34,36,40}`: the standard rules in
/// `UAX29URLEmailTokenizer`'s numbering, `EMAIL_TYPE`, `URL_TYPE`, and
/// (from 3.6) a word matched with a six-unit base and a lookahead.
const URL_EMAIL_40_RULES: [Rule; 11] = [
    rule(Outcome::Skip),
    rule(Outcome::Token(0)),
    rule(Outcome::Token(1)),
    rule(Outcome::Token(5)),
    rule(Outcome::Token(2)),
    rule(Outcome::Token(3)),
    rule(Outcome::Token(4)),
    rule(Outcome::Token(6)),
    rule(Outcome::Token(8)),
    rule(Outcome::Token(7)),
    Rule {
        push_back: 0,
        keep: Some(6),
        begin: None,
        outcome: Outcome::Token(0),
    },
];

/// `UAX29URLEmailTokenizerImpl` (4.7), whose actions return to `YYINITIAL`
/// and which avoids a bad URL by rescanning in `AVOID_BAD_URL`.
const URL_EMAIL_RULES: [Rule; 14] = [
    initial(Outcome::Skip),
    initial(Outcome::Token(0)),
    initial(Outcome::Token(1)),
    initial(Outcome::Token(5)),
    initial(Outcome::Token(2)),
    initial(Outcome::Token(3)),
    initial(Outcome::Token(4)),
    initial(Outcome::Token(6)),
    initial(Outcome::Token(8)),
    rule(Outcome::Token(7)),
    Rule {
        push_back: 1,
        keep: None,
        begin: Some(0),
        outcome: Outcome::Token(7),
    },
    Rule {
        push_back: 1,
        keep: None,
        begin: Some(2),
        outcome: Outcome::Rescan,
    },
    initial(Outcome::Token(7)),
    Rule {
        push_back: 0,
        keep: Some(6),
        begin: Some(0),
        outcome: Outcome::Token(0),
    },
];

/// Which of the three Java tokenizers, which fixes the scanners and types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// `StandardTokenizer`.
    Standard,
    /// `ClassicTokenizer`.
    Classic,
    /// `UAX29URLEmailTokenizer`.
    UrlEmail,
}

impl Kind {
    /// The scanner the tokenizer's `init` / `getScannerFor` picks.
    fn grammar(self, version: Version) -> Grammar {
        match self {
            Self::Standard => standard_grammar(version),
            Self::Classic => Grammar::Classic,
            Self::UrlEmail => url_email_grammar(version),
        }
    }
}

fn standard_grammar(version: Version) -> Grammar {
    if version.on_or_after(Version::Lucene47) {
        Grammar::Standard
    } else if version.on_or_after(Version::Lucene40) {
        Grammar::Standard40
    } else if version.on_or_after(Version::Lucene34) {
        Grammar::Standard34
    } else if version.on_or_after(Version::Lucene31) {
        Grammar::Standard31
    } else {
        Grammar::Classic
    }
}

fn url_email_grammar(version: Version) -> Grammar {
    if version.on_or_after(Version::Lucene47) {
        Grammar::UrlEmail
    } else if version.on_or_after(Version::Lucene40) {
        Grammar::UrlEmail40
    } else if version.on_or_after(Version::Lucene36) {
        Grammar::UrlEmail36
    } else if version.on_or_after(Version::Lucene34) {
        Grammar::UrlEmail34
    } else {
        Grammar::UrlEmail31
    }
}

/// A grammar's actions, by action number from 1.
fn rules_of(grammar: Grammar) -> &'static [Rule] {
    match grammar {
        Grammar::Classic => &CLASSIC_RULES,
        Grammar::UrlEmail31 | Grammar::UrlEmail34 => &URL_EMAIL_40_RULES[..10],
        Grammar::UrlEmail36 | Grammar::UrlEmail40 => &URL_EMAIL_40_RULES,
        Grammar::UrlEmail => &URL_EMAIL_RULES,
        _ => &STANDARD_RULES,
    }
}

/// The three tokenizers' shared body.
pub(crate) struct GrammarTokenizer {
    input: TokenizerInput,
    scanner: Scanner,
    rules: &'static [Rule],
    types: &'static [&'static str],
    /// Whether the scanner's `ACRONYM_DEP` is the `StandardTokenizer`
    /// numbering's, which `ClassicTokenizerImpl` (used by both) returns.
    acronym_dep: bool,
    max_token_length: i32,
    skipped_positions: i32,
}

/// `new StandardTokenizer(version, reader)` with `setMaxTokenLength`.
pub(crate) fn standard_tokenizer(version: Version, max_token_length: i32) -> GrammarTokenizer {
    GrammarTokenizer::new(Kind::Standard, version, max_token_length)
}

/// `new ClassicTokenizer(version, reader)` with `setMaxTokenLength`.
pub(crate) fn classic_tokenizer(version: Version, max_token_length: i32) -> GrammarTokenizer {
    GrammarTokenizer::new(Kind::Classic, version, max_token_length)
}

/// `new UAX29URLEmailTokenizer(version, reader)` with `setMaxTokenLength`.
pub(crate) fn url_email_tokenizer(version: Version, max_token_length: i32) -> GrammarTokenizer {
    GrammarTokenizer::new(Kind::UrlEmail, version, max_token_length)
}

impl GrammarTokenizer {
    fn new(kind: Kind, version: Version, max_token_length: i32) -> Self {
        let grammar = kind.grammar(version);
        let (types, acronym_dep): (&[&str], bool) = match kind {
            Kind::UrlEmail => (&URL_EMAIL_TYPES, false),
            Kind::Standard | Kind::Classic => (&STANDARD_TYPES, true),
        };
        Self {
            input: TokenizerInput::default(),
            scanner: Scanner::new(grammar),
            rules: rules_of(grammar),
            types,
            acronym_dep,
            max_token_length,
            skipped_positions: 0,
        }
    }

    /// `scanner.getNextToken()`: the next token number, or `None` at the end.
    fn next_token(&mut self) -> AnalysisResult<Option<usize>> {
        loop {
            let action = match self.scanner.next_match(&mut self.input)? {
                Scan::EndOfInput => return Ok(None),
                Scan::Action(action) => action,
            };
            let rule = self.rules[action as usize - 1];
            self.scanner.push_back(rule.push_back);
            if let Some(length) = rule.keep {
                self.scanner.keep(length);
            }
            if let Some(state) = rule.begin {
                self.scanner.begin(state);
            }
            match rule.outcome {
                Outcome::Token(token) => return Ok(Some(token)),
                Outcome::Rescan => self.scanner.push_back(self.scanner.length()),
                Outcome::Skip => {}
            }
        }
    }
}

impl TokenStream for GrammarTokenizer {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        attributes.clear();
        self.skipped_positions = 0;
        loop {
            let Some(token) = self.next_token()? else {
                return Ok(false);
            };
            if (self.scanner.length() as i64) > i64::from(self.max_token_length) {
                self.skipped_positions += 1;
                continue;
            }
            attributes.position_increment = self.skipped_positions + 1;
            attributes.term.clear();
            attributes.term.extend_from_slice(self.scanner.text());
            let start = self.scanner.yychar();
            let end = start.wrapping_add(attributes.term.len() as i32);
            let corrected_start = self.input.correct_offset(start);
            let corrected_end = self.input.correct_offset(end);
            attributes.set_offset(corrected_start, corrected_end)?;
            if self.acronym_dep && token == ACRONYM_DEP {
                attributes.set_type(self.types[HOST]);
                attributes.term.pop();
            } else {
                attributes.set_type(self.types[token]);
            }
            return Ok(true);
        }
    }

    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset();
        self.scanner.reset();
        self.skipped_positions = 0;
        Ok(())
    }

    fn end(&mut self, attributes: &mut Attributes) -> AnalysisResult<()> {
        default_end(attributes);
        let end = self
            .scanner
            .yychar()
            .wrapping_add(self.scanner.length() as i32);
        let final_offset = self.input.correct_offset(end);
        attributes.set_offset(final_offset, final_offset)?;
        attributes.position_increment += self.skipped_positions;
        Ok(())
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

/// `StandardTokenizerFactory`, `ClassicTokenizerFactory` and
/// `UAX29URLEmailTokenizerFactory`: `maxTokenLength`, default 255.
pub(crate) struct GrammarTokenizerFactory {
    kind: Kind,
    version: Version,
    max_token_length: i32,
}

impl GrammarTokenizerFactory {
    fn construct(
        kind: Kind,
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenizerFactory>, JavaException> {
        let max_token_length = arguments.get_int("maxTokenLength", DEFAULT_MAX_TOKEN_LENGTH)?;
        arguments.ensure_consumed()?;
        Ok(Box::new(Self {
            kind,
            version,
            max_token_length,
        }))
    }

    /// `StandardTokenizerFactory(args)`.
    pub(crate) fn standard(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenizerFactory>, JavaException> {
        Self::construct(Kind::Standard, arguments, version)
    }

    /// `ClassicTokenizerFactory(args)`.
    pub(crate) fn classic(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenizerFactory>, JavaException> {
        Self::construct(Kind::Classic, arguments, version)
    }

    /// `UAX29URLEmailTokenizerFactory(args)`.
    pub(crate) fn url_email(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenizerFactory>, JavaException> {
        Self::construct(Kind::UrlEmail, arguments, version)
    }
}

impl TokenizerFactory for GrammarTokenizerFactory {
    fn create(&self) -> AnalysisResult<Box<dyn TokenStream>> {
        let tokenizer = match self.kind {
            Kind::Standard => standard_tokenizer,
            Kind::Classic => classic_tokenizer,
            Kind::UrlEmail => url_email_tokenizer,
        };
        Ok(Box::new(tokenizer(self.version, self.max_token_length)))
    }
}
