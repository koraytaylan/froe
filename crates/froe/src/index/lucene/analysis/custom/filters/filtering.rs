//! `FilteringTokenFilter`: the base of the filters that drop tokens, and
//! the position bookkeeping they share.
//!
//! A dropped token's position increment is carried by the next kept one,
//! and by `end()` when nothing follows — unless position increments are
//! disabled, which only a match version before 4.4 may ask for; then the
//! first kept token's zero increment becomes one and nothing is carried.

use super::super::error::{AnalysisResult, JavaException};
use super::super::stream::{Attributes, TokenStream};
use super::super::version::Version;

/// What decides whether a token stays.
pub(crate) trait Accept {
    /// `accept()`, over the current token.
    fn accept(&mut self, attributes: &Attributes) -> AnalysisResult<bool>;

    /// State to clear on `reset()`, beyond the base's.
    fn reset(&mut self) {}
}

/// `FilteringTokenFilter.checkPositionIncrement`.
pub(crate) fn check_position_increments(
    version: Version,
    enabled: bool,
) -> Result<(), JavaException> {
    if !enabled && version.on_or_after(Version::Lucene44) {
        return Err(JavaException::illegal_argument(
            "enablePositionIncrements=false is not supported anymore as of Lucene 4.4 as it can create broken token streams",
        ));
    }
    Ok(())
}

/// `FilteringTokenFilter` around an [`Accept`].
pub(crate) struct FilteringTokenFilter<Rule: Accept> {
    input: Box<dyn TokenStream>,
    rule: Rule,
    enable_position_increments: bool,
    first: bool,
    skipped_positions: i32,
}

impl<Rule: Accept> FilteringTokenFilter<Rule> {
    /// A filter over `input`, with increments enabled.
    pub(crate) fn new(input: Box<dyn TokenStream>, rule: Rule) -> Self {
        Self {
            input,
            rule,
            enable_position_increments: true,
            first: true,
            skipped_positions: 0,
        }
    }

    /// `setEnablePositionIncrements`, refused from 4.4 on.
    pub(crate) fn with_position_increments(
        mut self,
        version: Version,
        enabled: bool,
    ) -> AnalysisResult<Self> {
        check_position_increments(version, enabled)?;
        self.enable_position_increments = enabled;
        Ok(self)
    }
}

impl<Rule: Accept> TokenStream for FilteringTokenFilter<Rule> {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if self.enable_position_increments {
            self.skipped_positions = 0;
            while self.input.increment_token(attributes)? {
                if self.rule.accept(attributes)? {
                    if self.skipped_positions != 0 {
                        attributes.set_position_increment(
                            attributes
                                .position_increment
                                .wrapping_add(self.skipped_positions),
                        )?;
                    }
                    return Ok(true);
                }
                self.skipped_positions = self
                    .skipped_positions
                    .wrapping_add(attributes.position_increment);
            }
        } else {
            while self.input.increment_token(attributes)? {
                if self.rule.accept(attributes)? {
                    if self.first {
                        if attributes.position_increment == 0 {
                            attributes.position_increment = 1;
                        }
                        self.first = false;
                    }
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset()?;
        self.first = true;
        self.skipped_positions = 0;
        self.rule.reset();
        Ok(())
    }

    fn end(&mut self, attributes: &mut Attributes) -> AnalysisResult<()> {
        self.input.end(attributes)?;
        if self.enable_position_increments {
            attributes.set_position_increment(
                attributes
                    .position_increment
                    .wrapping_add(self.skipped_positions),
            )?;
        }
        Ok(())
    }

    fn close(&mut self) -> AnalysisResult<()> {
        self.input.close()
    }

    fn set_reader(
        &mut self,
        reader: Box<dyn super::super::reader::CharStream>,
    ) -> AnalysisResult<()> {
        self.input.set_reader(reader)
    }
}
