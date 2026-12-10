//! The multi-byte families the clean-room rewrite's second half (`WP4b`)
//! replaces. The earlier port that decoded them is deleted at cut-over
//! (process.md §5); until the replacement lands every call is
//! `unimplemented!()`.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use super::CoderResult;

/// A multi-byte decoder (cut over: not yet implemented).
pub(super) struct LegacyDecoder;

impl LegacyDecoder {
    pub(super) fn new(_name: &str, _report: bool) -> Self {
        Self
    }

    #[allow(clippy::unused_self)]
    pub(super) fn decode(
        &mut self,
        _input: &[u8],
        _read: &mut usize,
        _output: &mut [u16],
        _written: &mut usize,
        _end_of_input: bool,
    ) -> CoderResult {
        unimplemented!("WP4b: multi-byte charsets are being rewritten clean-room")
    }

    #[allow(clippy::unused_self)]
    pub(super) fn flush(&mut self, _output: &mut [u16], _written: &mut usize) -> CoderResult {
        unimplemented!("WP4b: multi-byte charsets are being rewritten clean-room")
    }

    #[allow(clippy::unused_self)]
    pub(super) fn reset(&mut self) {}
}
