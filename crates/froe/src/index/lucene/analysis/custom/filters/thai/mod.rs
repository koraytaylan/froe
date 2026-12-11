//! `org.apache.lucene.analysis.th`: `ThaiWordFilter` and its factory
//! (Lucene 4.7.2), over the image's Thai word `BreakIterator`
//! ([`crate::java::BreakIterator`]).

use std::sync::OnceLock;

use super::super::arguments::Arguments;
use super::super::error::{AnalysisResult, JavaException};
use super::super::factory::TokenFilterFactory;
use super::super::stream::{Attributes, TokenStream, delegate_to_input_except_reset};
use super::super::version::Version;
use super::core::LowerCaseFilter;
use crate::java::BreakIterator;

/// `BreakIterator.DONE`.
const DONE: i32 = BreakIterator::DONE;

/// `BreakIterator.getWordInstance(new Locale("th"))` after `setText(text)`:
/// the image's dictionary-based Thai iterator, modelled once in the
/// crate (`crate::java::break_iterator`). Both `ThaiWordFilter` ports — this pull-model one and
/// `language::thai`'s stream one — split through it.
pub(crate) struct ThaiWordBreaker {
    breaker: BreakIterator,
}

impl ThaiWordBreaker {
    /// `BreakIterator.DONE`.
    pub(crate) const DONE: i32 = DONE;

    /// The Thai iterator over `text`, or `None` when `DBBI_AVAILABLE` is
    /// false — which, over the word list embedded here, it never is.
    pub(crate) fn new(text: &[u16]) -> Option<Self> {
        dbbi_available().then(|| Self {
            breaker: BreakIterator::thai_words(text),
        })
    }

    /// `next()`: the next boundary, or [`Self::DONE`].
    pub(crate) fn next(&mut self) -> i32 {
        self.breaker.next()
    }

    /// `current()`.
    pub(crate) fn current(&self) -> i32 {
        self.breaker.current()
    }
}

/// `ThaiWordFilter.DBBI_AVAILABLE`: the prototype iterator, given
/// "ภาษาไทย", reports a boundary at 4. Evaluated once, as the class's
/// static initializer is.
fn dbbi_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let text: Vec<u16> = "ภาษาไทย".encode_utf16().collect();
        BreakIterator::thai_words(&text).is_boundary(4)
    })
}

/// `ThaiWordFilter`: splits each token whose first unit is in the Thai
/// block into the words the break iterator finds.
pub(crate) struct ThaiWordFilter {
    input: Box<dyn TokenStream>,
    breaker: BreakIterator,
    handle_position_increments: bool,
    cloned_token: Option<Attributes>,
    has_more_tokens_in_clone: bool,
    has_illegal_offsets: bool,
}

impl ThaiWordFilter {
    /// `new ThaiWordFilter(matchVersion, input)`: before 3.1 the input is
    /// lower-cased first and split words keep the token's position
    /// increment; throws `UnsupportedOperationException` without a
    /// working Thai dictionary iterator.
    pub(crate) fn new(
        input: Box<dyn TokenStream>,
        version: Version,
    ) -> Result<Self, JavaException> {
        let input: Box<dyn TokenStream> = if version.on_or_after(Version::Lucene31) {
            input
        } else {
            Box::new(LowerCaseFilter::new(input, version))
        };
        if !dbbi_available() {
            return Err(JavaException::unsupported_operation(
                "This JRE does not have support for Thai segmentation",
            ));
        }
        Ok(Self {
            input,
            breaker: BreakIterator::thai_words(&[]),
            handle_position_increments: version.on_or_after(Version::Lucene31),
            cloned_token: None,
            has_more_tokens_in_clone: false,
            has_illegal_offsets: false,
        })
    }

    /// Restores the cloned token, then narrows it to `start..end` of its
    /// term.
    fn emit(&self, attributes: &mut Attributes, start: i32, end: i32) -> AnalysisResult<()> {
        let Some(cloned) = &self.cloned_token else {
            return Ok(());
        };
        attributes.restore(cloned.clone());
        *attributes.term = cloned.term[start as usize..end as usize].to_vec();
        if self.has_illegal_offsets {
            attributes.set_offset(cloned.start_offset, cloned.end_offset)?;
        } else {
            attributes.set_offset(cloned.start_offset + start, cloned.start_offset + end)?;
        }
        Ok(())
    }
}

impl TokenStream for ThaiWordFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if self.has_more_tokens_in_clone {
            let start = self.breaker.current();
            let end = self.breaker.next();
            if end != DONE {
                self.emit(attributes, start, end)?;
                if self.handle_position_increments {
                    attributes.position_increment = 1;
                }
                return Ok(true);
            }
            self.has_more_tokens_in_clone = false;
        }

        if !self.input.increment_token(attributes)? {
            return Ok(false);
        }
        if !attributes
            .term
            .first()
            .is_some_and(|&unit| (0x0E00..=0x0E7F).contains(&unit))
        {
            return Ok(true);
        }

        self.has_more_tokens_in_clone = true;
        self.has_illegal_offsets = i64::from(attributes.end_offset)
            - i64::from(attributes.start_offset)
            != attributes.term.len() as i64;
        let cloned = attributes.clone();
        self.breaker.set_text(&cloned.term);
        self.cloned_token = Some(cloned);
        let end = self.breaker.next();
        if end != DONE {
            // The first word keeps the token's position increment.
            let start_offset = attributes.start_offset;
            attributes.term.truncate(end as usize);
            if self.has_illegal_offsets {
                let end_offset = attributes.end_offset;
                attributes.set_offset(start_offset, end_offset)?;
            } else {
                attributes.set_offset(start_offset, start_offset + end)?;
            }
            return Ok(true);
        }
        Ok(false)
    }

    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset()?;
        self.has_more_tokens_in_clone = false;
        self.cloned_token = None;
        Ok(())
    }

    delegate_to_input_except_reset!();
}

/// `ThaiWordFilterFactory`: requires `luceneMatchVersion`, takes no other
/// parameter.
pub(crate) struct ThaiWordFilterFactory {
    version: Version,
}

impl ThaiWordFilterFactory {
    pub(crate) fn construct(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        arguments.ensure_consumed()?;
        Ok(Box::new(Self { version }))
    }
}

impl TokenFilterFactory for ThaiWordFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        Ok(Box::new(ThaiWordFilter::new(input, self.version)?))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn thai_word_filter_matches_the_image() {
        super::super::super::tests::assert_family("thai");
    }
}
