//! `CharsetDecoder.decode(ByteBuffer)`: a whole input decoded at once, as
//! Tika's parsers decode the bytes they hold (`new String(bytes, charset)`,
//! `charset.decode(buffer)`), with both coding error actions `REPLACE`.
//!
//! Unlike `InputStreamReader` (`super::stream`) the decoder sees the whole
//! input in one `decode(in, out, true)` call, then `flush`, so no decoder's
//! answer depends on a buffer cut, and `ISCII91`'s held character is
//! written by its `implFlush` rather than dropped by a reset.

use super::{ByteBuf, CharBuf, Charset, CoderResult};

impl Charset {
    /// `newDecoder().onMalformedInput(REPLACE).onUnmappableCharacter(
    /// REPLACE).decode(ByteBuffer.wrap(bytes))`.
    ///
    /// The output buffer starts at `bytes.len()` characters and grows to
    /// `2n + 1` on overflow as Java's does; Java starts it at
    /// `averageCharsPerByte()` times the length instead, which only decides
    /// how often it grows, never what is decoded, since every decoder
    /// stops on overflow where it can resume.
    #[must_use]
    pub fn decode_complete(self, bytes: &[u8]) -> Vec<u16> {
        if bytes.is_empty() {
            return Vec::new();
        }
        let mut decoder = self.new_decoder();
        let mut input = ByteBuf {
            array: bytes,
            position: 0,
            limit: bytes.len(),
        };
        let mut out = vec![0_u16; bytes.len()];
        let mut written = 0;
        loop {
            let mut output = CharBuf {
                array: &mut out,
                position: written,
                limit: 0,
            };
            output.limit = output.array.len();
            let mut result = if input.has_remaining() {
                decoder.decode(&mut input, &mut output, true)
            } else {
                CoderResult::Underflow
            };
            if result == CoderResult::Underflow {
                result = decoder.flush(&mut output);
            }
            written = output.position;
            match result {
                CoderResult::Underflow => break,
                CoderResult::Overflow => out.resize(out.len() * 2 + 1, 0),
                CoderResult::Malformed(_) | CoderResult::Unmappable(_) => {
                    unreachable!("REPLACE never reports an error")
                }
            }
        }
        out.truncate(written);
        out
    }
}

/// The image's JDK charsets as Tika's parsers use them: the production
/// [`crate::tika::JavaCharsets`].
#[derive(Clone, Copy, Debug, Default)]
pub struct JdkCharsets;

impl crate::tika::JavaCharsets for JdkCharsets {
    /// [`Charset::decode_complete`] with the charset `name` resolves to
    /// (`Charset.forName`: a canonical name or an alias, ASCII case
    /// ignored); `None` only for a name no charset of the image has.
    fn decode(&self, name: &str, bytes: &[u8]) -> Option<Vec<u16>> {
        Charset::for_name(name).map(|charset| charset.decode_complete(bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::JdkCharsets;
    use crate::java_charset_legacy::Charset;
    use crate::tika::JavaCharsets;

    fn decode(name: &str, bytes: &[u8]) -> Vec<u16> {
        JdkCharsets
            .decode(name, bytes)
            .expect("a charset of the image")
    }

    #[test]
    fn replaces_malformed_input_and_a_truncated_end() {
        assert_eq!(
            decode("UTF-8", b"a\xffb\xe2\x82"),
            [0x61, 0xfffd, 0x62, 0xfffd]
        );
        assert_eq!(decode("Shift_JIS", &[0x82, 0xa0, 0x82]), [0x3042, 0xfffd]);
    }

    #[test]
    fn resolves_aliases_and_refuses_unknown_names() {
        assert_eq!(decode("latin1", &[0xe9]), [0xe9]);
        assert_eq!(JdkCharsets.decode("no-such-charset", b"a"), None);
    }

    #[test]
    fn flushes_the_character_iscii91_holds_back() {
        // A candrabindu waits for a nukta; `InputStreamReader` drops it at
        // the end, `decode(ByteBuffer)` flushes it.
        let iscii = Charset::for_name("x-ISCII91").unwrap();
        assert_eq!(iscii.decode_complete(&[0x41, 0xa1]), [0x41, 0x0901]);
        let streamed = iscii.decode(
            &[0x41, 0xa1],
            crate::java_charset_legacy::Availability::Remaining,
        );
        assert_eq!(streamed, [0x41]);
    }

    #[test]
    fn decodes_supplementary_characters_to_surrogate_pairs() {
        let units = decode("GB18030", &[0x90, 0x30, 0x81, 0x30]);
        assert_eq!(units, [0xd800, 0xdc00]);
    }

    #[test]
    fn decodes_the_empty_input_to_nothing() {
        assert!(
            Charset::for_name("UTF-16")
                .unwrap()
                .decode_complete(&[])
                .is_empty()
        );
    }
}
