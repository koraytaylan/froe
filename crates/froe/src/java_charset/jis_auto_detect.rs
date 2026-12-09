//! `JISAutoDetect.Decoder`: copies leading ASCII, then trial-decodes the
//! rest of the current buffer as ISO-2022-JP, EUC-JP and `Shift_JIS` (the
//! image runs on Linux) and delegates to the one the trials favour.

use super::double_byte::{DoubleByte, Variant};
use super::euc::EucJp;
use super::iso2022_jp::Iso2022Jp;
use super::{ByteBuf, CharBuf, CoderResult, DecodeLoop};

/// The decoder `JISAutoDetect` settled on.
#[derive(Clone, Debug)]
enum Detected {
    Iso2022Jp(Iso2022Jp),
    EucJp(EucJp),
    ShiftJis(DoubleByte),
}

impl Detected {
    fn decode_loop(&mut self, src: &mut ByteBuf<'_>, dst: &mut CharBuf<'_>) -> CoderResult {
        match self {
            Self::Iso2022Jp(decoder) => decoder.decode_loop(src, dst),
            Self::EucJp(decoder) => decoder.decode_loop(src, dst),
            Self::ShiftJis(decoder) => decoder.decode_loop(src, dst),
        }
    }
}

/// `JISAutoDetect.Decoder`.
#[derive(Clone, Debug, Default)]
pub(crate) struct JisAutoDetect {
    detected: Option<Detected>,
}

fn iso2022_jp() -> Iso2022Jp {
    Iso2022Jp::load("ISO-2022-JP/")
}

fn euc_jp() -> EucJp {
    EucJp::load("EUC-JP/")
}

fn shift_jis() -> DoubleByte {
    DoubleByte::load("Shift_JIS/", Variant::Plain)
}

/// `isPlainASCII(b)`.
fn plain_ascii(byte: u8) -> bool {
    byte < 0x80 && byte != 0x1b
}

/// `looksLikeJapanese(cb)`: more than one hiragana or halfwidth katakana.
fn looks_like_japanese(units: &[u16]) -> bool {
    let (mut hiragana, mut katakana) = (0, 0);
    for &unit in units {
        if (0x3040..=0x309f).contains(&unit) {
            hiragana += 1;
            if hiragana > 1 {
                return true;
            }
        }
        if (0xff65..=0xff9f).contains(&unit) {
            katakana += 1;
            if katakana > 1 {
                return true;
            }
        }
    }
    false
}

/// One trial decode on a copy of `src` into a fresh sandbox: its result,
/// where it stopped and what it wrote.
fn trial(
    decoder: &mut dyn DecodeLoop,
    src: ByteBuf<'_>,
    size: usize,
) -> (CoderResult, usize, Vec<u16>) {
    let mut copy = src;
    let mut sandbox = vec![0_u16; size];
    let mut out = CharBuf {
        array: &mut sandbox,
        position: 0,
        limit: size,
    };
    let result = decoder.decode_loop(&mut copy, &mut out);
    let written = out.position;
    sandbox.truncate(written);
    (result, copy.position, sandbox)
}

impl JisAutoDetect {
    /// A decoder that has detected nothing yet.
    pub(super) fn new() -> Self {
        Self::default()
    }

    /// Settle on `detected` (freshly reset) and decode with it.
    fn delegate(
        &mut self,
        detected: Detected,
        src: &mut ByteBuf<'_>,
        dst: &mut CharBuf<'_>,
    ) -> CoderResult {
        self.detected.insert(detected).decode_loop(src, dst)
    }

    /// The detection, once leading ASCII is copied.
    fn detect(&mut self, src: &mut ByteBuf<'_>, dst: &mut CharBuf<'_>) -> CoderResult {
        // `src.limit() * maxCharsPerByte()`, 1.0 for JISAutoDetect.
        let size = src.limit;
        let (result, _, _) = trial(&mut iso2022_jp(), *src, size);
        if !result.is_error() {
            return self.delegate(Detected::Iso2022Jp(iso2022_jp()), src, dst);
        }
        let (euc_result, euc_position, euc_out) = trial(&mut euc_jp(), *src, size);
        if euc_result.is_error() {
            return self.delegate(Detected::ShiftJis(shift_jis()), src, dst);
        }
        let (sjis_result, sjis_position, _) = trial(&mut shift_jis(), *src, size);
        if sjis_result.is_error() || euc_position > sjis_position {
            return self.delegate(Detected::EucJp(euc_jp()), src, dst);
        }
        if euc_position < sjis_position {
            return self.delegate(Detected::ShiftJis(shift_jis()), src, dst);
        }
        if src.position == euc_position {
            return CoderResult::Underflow;
        }
        if looks_like_japanese(&euc_out) {
            self.delegate(Detected::EucJp(euc_jp()), src, dst)
        } else {
            self.delegate(Detected::ShiftJis(shift_jis()), src, dst)
        }
    }
}

impl DecodeLoop for JisAutoDetect {
    fn decode_loop(&mut self, src: &mut ByteBuf<'_>, dst: &mut CharBuf<'_>) -> CoderResult {
        if let Some(detected) = &mut self.detected {
            return detected.decode_loop(src, dst);
        }
        let count = src.remaining().min(dst.remaining());
        let end = src.position + count;
        while src.position < end && plain_ascii(src.array[src.position]) {
            dst.put(u16::from(src.array[src.position]));
            src.position += 1;
        }
        if !src.has_remaining() {
            return CoderResult::Underflow;
        }
        if dst.remaining() == 0 && plain_ascii(src.array[src.position]) {
            return CoderResult::Overflow;
        }
        self.detect(src, dst)
    }

    fn reset(&mut self) {
        self.detected = None;
    }
}
