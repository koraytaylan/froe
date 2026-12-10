//! `tests/fixtures/java_charset/` (`GenerateCharsetVectors.java`): every
//! charset of the image through `InputStreamReader`, `char[8192]` reads.

use super::{hex_bytes, hex_units, random};
use crate::java_charset::{Availability, Charset};
use crate::sha256::{Sha256, lower_hex};

const HASHES: &str = include_str!("../../../tests/fixtures/java_charset/hashes.tsv");
const MALFORMED: &str = include_str!("../../../tests/fixtures/java_charset/malformed.tsv");
const ROUNDTRIP: &str = include_str!("../../../tests/fixtures/java_charset/roundtrip.tsv");

fn charset(name: &str) -> Charset {
    Charset::for_name(name).unwrap_or_else(|| panic!("no charset {name}"))
}

/// The SHA-256 the generator keeps: of each output's UTF-16BE bytes, each
/// preceded by its length when `framed`.
struct Hash {
    digest: Sha256,
    units: usize,
}

impl Hash {
    fn new() -> Self {
        Self {
            digest: Sha256::new(),
            units: 0,
        }
    }

    fn add(&mut self, units: &[u16], framed: bool) {
        if framed {
            self.digest
                .update(&u32::try_from(units.len()).expect("short").to_be_bytes());
        }
        let bytes: Vec<u8> = units.iter().flat_map(|unit| unit.to_be_bytes()).collect();
        self.digest.update(&bytes);
        self.units += units.len();
    }

    fn line(self) -> String {
        let hex = lower_hex(&self.digest.finish());
        format!("{}\t{}", self.units, &hex[..16])
    }
}

fn pairs(lead: u8) -> Vec<u8> {
    (0..=255).flat_map(|trail| [lead, trail]).collect()
}

/// The hashes of `hashes.tsv` for one case.
fn case_hash(charset: Charset, case: &str, availability: Availability) -> String {
    let decode = |bytes: &[u8]| charset.decode(bytes, availability);
    let mut hash = Hash::new();
    match case {
        "bytes" => hash.add(&decode(&(0..=255).collect::<Vec<u8>>()), false),
        "pairs" => {
            for lead in 0x80..=0xFF {
                hash.add(&decode(&pairs(lead)), true);
            }
        }
        "small" => {
            for seed in 1..=300_u64 {
                hash.add(&decode(&random(1 + (seed % 61) as usize, seed)), true);
            }
        }
        _ => {
            let mut parts = case.split('-').skip(1);
            let length = parts.next().and_then(|n| n.parse().ok()).expect("length");
            let seed = parts.next().and_then(|n| n.parse().ok()).expect("seed");
            hash.add(&decode(&random(length, seed)), false);
        }
    }
    hash.line()
}

#[test]
fn hashes_match_the_image() {
    let mut differing = Vec::new();
    let mut count = 0;
    for line in HASHES.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        let [name, case, availability, units, sha] = fields[..] else {
            panic!("hashes.tsv line {line}");
        };
        let availability = match availability {
            "zero" => Availability::Zero,
            _ => Availability::Remaining,
        };
        count += 1;
        let got = case_hash(charset(name), case, availability);
        if got != format!("{units}\t{sha}") {
            differing.push(format!(
                "{name} {case} {availability:?}: java {units} {sha}, froe {got}"
            ));
        }
    }
    assert!(count > 2000, "{count} hash vectors");
    assert!(
        differing.is_empty(),
        "{} of {count} differ:\n{}",
        differing.len(),
        differing[..differing.len().min(20)].join("\n")
    );
}

#[test]
fn malformed_inputs_match_the_image() {
    let mut differing = Vec::new();
    let mut count = 0;
    for line in MALFORMED.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        let [name, input, output] = fields[..] else {
            panic!("malformed.tsv line {line}");
        };
        count += 1;
        let got = charset(name).decode(&hex_bytes(input), Availability::Remaining);
        if got != hex_units(output) {
            differing.push(format!("{name} {input}: java {output}, froe {got:04x?}"));
        }
    }
    assert!(count > 9000, "{count} malformed vectors");
    assert!(
        differing.is_empty(),
        "{} of {count} differ:\n{}",
        differing.len(),
        differing[..differing.len().min(20)].join("\n")
    );
}

fn base64(text: &str) -> Vec<u8> {
    let value = |byte: u8| match byte {
        b'A'..=b'Z' => byte - b'A',
        b'a'..=b'z' => byte - b'a' + 26,
        b'0'..=b'9' => byte - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => panic!("base64 {byte}"),
    };
    let digits: Vec<u8> = text
        .bytes()
        .filter(|&byte| byte != b'=')
        .map(value)
        .collect();
    let mut out = Vec::new();
    for chunk in digits.chunks(4) {
        let bits = chunk.iter().enumerate().fold(0_u32, |bits, (at, &digit)| {
            bits | u32::from(digit) << (18 - 6 * at)
        });
        out.extend(&bits.to_be_bytes()[1..chunk.len()]);
    }
    out
}

#[test]
fn encoder_output_round_trips_as_in_the_image() {
    let mut differing = Vec::new();
    let mut count = 0;
    for line in ROUNDTRIP.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        let [name, input, output] = fields[..] else {
            panic!("roundtrip.tsv line {line}");
        };
        count += 1;
        let got = charset(name).decode(&base64(input), Availability::Remaining);
        if got != hex_units(output) {
            differing.push(format!("{name}: java {output}, froe {got:04x?}"));
        }
    }
    assert!(count > 150, "{count} round-trip vectors");
    assert!(
        differing.is_empty(),
        "{} of {count} differ:\n{}",
        differing.len(),
        differing[..differing.len().min(20)].join("\n")
    );
}
