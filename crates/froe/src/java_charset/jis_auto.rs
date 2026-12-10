//! `x-JISAutoDetect` (spec §2.3.15): Japanese text in an encoding guessed
//! once per stream from the bytes the decoder holds when it first meets a
//! byte other than a leading ASCII one.
//!
//! The guess, as the spec gives it and the probes confirm (`cases`,
//! `fuzz` and reader vectors of `MultiByteProbe.java`): trial decodes of
//! the held window as `ISO-2022-JP`, `EUC-JP` and `Shift_JIS` (the image's
//! charsets of those names, probed by bytes the variants decode
//! differently), compared by error and progress, ties broken by kana
//! counts.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use super::CoderResult;
use super::decoder::DecodeLoop;
use super::multi_byte::Family;

/// The three candidates.
const ISO_2022_JP: &str = "ISO-2022-JP";
const EUC_JP: &str = "EUC-JP";
const SHIFT_JIS: &str = "Shift_JIS";

/// The decoder: undecided, copying leading ASCII; or the chosen one.
#[derive(Default)]
pub(super) struct JisAutoDetect {
    chosen: Option<Box<dyn DecodeLoop>>,
}

/// A candidate's trial over a window: whether it met an error, how many
/// bytes it consumed, and what it wrote.
struct Trial {
    error: bool,
    progress: usize,
    output: Vec<u16>,
}

fn trial(name: &'static str, window: &[u8]) -> Trial {
    let family = Family::of(name).expect("a multi-byte charset");
    let mut decoder = family.decoder(name);
    let mut output = vec![0; window.len()];
    let (mut read, mut written) = (0, 0);
    let result = decoder.decode(window, &mut read, &mut output, &mut written);
    output.truncate(written);
    Trial {
        error: matches!(
            result,
            CoderResult::Malformed(_) | CoderResult::Unmappable(_)
        ),
        progress: read,
        output,
    }
}

/// At least two units in `range`.
fn two_in(output: &[u16], range: std::ops::RangeInclusive<u16>) -> bool {
    output.iter().filter(|unit| range.contains(unit)).count() >= 2
}

/// The charset the window's bytes suggest, or `None` to wait for more.
fn guess(window: &[u8]) -> Option<&'static str> {
    if !trial(ISO_2022_JP, window).error {
        return Some(ISO_2022_JP);
    }
    let euc = trial(EUC_JP, window);
    if euc.error {
        return Some(SHIFT_JIS);
    }
    let sjis = trial(SHIFT_JIS, window);
    if sjis.error || euc.progress > sjis.progress {
        return Some(EUC_JP);
    }
    if sjis.progress > euc.progress {
        return Some(SHIFT_JIS);
    }
    if euc.progress == 0 {
        return None;
    }
    if two_in(&euc.output, 0x3040..=0x309F) || two_in(&euc.output, 0xFF65..=0xFF9F) {
        Some(EUC_JP)
    } else {
        Some(SHIFT_JIS)
    }
}

impl DecodeLoop for JisAutoDetect {
    fn decode(
        &mut self,
        input: &[u8],
        read: &mut usize,
        output: &mut [u16],
        written: &mut usize,
    ) -> CoderResult {
        if self.chosen.is_none() {
            while let Some(&byte) = input.get(*read) {
                if byte >= 0x80 || byte == 0x1B {
                    break;
                }
                if *written == output.len() {
                    return CoderResult::Overflow;
                }
                output[*written] = u16::from(byte);
                *written += 1;
                *read += 1;
            }
            if *read == input.len() {
                return CoderResult::Underflow;
            }
            let Some(name) = guess(&input[*read..]) else {
                return CoderResult::Underflow;
            };
            let family = Family::of(name).expect("a multi-byte charset");
            self.chosen = Some(family.decoder(name));
        }
        let chosen = self.chosen.as_mut().expect("decided above");
        chosen.decode(input, read, output, written)
    }

    fn reset(&mut self) {
        self.chosen = None;
    }
}
