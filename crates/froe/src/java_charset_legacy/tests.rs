//! The decoders against what the image's JVM decoded
//! (`tests/fixtures/java_charset/README.md`).

use super::stream::Availability;
use super::{Charset, CoderResult};
use crate::sha256::{Sha256, lower_hex};

const HASHES: &str = include_str!("../../tests/fixtures/java_charset/hashes.tsv");
const MALFORMED: &str = include_str!("../../tests/fixtures/java_charset/malformed.tsv");
const ROUNDTRIP: &str = include_str!("../../tests/fixtures/java_charset/roundtrip.tsv");

/// `SplitMix64`, as `GenerateCharsetVectors.java` implements it.
pub(crate) struct Random(pub(crate) u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub(crate) fn below(&mut self, bound: u64) -> u64 {
        (self.next() >> 1) % bound
    }

    fn byte(&mut self, base: u64, bound: u64) -> u8 {
        (base + self.below(bound)) as u8
    }
}

const ESCAPES: [&str; 14] = [
    "(B", "(J", "(I", "$@", "$B", "$(D", "$A", "$)A", "$)G", "$*H", "$+I", "$)C", "N", "O",
];

const MARKS: [&[u8]; 5] = [
    &[0xfe, 0xff],
    &[0xff, 0xfe],
    &[0xef, 0xbb, 0xbf],
    &[0, 0, 0xfe, 0xff],
    &[0xff, 0xfe, 0, 0],
];

/// The generator's `random(length, seed)`.
pub(crate) fn random(length: usize, seed: u64) -> Vec<u8> {
    let mut r = Random(seed);
    let mut out = Vec::new();
    while out.len() < length {
        match r.below(16) {
            0..=5 => out.push(r.byte(0, 256)),
            6 => out.push(r.byte(u64::from(b'a'), 26)),
            7 => {
                out.push(0x1b);
                out.extend_from_slice(ESCAPES[r.below(ESCAPES.len() as u64) as usize].as_bytes());
            }
            8 => out.push(if r.below(2) == 0 { 0x0e } else { 0x0f }),
            9 => {
                out.push(if r.below(2) == 0 { 0x8e } else { 0x8f });
                for _ in 0..3 {
                    out.push(r.byte(0xa1, 94));
                }
            }
            10 => {
                out.push(r.byte(0x81, 126));
                out.push(r.byte(0x30, 10));
                out.push(r.byte(0x81, 126));
                out.push(r.byte(0x30, 10));
            }
            11 => {
                out.push(r.byte(0xa1, 94));
                out.push(r.byte(0xa1, 94));
            }
            12 => push_utf8(&mut out, r.below(0x11_0000) as u32),
            13 => {
                let count = 1 + r.below(3);
                out.extend(std::iter::repeat_n(0, count as usize));
            }
            14 => out.extend_from_slice(MARKS[r.below(MARKS.len() as u64) as usize]),
            _ => {
                out.push(r.byte(0x80, 128));
                out.push(r.byte(0x40, 0xbf));
            }
        }
    }
    out.truncate(length);
    out
}

/// The generator's hand-rolled UTF-8, surrogates included.
pub(crate) fn push_utf8(out: &mut Vec<u8>, code_point: u32) {
    if code_point < 0x80 {
        out.push(code_point as u8);
    } else if code_point < 0x800 {
        out.push((0xc0 | (code_point >> 6)) as u8);
        out.push((0x80 | (code_point & 0x3f)) as u8);
    } else if code_point < 0x10000 {
        out.push((0xe0 | (code_point >> 12)) as u8);
        out.push((0x80 | ((code_point >> 6) & 0x3f)) as u8);
        out.push((0x80 | (code_point & 0x3f)) as u8);
    } else {
        out.push((0xf0 | (code_point >> 18)) as u8);
        out.push((0x80 | ((code_point >> 12) & 0x3f)) as u8);
        out.push((0x80 | ((code_point >> 6) & 0x3f)) as u8);
        out.push((0x80 | (code_point & 0x3f)) as u8);
    }
}

/// The generator's `Hash`.
#[derive(Default)]
struct Hash {
    digest: Sha256,
    units: usize,
}

impl Hash {
    fn add(&mut self, units: &[u16], framed: bool) {
        if framed {
            self.digest.update(&(units.len() as u32).to_be_bytes());
        }
        for unit in units {
            self.digest.update(&unit.to_be_bytes());
        }
        self.units += units.len();
    }

    fn finish(self) -> (usize, String) {
        (self.units, lower_hex(&self.digest.finish()[..8]))
    }
}

fn decode(charset: Charset, bytes: &[u8], zero: bool) -> Vec<u16> {
    let availability = if zero {
        Availability::Zero
    } else {
        Availability::Remaining
    };
    charset.decode(bytes, availability)
}

/// The output of one `hashes.tsv` case.
fn hash_case(charset: Charset, case: &str, zero: bool) -> (usize, String) {
    let mut hash = Hash::default();
    match case {
        "bytes" => {
            let all: Vec<u8> = (0..=255).collect();
            hash.add(&decode(charset, &all, zero), false);
        }
        "pairs" => {
            for lead in 0x80..=0xff_u8 {
                let input: Vec<u8> = (0..=255).flat_map(|trail| [lead, trail]).collect();
                hash.add(&decode(charset, &input, zero), true);
            }
        }
        "small" => {
            for seed in 1..=300 {
                hash.add(
                    &decode(charset, &random(1 + (seed % 61) as usize, seed), zero),
                    true,
                );
            }
        }
        _ => {
            let mut parts = case.strip_prefix("random-").expect("case").split('-');
            let length: usize = parts
                .next()
                .and_then(|part| part.parse().ok())
                .expect("length");
            let seed: u64 = parts
                .next()
                .and_then(|part| part.parse().ok())
                .expect("seed");
            hash.add(&decode(charset, &random(length, seed), zero), false);
        }
    }
    hash.finish()
}

fn parse_hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).expect("hex"))
        .collect()
}

fn parse_units(text: &str) -> Vec<u16> {
    (0..text.len())
        .step_by(4)
        .map(|at| u16::from_str_radix(&text[at..at + 4], 16).expect("hex"))
        .collect()
}

fn base64(text: &str) -> Vec<u8> {
    let value = |byte: u8| match byte {
        b'A'..=b'Z' => u32::from(byte - b'A'),
        b'a'..=b'z' => u32::from(byte - b'a') + 26,
        b'0'..=b'9' => u32::from(byte - b'0') + 52,
        b'+' => 62,
        b'/' => 63,
        _ => panic!("base64 byte {byte}"),
    };
    let mut out = Vec::new();
    for chunk in text.as_bytes().chunks(4) {
        let digits: Vec<u8> = chunk.iter().copied().filter(|&byte| byte != b'=').collect();
        let mut bits = 0_u32;
        for &digit in &digits {
            bits = (bits << 6) | value(digit);
        }
        bits <<= 6 * (4 - digits.len() as u32);
        out.extend_from_slice(&bits.to_be_bytes()[1..digits.len()]);
    }
    out
}

fn charset(name: &str) -> Charset {
    Charset::for_name(name).unwrap_or_else(|| panic!("{name} is not a charset"))
}

#[test]
fn every_charset_of_the_image_is_available_under_its_name_and_aliases() {
    let available = Charset::available();
    assert_eq!(available.len(), 173);
    for charset in available {
        assert_eq!(Charset::for_name(charset.name()), Some(charset));
        assert_eq!(
            Charset::for_name(&charset.name().to_ascii_uppercase()),
            Some(charset)
        );
        for alias in charset.aliases() {
            assert_eq!(Charset::for_name(&alias), Some(charset), "alias {alias}");
        }
    }
    assert_eq!(Charset::for_name("no-such-charset"), None);
}

#[test]
fn malformed_and_truncated_inputs_decode_as_the_image_decodes_them() {
    let mut failures = Vec::new();
    let mut count = 0;
    for line in MALFORMED.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        let input = parse_hex(fields[1]);
        let expected = parse_units(fields[2]);
        let actual = decode(charset(fields[0]), &input, false);
        count += 1;
        if actual != expected {
            failures.push(format!(
                "{} {}: {:04x?} != {:04x?}",
                fields[0], fields[1], actual, expected
            ));
        }
    }
    assert!(count > 9000, "{count} vectors");
    assert!(
        failures.is_empty(),
        "{} of {count} differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn text_each_charset_encoded_decodes_as_the_image_decodes_it() {
    let mut failures = Vec::new();
    for line in ROUNDTRIP.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        let actual = decode(charset(fields[0]), &base64(fields[1]), false);
        if actual != parse_units(fields[2]) {
            failures.push(fields[0].to_owned());
        }
    }
    assert!(
        failures.is_empty(),
        "{} differ: {failures:?}",
        failures.len()
    );
}

#[test]
fn generated_inputs_decode_as_the_image_decodes_them() {
    let mut failures = Vec::new();
    let mut count = 0;
    for line in HASHES.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        let zero = fields[2] == "zero";
        let expected = (
            fields[3].parse::<usize>().expect("units"),
            fields[4].to_owned(),
        );
        count += 1;
        if hash_case(charset(fields[0]), fields[1], zero) != expected {
            failures.push(format!("{} {} {}", fields[0], fields[1], fields[2]));
        }
    }
    assert!(count > 2000, "{count} vectors");
    assert!(
        failures.is_empty(),
        "{} of {count} differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn a_reporting_reader_throws_at_the_first_error_with_its_length() {
    let decode =
        |name: &str, bytes: &[u8]| charset(name).decode_reporting(bytes, Availability::Remaining);
    assert_eq!(decode("UTF-8", b"ab\xc3\xa9"), Ok(vec![0x61, 0x62, 0xe9]));
    assert_eq!(
        decode("UTF-8", b"a\xe2\x82"),
        Err(CoderResult::Malformed(2))
    );
    assert_eq!(decode("UTF-8", b"a\xffb"), Err(CoderResult::Malformed(1)));
    assert_eq!(
        decode("windows-1252", &[0x41, 0x81]),
        Err(CoderResult::Unmappable(1))
    );
}
