//! `PersianCharFilter` (`analysis/fa/` of Lucene 4.7.2): the zero-width
//! non-joiner U+200C reads as a space. Lengths never change, so it corrects
//! nothing of its own.

use super::super::arguments::Arguments;
use super::super::error::{AnalysisResult, JavaException};
use super::super::factory::CharFilterFactory;
use super::super::reader::{CharStream, chain_correction};
use super::super::version::Version;

/// `PersianCharFilter`.
pub(crate) struct PersianCharFilter {
    input: Box<dyn CharStream>,
}

impl PersianCharFilter {
    /// `new PersianCharFilter(input)`.
    pub(crate) fn new(input: Box<dyn CharStream>) -> Self {
        Self { input }
    }
}

impl CharStream for PersianCharFilter {
    fn read(&mut self, buffer: &mut [u16]) -> AnalysisResult<Option<usize>> {
        let read = self.input.read(buffer)?;
        if let Some(count) = read {
            for unit in &mut buffer[..count] {
                if *unit == 0x200c {
                    *unit = u16::from(b' ');
                }
            }
        }
        Ok(read)
    }

    fn correct_offset(&self, offset: i32) -> i32 {
        chain_correction(offset, self.input.as_ref())
    }

    fn close(&mut self) -> AnalysisResult<()> {
        self.input.close()
    }
}

/// `PersianCharFilterFactory`.
pub(crate) struct PersianCharFilterFactory;

impl PersianCharFilterFactory {
    /// `PersianCharFilterFactory(args)`: no parameters.
    pub(crate) fn construct(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn CharFilterFactory>, JavaException> {
        arguments.ensure_consumed()?;
        Ok(Box::new(Self))
    }
}

impl CharFilterFactory for PersianCharFilterFactory {
    fn create(&self, input: Box<dyn CharStream>) -> AnalysisResult<Box<dyn CharStream>> {
        Ok(Box::new(PersianCharFilter::new(input)))
    }
}
