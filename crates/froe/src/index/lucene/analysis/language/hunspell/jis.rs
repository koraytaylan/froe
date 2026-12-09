//! `x-JISAutoDetect` (`sun.nio.cs.ext.JISAutoDetect.Decoder`, JDK
//! 21.0.10) as an `InputStreamReader` over a resource Oak opens reads it.
//!
//! The decoder copies plain ASCII (any byte below `0x80` but `ESC`) until
//! the first other byte, and there, once, chooses a decoder from the bytes
//! its `decodeLoop` call holds from that byte on: `ISO-2022-JP` unless
//! that reports an error; else `Shift_JIS` if `EUC-JP` reports one, or
//! `EUC-JP` if `Shift_JIS` does; else the one that consumed more; else —
//! both consumed nothing — it waits for more bytes; else `EUC-JP` when its
//! output holds more than one hiragana or more than one half-width
//! katakana, `Shift_JIS` otherwise. The chosen decoder, fresh, decodes the
//! rest of the stream; `StreamDecoder` resets the choice only at the
//! stream's end.
//!
//! Which bytes that call holds is `StreamDecoder`'s doing: it refills its
//! 8,192-byte buffer only once the decoder has consumed all it could, with
//! one `read` of the space left. Before the choice the decoder consumes
//! everything it is given, so each refill starts empty and the choosing
//! call holds the bytes from the first non-ASCII byte to the end of the
//! `read` that brought it in. Every stream Oak opens for a definition's
//! resource reads in full — an inline or block segment value
//! (`SegmentStream.read` copies `min(len, left)`), a data store record
//! (`ByteArrayInputStream`, or a `BufferedInputStream` over a file) — so
//! the reads fall at multiples of 8,192 bytes from the reader's start: the
//! first byte after the affix file's `SET` line (read byte by byte before
//! the reader opens), or a dictionary's first byte. When the choice has to
//! wait, the buffer is compacted and topped up, so the next call holds
//! 8,192 bytes from that same first non-ASCII byte.

use super::tries;

/// `StreamDecoder`'s byte buffer.
const BUFFER: usize = 8192;

/// The decoder `x-JISAutoDetect` settles on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Iso2022Jp,
    EucJp,
    ShiftJis,
    /// The first character is not complete in the bytes at hand.
    Wait,
}

impl Choice {
    fn charset(self) -> &'static str {
        match self {
            Self::Iso2022Jp => "ISO-2022-JP",
            Self::EucJp => "EUC-JP",
            Self::ShiftJis | Self::Wait => "Shift_JIS",
        }
    }
}

/// A plain ASCII byte, which the decoder copies before choosing.
fn plain_ascii(byte: u8) -> bool {
    byte < 0x80 && byte != 0x1b
}

/// The whole stream, read from its start, or `None` where Java's reader
/// throws a `CharacterCodingException`.
pub(super) fn decode(bytes: &[u8]) -> Option<Vec<u16>> {
    let mut units: Vec<u16> = bytes
        .iter()
        .take_while(|&&byte| plain_ascii(byte))
        .map(|&byte| u16::from(byte))
        .collect();
    let first = units.len();
    if first == bytes.len() {
        return Some(units);
    }
    let mut end = ((first / BUFFER + 1) * BUFFER).min(bytes.len());
    let choice = loop {
        match choose(&bytes[first..end])? {
            Choice::Wait if end == bytes.len() => {
                // At the end the held-back bytes are malformed.
                return None;
            }
            Choice::Wait => end = (first + BUFFER).min(bytes.len()),
            choice => break choice,
        }
    };
    let trie = tries::for_charset(choice.charset())?;
    units.extend(trie.decode(&bytes[first..])?);
    Some(units)
}

/// The choice one `decodeLoop` call makes over the bytes it holds, from
/// the first that is not plain ASCII.
fn choose(window: &[u8]) -> Option<Choice> {
    let loop_of = |name: &str| tries::for_charset(name).map(|trie| trie.decode_loop(window));
    if loop_of("ISO-2022-JP")?.is_some() {
        return Some(Choice::Iso2022Jp);
    }
    let Some((euc_consumed, euc_units)) = loop_of("EUC-JP")? else {
        return Some(Choice::ShiftJis);
    };
    let Some((sjis_consumed, _)) = loop_of("Shift_JIS")? else {
        return Some(Choice::EucJp);
    };
    Some(if euc_consumed > sjis_consumed {
        Choice::EucJp
    } else if euc_consumed < sjis_consumed {
        Choice::ShiftJis
    } else if euc_consumed == 0 {
        Choice::Wait
    } else if looks_like_japanese(&euc_units) {
        Choice::EucJp
    } else {
        Choice::ShiftJis
    })
}

/// `looksLikeJapanese`: more than one hiragana, or more than one
/// half-width katakana.
fn looks_like_japanese(units: &[u16]) -> bool {
    let hiragana = units
        .iter()
        .filter(|&&unit| (0x3040..=0x309f).contains(&unit))
        .count();
    let katakana = units
        .iter()
        .filter(|&&unit| (0xff65..=0xff9f).contains(&unit))
        .count();
    hiragana > 1 || katakana > 1
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::decode;
    use crate::index::lucene::analysis::language::hunspell::text::read_lines;
    use crate::sha256::{Sha256, lower_hex};

    /// `JisJudge.filler`.
    fn filler(index: usize) -> u8 {
        if index % 61 == 60 {
            b'\n'
        } else {
            b'a' + (index % 26) as u8
        }
    }

    fn build(segments: &str) -> Vec<u8> {
        let mut bytes = Vec::new();
        for segment in segments.split(',').filter(|segment| !segment.is_empty()) {
            if let Some(count) = segment.strip_prefix('a') {
                bytes.extend((0..count.parse().expect("a count")).map(filler));
            } else {
                let hex = &segment[1..];
                bytes.extend(
                    (0..hex.len())
                        .step_by(2)
                        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).expect("hex")),
                );
            }
        }
        bytes
    }

    /// What the judge prints for one stream.
    fn outcome(bytes: &[u8]) -> String {
        let Some(units) = decode(bytes) else {
            return String::from("error");
        };
        let lines: Vec<String> = read_lines(&units)
            .into_iter()
            .map(|line| {
                line.iter().fold(String::new(), |mut text, unit| {
                    write!(text, "{unit:04x}").expect("writing to a string");
                    text
                })
            })
            .collect();
        let text = format!("lines\t{}", lines.join("|"));
        if text.len() < 300 {
            return text;
        }
        let mut sha = Sha256::new();
        sha.update(&text.as_bytes()["lines\t".len()..]);
        format!("sha256\t{}", lower_hex(&sha.finish()))
    }

    /// `fixtures/lucene-language/jis/vectors.tsv`: `JisJudge.java` over
    /// `gen_jis.py`'s cases, the first non-ASCII byte near each multiple of
    /// 8,192 bytes from the reader's start. `FROE_JIS_VECTORS` names
    /// another file of the format, such as a larger local run.
    #[test]
    fn decodes_as_the_image_jvm_reads_oak_streams() {
        let path = std::env::var("FROE_JIS_VECTORS").unwrap_or_else(|_| "jis/vectors.tsv".into());
        let text = std::fs::read_to_string(&path).unwrap_or_else(|_| {
            crate::index::lucene::analysis::language::fixtures::fixture_text(&path)
        });
        let mut lines = text.lines();
        let mut count = 0;
        let mut differing = Vec::new();
        while let Some(case) = lines.next() {
            let fields: Vec<&str> = case.split('\t').collect();
            assert_eq!(fields[0], "case", "{case}");
            let expected = lines.next().expect("an outcome");
            assert_ne!(
                expected, "mismatch",
                "the judge's streams disagree on {case}"
            );
            let expected = if expected.starts_with("error\t") {
                "error"
            } else {
                expected
            };
            let skip: usize = fields[1].parse().expect("a skip");
            let produced = outcome(&build(fields[2])[skip..]);
            count += 1;
            if produced != expected {
                differing.push(format!("{case}: java {expected}, froe {produced}"));
            }
        }
        assert!(count > 0, "no vectors in {path}");
        assert!(
            differing.is_empty(),
            "{} of {count} differ; first: {:?}",
            differing.len(),
            &differing[..differing.len().min(5)]
        );
    }

    #[test]
    fn a_lone_hiragana_in_the_first_read_reads_as_shift_jis() {
        // "あ" in EUC-JP is two half-width katakana in Shift_JIS; with one
        // hiragana the heuristic prefers Shift_JIS.
        assert_eq!(decode(b"a\xa4\xa2"), Some(vec![0x61, 0xff64, 0xff62]));
        assert_eq!(decode(b"\xa4\xa2\xa4\xa4"), Some(vec![0x3042, 0x3044]));
    }

    #[test]
    fn the_choice_sees_only_the_read_that_brought_the_first_byte() {
        let mut bytes = vec![b'a'; 8190];
        bytes.extend_from_slice(b"\xa4\xa2\xa4\xa4");
        let decoded = decode(&bytes).expect("decodes");
        assert_eq!(&decoded[8190..], &[0xff64, 0xff62, 0xff64, 0xff64]);
    }

    #[test]
    fn an_escape_chooses_iso_2022_jp() {
        assert_eq!(decode(b"\x1b$B$\"\x1b(B"), Some(vec![0x3042]));
    }
}
