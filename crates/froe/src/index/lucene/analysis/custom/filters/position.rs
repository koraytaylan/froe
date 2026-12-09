//! `PositionFilter` (`analysis/position/` of Lucene 4.7.2): every token
//! after the first gets a fixed position increment. Its factory refuses
//! match versions from 4.4 on.

use super::super::arguments::Arguments;
use super::super::error::{AnalysisResult, JavaException};
use super::super::factory::TokenFilterFactory;
use super::super::stream::{Attributes, TokenStream, delegate_to_input_except_reset};
use super::super::version::Version;

/// `PositionFilter`.
pub(crate) struct PositionFilter {
    input: Box<dyn TokenStream>,
    position_increment: i32,
    first_token_positioned: bool,
}

impl TokenStream for PositionFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if !self.input.increment_token(attributes)? {
            return Ok(false);
        }
        if self.first_token_positioned {
            attributes.set_position_increment(self.position_increment)?;
        } else {
            self.first_token_positioned = true;
        }
        Ok(true)
    }

    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset()?;
        self.first_token_positioned = false;
        Ok(())
    }

    delegate_to_input_except_reset!();
}

/// `PositionFilterFactory`.
pub(crate) struct PositionFilterFactory {
    position_increment: i32,
}

impl PositionFilterFactory {
    /// `PositionFilterFactory(args)`: the parameters are read and checked
    /// before the version is refused.
    pub(crate) fn construct(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        let position_increment = arguments.get_int("positionIncrement", 0)?;
        arguments.ensure_consumed()?;
        if version.on_or_after(Version::Lucene44) {
            return Err(JavaException::illegal_argument(
                "PositionFilter is deprecated as of Lucene 4.4. You should either fix your code to not use it or use Lucene 4.3 version compatibility",
            ));
        }
        Ok(Box::new(Self { position_increment }))
    }
}

impl TokenFilterFactory for PositionFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        if self.position_increment < 0 {
            return Err(
                JavaException::illegal_argument("positionIncrement may not be negative").into(),
            );
        }
        Ok(Box::new(PositionFilter {
            input,
            position_increment: self.position_increment,
            first_token_positioned: false,
        }))
    }
}
