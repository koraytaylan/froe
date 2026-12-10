//! The decoders of every charset of the pinned image's JVM (Temurin
//! 21.0.10+7), reproduced exactly — `docs/analysis/java-charsets.md`.
//!
//! Oak's text extraction decodes a binary with whatever charset its HTML
//! `meta` names (`crate::tika_text`), and Java names 173 of them. What
//! Lucene then indexes is what `java.io.InputStreamReader` produced: every
//! malformed or unmappable sequence replaced (`CodingErrorAction.REPLACE`)
//! by the decoder's replacement, `"\u{FFFD}"` for all 173, with the length
//! each decoder itself reports — one replacement for a whole bad
//! four-byte GB18030 sequence, one per byte of a bad EBCDIC shift. So this
//! is not "a decoder for Big5": it is `sun.nio.cs.DoubleByte.Decoder` with
//! the image's `Big5` table, and every other decoder class the JDK uses,
//! ported from the JDK 21.0.10 sources.
//!
//! * The **logic** of each decoder class is ported line by line: its
//!   `decodeArrayLoop` (the loop `StreamDecoder` drives, over heap
//!   buffers), the results it returns and the state it keeps between
//!   calls.
//! * The **data** — every table those loops index — is the image's own,
//!   dumped from live decoders by reflection (`tables`).
//! * The **driver** is `CharsetDecoder.decode(in, out, endOfInput)` with
//!   `REPLACE` or `REPORT` (`CharsetDecoder::decode`),
//!   `CharsetDecoder.decode(ByteBuffer)` over a whole input
//!   ([`Charset::decode_complete`], behind [`JdkCharsets`]) and
//!   `sun.nio.cs.StreamDecoder` with its 8 KiB byte buffer (`stream`):
//!   where a decoder's answer depends on where the input was cut (a shift
//!   byte at a buffer end, `x-JISAutoDetect`'s guess), the cut is the one
//!   Java makes.
//!
//! This is froe's only JDK charset implementation: Tika's parsers reach it
//! through [`crate::tika::JavaCharsets`] ([`JdkCharsets`]), the Xerces
//! port's `InputStreamReader` and the hyphenation grammar reader through
//! `CharsetDecoder`, Hunspell through `Charset::decode_reporting`, and
//! HTML text extraction (`crate::tika_text`) through `stream`.
//!
//! The JDK decoders work on UTF-16 code units; so does this module. A
//! decoded value is a `Vec<u16>` and may hold an unpaired surrogate where
//! Java's would.

mod complete;
mod double_byte;
mod euc;
mod gb18030;
mod hkscs;
mod ibm_euc;
mod iscii;
mod iso2022_cn_kr;
mod iso2022_jp;
mod jis_auto_detect;
mod single_byte;
mod sjis_0213;
pub(crate) mod stream;
pub use complete::JdkCharsets;
pub use stream::Availability;
mod tables;
mod unicode;

#[cfg(test)]
pub(crate) mod tests;

/// `CharsetDecoder`'s answer to one decoding step (`CoderResult`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CoderResult {
    /// The input is exhausted, or ends inside a sequence.
    Underflow,
    /// The output is full.
    Overflow,
    /// `malformedForLength(n)`.
    Malformed(usize),
    /// `unmappableForLength(n)`.
    Unmappable(usize),
}

impl CoderResult {
    /// `isError()`.
    pub(crate) fn is_error(self) -> bool {
        matches!(self, Self::Malformed(_) | Self::Unmappable(_))
    }
}

/// A `ByteBuffer` over a heap array: the decoders' `src`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ByteBuf<'a> {
    /// The backing array (`arrayOffset()` is always 0 here).
    pub(crate) array: &'a [u8],
    /// `position()`.
    pub(crate) position: usize,
    /// `limit()`.
    pub(crate) limit: usize,
}

impl ByteBuf<'_> {
    /// `remaining()`.
    pub(crate) fn remaining(&self) -> usize {
        self.limit - self.position
    }

    /// `hasRemaining()`.
    pub(crate) fn has_remaining(&self) -> bool {
        self.position < self.limit
    }
}

/// A `CharBuffer` over a heap array: the decoders' `dst`.
#[derive(Debug)]
pub(crate) struct CharBuf<'a> {
    /// The backing array.
    pub(crate) array: &'a mut [u16],
    /// `position()`.
    pub(crate) position: usize,
    /// `limit()`.
    pub(crate) limit: usize,
}

impl CharBuf<'_> {
    /// `remaining()`.
    pub(crate) fn remaining(&self) -> usize {
        self.limit - self.position
    }

    /// `put(c)`, which the caller has made room for.
    pub(crate) fn put(&mut self, unit: u16) {
        self.array[self.position] = unit;
        self.position += 1;
    }
}

/// One decoder class's `decodeLoop`, `implReset` and constants.
pub(crate) trait DecodeLoop: Send {
    /// `decodeLoop(src, dst)`.
    fn decode_loop(&mut self, src: &mut ByteBuf<'_>, dst: &mut CharBuf<'_>) -> CoderResult;

    /// `implReset()`: back to the initial state.
    fn reset(&mut self) {}

    /// `implFlush(out)`: what the decoder still holds, written at the end
    /// of `CharsetDecoder.decode(ByteBuffer)`. Only `ISCII91` holds
    /// anything; every other decoder of the image inherits the empty one.
    fn flush(&mut self, _dst: &mut CharBuf<'_>) -> CoderResult {
        CoderResult::Underflow
    }
}

/// `CharsetDecoder` with both coding error actions `REPLACE`, as
/// `new InputStreamReader(in, charset)` configures it, or both `REPORT`,
/// as `charset.newDecoder()` leaves them.
pub(crate) struct CharsetDecoder {
    inner: Box<dyn DecodeLoop>,
    replacement: Vec<u16>,
    report: bool,
}

impl CharsetDecoder {
    /// `decode(in, out, endOfInput)`: under `REPORT` an error is returned
    /// with the input still at the bad sequence.
    pub(crate) fn decode(
        &mut self,
        input: &mut ByteBuf<'_>,
        output: &mut CharBuf<'_>,
        end_of_input: bool,
    ) -> CoderResult {
        loop {
            let mut result = self.inner.decode_loop(input, output);
            match result {
                CoderResult::Overflow => return result,
                CoderResult::Underflow => {
                    if end_of_input && input.has_remaining() {
                        result = CoderResult::Malformed(input.remaining());
                    } else {
                        return result;
                    }
                }
                CoderResult::Malformed(_) | CoderResult::Unmappable(_) => {}
            }
            if self.report {
                return result;
            }
            let (CoderResult::Malformed(length) | CoderResult::Unmappable(length)) = result else {
                unreachable!("only errors reach the replacement")
            };
            if output.remaining() < self.replacement.len() {
                return CoderResult::Overflow;
            }
            for &unit in &self.replacement {
                output.put(unit);
            }
            input.position += length;
        }
    }

    /// `flush(out)`.
    pub(crate) fn flush(&mut self, output: &mut CharBuf<'_>) -> CoderResult {
        self.inner.flush(output)
    }

    /// `reset()`.
    pub(crate) fn reset(&mut self) {
        self.inner.reset();
    }
}

/// A charset of the image's JVM.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Charset {
    name: &'static str,
}

impl Charset {
    /// `Charset.forName(name)` — the charset whose canonical name or alias
    /// equals `name` ignoring ASCII case — or `None` where Java would throw
    /// (unknown or illegal name).
    #[must_use]
    pub fn for_name(name: &str) -> Option<Self> {
        let lower = name.to_ascii_lowercase();
        registry()
            .iter()
            .find(|(names, _)| names.contains(&lower))
            .map(|(_, canonical)| Self { name: canonical })
    }

    /// The charset whose canonical name is `name`, for a name froe's code
    /// fixes (a parser's constant or table entry, never one read from
    /// input): `Charset.forName` of a name the image's JDK has, decided when
    /// froe is built. `crate::tika::charsets` tests every such name.
    pub(crate) const fn fixed(name: &'static str) -> Self {
        Self { name }
    }

    /// `name()`, the canonical name.
    #[must_use]
    pub fn name(self) -> &'static str {
        self.name
    }

    /// `aliases()`, sorted.
    #[must_use]
    pub fn aliases(self) -> Vec<String> {
        tables::strings(&format!("{}/#aliases", self.name))
            .iter()
            .map(|alias| String::from_utf16_lossy(alias))
            .collect()
    }

    /// Every charset of `Charset.availableCharsets()`.
    #[must_use]
    pub fn available() -> Vec<Self> {
        let mut names: Vec<&'static str> = tables::charset_names().collect();
        names.sort_by_key(|name| name.to_ascii_lowercase());
        names.into_iter().map(|name| Self { name }).collect()
    }

    /// `newDecoder()` configured as `InputStreamReader` configures it.
    pub(crate) fn new_decoder(self) -> CharsetDecoder {
        let replacement = tables::chars(&format!("{}/#replacement", self.name)).to_vec();
        CharsetDecoder {
            inner: decoder_for(self.name),
            replacement,
            report: false,
        }
    }

    /// `newDecoder()` as it comes: malformed and unmappable input
    /// reported.
    pub(crate) fn new_reporting_decoder(self) -> CharsetDecoder {
        CharsetDecoder {
            report: true,
            ..self.new_decoder()
        }
    }

    /// `new String(bytes, charset)`'s sibling over a stream: what an
    /// `InputStreamReader` reading `bytes` to the end returns, the stream
    /// answering `available()` as `availability` says.
    #[must_use]
    pub fn decode(self, bytes: &[u8], availability: stream::Availability) -> Vec<u16> {
        let mut reader = stream::StreamDecoder::new(
            stream::ByteStream::new(bytes, availability),
            self.new_decoder(),
        );
        let mut out = Vec::with_capacity(bytes.len());
        let mut buffer = [0_u16; 8192];
        while let Some(count) = reader.read(&mut buffer, 0, 8192) {
            out.extend_from_slice(&buffer[..count]);
        }
        out
    }

    /// What `new InputStreamReader(stream, charset.newDecoder())` reading
    /// `bytes` to the end returns, the stream answering `available()` as
    /// `availability` says.
    ///
    /// # Errors
    ///
    /// The `CharacterCodingException` the reader throws at the first
    /// malformed or unmappable sequence (an incomplete one at the end
    /// included): [`CoderResult::Malformed`] or [`CoderResult::Unmappable`]
    /// with its length (`getInputLength()`).
    pub(crate) fn decode_reporting(
        self,
        bytes: &[u8],
        availability: stream::Availability,
    ) -> Result<Vec<u16>, CoderResult> {
        let mut reader = stream::StreamDecoder::new(
            stream::ByteStream::new(bytes, availability),
            self.new_reporting_decoder(),
        );
        let mut out = Vec::with_capacity(bytes.len());
        let mut buffer = [0_u16; 8192];
        while let Some(count) = reader.read(&mut buffer, 0, 8192) {
            out.extend_from_slice(&buffer[..count]);
        }
        reader.failure().map_or(Ok(out), Err)
    }

    /// What [`Self::decode_reporting`]'s reads returned before the one that
    /// threw, and what it threw.
    pub(crate) fn decode_reporting_prefix(
        self,
        bytes: &[u8],
        availability: stream::Availability,
    ) -> (Vec<u16>, Option<CoderResult>) {
        let mut reader = stream::StreamDecoder::new(
            stream::ByteStream::new(bytes, availability),
            self.new_reporting_decoder(),
        );
        let mut out = Vec::with_capacity(bytes.len());
        let mut buffer = [0_u16; 8192];
        while let Some(count) = reader.read(&mut buffer, 0, 8192) {
            out.extend_from_slice(&buffer[..count]);
        }
        (out, reader.failure())
    }
}

/// Every charset's lower-cased names, with its canonical name.
fn registry() -> &'static [(Vec<String>, &'static str)] {
    static REGISTRY: std::sync::OnceLock<Vec<(Vec<String>, &'static str)>> =
        std::sync::OnceLock::new();
    REGISTRY.get_or_init(|| {
        tables::charset_names()
            .map(|name| {
                let mut names: Vec<String> = Charset { name }
                    .aliases()
                    .iter()
                    .map(|alias| alias.to_ascii_lowercase())
                    .collect();
                names.push(name.to_ascii_lowercase());
                (names, name)
            })
            .collect()
    })
}

/// The decoder class the image instantiates for `name`, over its tables.
fn decoder_for(name: &'static str) -> Box<dyn DecodeLoop> {
    let class = tables::class(&format!("{name}/#decoder"))
        .unwrap_or_else(|| panic!("no decoder recorded for {name}"));
    let prefix = format!("{name}/");
    match class {
        "sun.nio.cs.SingleByte$Decoder" => Box::new(single_byte::SingleByte::load(&prefix)),
        "sun.nio.cs.US_ASCII$Decoder" => Box::new(single_byte::UsAscii),
        "sun.nio.cs.ISO_8859_1$Decoder" => Box::new(single_byte::Latin1),
        "sun.nio.cs.DoubleByte$Decoder" => Box::new(double_byte::DoubleByte::load(
            &prefix,
            double_byte::Variant::Plain,
        )),
        "sun.nio.cs.DoubleByte$Decoder_DBCSONLY" => Box::new(double_byte::DoubleByte::load(
            &prefix,
            double_byte::Variant::DbcsOnly,
        )),
        "sun.nio.cs.DoubleByte$Decoder_EUC_SIM" => Box::new(double_byte::DoubleByte::load(
            &prefix,
            double_byte::Variant::EucSim,
        )),
        "sun.nio.cs.DoubleByte$Decoder_EBCDIC" => Box::new(double_byte::Ebcdic::load(&prefix)),
        "sun.nio.cs.UTF_8$Decoder" => Box::new(unicode::Utf8),
        "sun.nio.cs.CESU_8$Decoder" => Box::new(unicode::Cesu8),
        "sun.nio.cs.UTF_16$Decoder"
        | "sun.nio.cs.UTF_16BE$Decoder"
        | "sun.nio.cs.UTF_16LE$Decoder"
        | "sun.nio.cs.UTF_16LE_BOM$Decoder" => Box::new(unicode::Utf16::load(&prefix)),
        "sun.nio.cs.UTF_32Coder$Decoder" => Box::new(unicode::Utf32::load(&prefix)),
        "sun.nio.cs.EUC_JP$Decoder"
        | "sun.nio.cs.EUC_JP_LINUX$Decoder"
        | "sun.nio.cs.ext.EUC_JP_Open$Decoder" => Box::new(euc::EucJp::load(&prefix)),
        "sun.nio.cs.EUC_TW$Decoder" => Box::new(euc::EucTw::new()),
        "sun.nio.cs.Big5_HKSCS$Decoder"
        | "sun.nio.cs.ext.Big5_HKSCS_2001$Decoder"
        | "sun.nio.cs.ext.MS950_HKSCS$Decoder"
        | "sun.nio.cs.ext.MS950_HKSCS_XP$Decoder" => Box::new(hkscs::Hkscs::load(&prefix)),
        "sun.nio.cs.GB18030$Decoder" => Box::new(gb18030::Gb18030::load(&prefix)),
        "sun.nio.cs.ext.ISO2022_JP$Decoder" => Box::new(iso2022_jp::Iso2022Jp::load(&prefix)),
        "sun.nio.cs.ext.ISO2022_CN$Decoder" => Box::new(iso2022_cn_kr::Iso2022Cn::load(&prefix)),
        "sun.nio.cs.ext.ISO2022_KR$Decoder" => Box::new(iso2022_cn_kr::Iso2022Kr::load(&prefix)),
        "sun.nio.cs.ext.SJIS_0213$Decoder" | "sun.nio.cs.ext.MS932_0213$Decoder" => {
            Box::new(sjis_0213::Sjis0213::load(&prefix))
        }
        "sun.nio.cs.ext.JISAutoDetect$Decoder" => Box::new(jis_auto_detect::JisAutoDetect::new()),
        "sun.nio.cs.ext.ISCII91$Decoder" => Box::new(iscii::Iscii91::default()),
        "sun.nio.cs.ext.IBM964$Decoder"
        | "sun.nio.cs.ext.IBM33722$Decoder"
        | "sun.nio.cs.ext.IBM29626C$Decoder" => Box::new(ibm_euc::IbmEuc::load(&prefix, class)),
        other => panic!("charset {name} uses decoder class {other}, which froe does not port"),
    }
}
