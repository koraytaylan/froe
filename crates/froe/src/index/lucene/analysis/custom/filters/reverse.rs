//! `ReverseStringFilter` (`analysis/reverse/` of Lucene 4.7.2): reverses
//! each term, unit by unit before 3.1 and keeping surrogate pairs whole
//! from 3.1 on (Harmony's `AbstractStringBuilder.reverse0`, quirks and all).

use super::super::arguments::Arguments;
use super::super::error::{AnalysisResult, JavaException};
use super::super::factory::TokenFilterFactory;
use super::super::stream::{Attributes, TokenStream, delegate_to_input};
use super::super::version::Version;

/// `Character.isSurrogatePair(high, low)`.
fn is_surrogate_pair(high: u16, low: u16) -> bool {
    (0xd800..0xdc00).contains(&high) && (0xdc00..0xe000).contains(&low)
}

/// `reverseUnicode3`: a plain reversal of the units.
fn reverse_units(buffer: &mut [u16]) {
    buffer.reverse();
}

/// The cursor state of `reverse(version, buffer, start, len)`.
struct Reversal {
    front_high: u16,
    end_low: u16,
    allow_front_surrogate: bool,
    allow_end_surrogate: bool,
}

/// `ReverseStringFilter.reverse(matchVersion, buffer, 0, len)`.
pub(crate) fn reverse(version: Version, buffer: &mut [u16]) {
    if !version.on_or_after(Version::Lucene31) {
        reverse_units(buffer);
        return;
    }
    let length = buffer.len();
    if length < 2 {
        return;
    }
    let mut end = length - 1;
    let mut state = Reversal {
        front_high: buffer[0],
        end_low: buffer[end],
        allow_front_surrogate: true,
        allow_end_surrogate: true,
    };
    let middle = length >> 1;
    let mut at = 0;
    while at < middle {
        let front_low = buffer[at + 1];
        let end_high = buffer[end - 1];
        let surrogate_at_front =
            state.allow_front_surrogate && is_surrogate_pair(state.front_high, front_low);
        if surrogate_at_front && length < 3 {
            return;
        }
        let surrogate_at_end =
            state.allow_end_surrogate && is_surrogate_pair(end_high, state.end_low);
        state.allow_front_surrogate = true;
        state.allow_end_surrogate = true;
        if surrogate_at_front == surrogate_at_end {
            if surrogate_at_front {
                buffer[end] = front_low;
                end -= 1;
                buffer[end] = state.front_high;
                buffer[at] = end_high;
                at += 1;
                buffer[at] = state.end_low;
                state.front_high = buffer[at + 1];
                state.end_low = buffer[end - 1];
            } else {
                buffer[end] = state.front_high;
                buffer[at] = state.end_low;
                state.front_high = front_low;
                state.end_low = end_high;
            }
        } else if surrogate_at_front {
            buffer[end] = front_low;
            buffer[at] = state.end_low;
            state.end_low = end_high;
            state.allow_front_surrogate = false;
        } else {
            buffer[end] = state.front_high;
            buffer[at] = end_high;
            state.front_high = front_low;
            state.allow_end_surrogate = false;
        }
        at += 1;
        end -= 1;
    }
    if length & 1 == 1 && !(state.allow_front_surrogate && state.allow_end_surrogate) {
        buffer[end] = if state.allow_front_surrogate {
            state.end_low
        } else {
            state.front_high
        };
    }
}

/// `ReverseStringFilter`, with the factory's `NOMARKER`.
pub(crate) struct ReverseStringFilter {
    input: Box<dyn TokenStream>,
    version: Version,
}

impl ReverseStringFilter {
    /// `new ReverseStringFilter(matchVersion, input)`.
    pub(crate) fn new(input: Box<dyn TokenStream>, version: Version) -> Self {
        Self { input, version }
    }
}

impl TokenStream for ReverseStringFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if !self.input.increment_token(attributes)? {
            return Ok(false);
        }
        reverse(self.version, &mut attributes.term);
        Ok(true)
    }

    delegate_to_input!();
}

/// `ReverseStringFilterFactory`.
pub(crate) struct ReverseStringFilterFactory {
    version: Version,
}

impl ReverseStringFilterFactory {
    /// `ReverseStringFilterFactory(args)`: no parameters.
    pub(crate) fn construct(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        arguments.ensure_consumed()?;
        Ok(Box::new(Self { version }))
    }
}

impl TokenFilterFactory for ReverseStringFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        Ok(Box::new(ReverseStringFilter::new(input, self.version)))
    }
}
