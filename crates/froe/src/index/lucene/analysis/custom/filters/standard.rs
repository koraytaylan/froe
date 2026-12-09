//! `ClassicFilter` and `StandardFilter`: the classic grammar's clean-up of
//! possessives and acronyms.
//!
//! Both compare the type with `==` against `ClassicTokenizer.TOKEN_TYPES`'
//! literals. Java interns string literals, and every component that sets
//! `<APOSTROPHE>` or `<ACRONYM>` does so from a literal, so identity is
//! equality here.

use super::super::arguments::Arguments;
use super::super::error::{AnalysisResult, JavaException};
use super::super::factory::TokenFilterFactory;
use super::super::stream::{Attributes, TokenStream, delegate_to_input};
use super::super::version::Version;

/// `ClassicTokenizer.TOKEN_TYPES[APOSTROPHE]`.
const APOSTROPHE_TYPE: &str = "<APOSTROPHE>";

/// `ClassicTokenizer.TOKEN_TYPES[ACRONYM]`.
const ACRONYM_TYPE: &str = "<ACRONYM>";

/// `ClassicFilter.incrementToken`'s body after the input's token: `'s` or
/// `'S` off a possessive, the dots out of an acronym.
fn clean_up(attributes: &mut Attributes) {
    let term = &mut attributes.term;
    let length = term.len();
    if attributes.token_type == APOSTROPHE_TYPE
        && length >= 2
        && term[length - 2] == u16::from(b'\'')
        && (term[length - 1] == u16::from(b's') || term[length - 1] == u16::from(b'S'))
    {
        term.truncate(length - 2);
    } else if attributes.token_type == ACRONYM_TYPE {
        term.retain(|&unit| unit != u16::from(b'.'));
    }
}

/// `ClassicFilter`, and `StandardFilter` before 3.1 (`incrementTokenClassic`).
pub(crate) struct ClassicFilter {
    input: Box<dyn TokenStream>,
    /// `false` for `StandardFilter` from 3.1, which passes tokens through.
    classic: bool,
}

impl ClassicFilter {
    /// `new ClassicFilter(input)`.
    pub(crate) fn new(input: Box<dyn TokenStream>) -> Self {
        Self {
            input,
            classic: true,
        }
    }

    /// `new StandardFilter(version, input)`.
    pub(crate) fn standard(input: Box<dyn TokenStream>, version: Version) -> Self {
        Self {
            input,
            classic: !version.on_or_after(Version::Lucene31),
        }
    }
}

impl TokenStream for ClassicFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if !self.input.increment_token(attributes)? {
            return Ok(false);
        }
        if self.classic {
            clean_up(attributes);
        }
        Ok(true)
    }

    delegate_to_input!();
}

/// `ClassicFilterFactory` (`version` is `None`) and `StandardFilterFactory`.
pub(crate) struct ClassicFilterFactory {
    version: Option<Version>,
}

impl ClassicFilterFactory {
    /// `ClassicFilterFactory(args)`.
    pub(crate) fn classic(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        arguments.ensure_consumed()?;
        Ok(Box::new(Self { version: None }))
    }

    /// `StandardFilterFactory(args)`.
    pub(crate) fn standard(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        arguments.ensure_consumed()?;
        Ok(Box::new(Self {
            version: Some(version),
        }))
    }
}

impl TokenFilterFactory for ClassicFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        Ok(Box::new(match self.version {
            None => ClassicFilter::new(input),
            Some(version) => ClassicFilter::standard(input, version),
        }))
    }
}
