//! The multi-byte families the clean-room rewrite's second half (`WP4b`)
//! replaces, until then decoded by the earlier port
//! (`crate::java_charset_legacy`). It is used as a black box through its
//! `CharsetDecoder` alone — `decode(in, out, endOfInput)`, `flush`,
//! `reset` over byte and character windows — which follows the same
//! `CharsetDecoder` contract as [`super::decoder::CharsetDecoder`],
//! error action included.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use super::CoderResult;
use crate::java_charset_legacy as earlier;

/// An earlier-port decoder.
pub(super) struct LegacyDecoder(earlier::CharsetDecoder);

impl LegacyDecoder {
    /// A fresh decoder for the charset `name`, reporting when `report`.
    ///
    /// # Panics
    ///
    /// If the earlier port lacks the charset: it has every one of the
    /// image's.
    pub(super) fn new(name: &str, report: bool) -> Self {
        let charset = earlier::Charset::for_name(name)
            .unwrap_or_else(|| panic!("the earlier charset port has no {name}"));
        Self(if report {
            charset.new_reporting_decoder()
        } else {
            charset.new_decoder()
        })
    }

    pub(super) fn decode(
        &mut self,
        input: &[u8],
        read: &mut usize,
        output: &mut [u16],
        written: &mut usize,
        end_of_input: bool,
    ) -> CoderResult {
        let mut bytes = earlier::ByteBuf {
            array: input,
            position: *read,
            limit: input.len(),
        };
        let limit = output.len();
        let mut chars = earlier::CharBuf {
            array: output,
            position: *written,
            limit,
        };
        let result = self.0.decode(&mut bytes, &mut chars, end_of_input);
        *read = bytes.position;
        *written = chars.position;
        convert(result)
    }

    pub(super) fn flush(&mut self, output: &mut [u16], written: &mut usize) -> CoderResult {
        let limit = output.len();
        let mut chars = earlier::CharBuf {
            array: output,
            position: *written,
            limit,
        };
        let result = self.0.flush(&mut chars);
        *written = chars.position;
        convert(result)
    }

    pub(super) fn reset(&mut self) {
        self.0.reset();
    }
}

fn convert(result: earlier::CoderResult) -> CoderResult {
    match result {
        earlier::CoderResult::Underflow => CoderResult::Underflow,
        earlier::CoderResult::Overflow => CoderResult::Overflow,
        earlier::CoderResult::Malformed(length) => CoderResult::Malformed(length),
        earlier::CoderResult::Unmappable(length) => CoderResult::Unmappable(length),
    }
}
