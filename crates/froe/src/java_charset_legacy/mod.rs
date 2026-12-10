//! The earlier charset port's decoders for the multi-byte families
//! (double-byte, EUC, ISO-2022, GB18030, HKSCS, ISCII, JIS X 0213,
//! `x-JISAutoDetect`), ported from the JDK 21.0.10 sources over tables
//! dumped from the image (`tables`, `data/charsets.bin`). Kept only until
//! the clean-room rewrite's second half (`WP4b`) replaces them:
//! `crate::java_charset` (`legacy.rs`) drives them through
//! [`decoder`] and [`CharsetDecoder`] alone. Its single-byte, Unicode,
//! stream and whole-array parts were removed once `WP4a` replaced them.
//!
//! The decoders work on UTF-16 code units, as the JDK's do.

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
mod tables;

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

/// A fresh decoder for the charset whose canonical name is `name`: with
/// both coding error actions `REPORT` when `report` (as
/// `charset.newDecoder()` leaves them), else `REPLACE` (as
/// `new InputStreamReader(in, charset)` configures it).
///
/// # Panics
///
/// If `name` is not one of the multi-byte charsets of the image.
pub(crate) fn decoder(name: &str, report: bool) -> CharsetDecoder {
    let name = tables::charset_names()
        .find(|known| *known == name)
        .unwrap_or_else(|| panic!("the earlier charset port has no {name}"));
    CharsetDecoder {
        inner: decoder_for(name),
        replacement: tables::chars(&format!("{name}/#replacement")).to_vec(),
        report,
    }
}

/// The decoder class the image instantiates for `name`, over its tables.
fn decoder_for(name: &'static str) -> Box<dyn DecodeLoop> {
    let class = tables::class(&format!("{name}/#decoder"))
        .unwrap_or_else(|| panic!("no decoder recorded for {name}"));
    let prefix = format!("{name}/");
    match class {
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
        other => panic!("charset {name} uses decoder class {other}, not a multi-byte family"),
    }
}
