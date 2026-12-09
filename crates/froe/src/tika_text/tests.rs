//! The text path against what the image's Oak extracted
//! (`tests/fixtures/tika_text/README.md`).

use super::csv_sniffer::{Exponent, java_pow};
use super::{Availability, DEFAULT_WRITE_LIMIT, TextExtractor, extract_text};
use crate::java_charset::tests::{Random, push_utf8, random};
use crate::sha256::{Sha256, lower_hex};

const CASES: &str = include_str!("../../tests/fixtures/tika_text/cases.tsv");
const EXPECTED: &str = include_str!("../../tests/fixtures/tika_text/expected.tsv");
const POW: &str = include_str!("../../tests/fixtures/tika_text/pow.tsv");

/// The generator's `cell`.
fn cell(r: &mut Random, out: &mut Vec<u16>) {
    let count = 1 + r.below(8);
    for _ in 0..count {
        let kind = r.below(20);
        out.push(if kind == 0 {
            (0x100 + r.below(0x2000)) as u16
        } else if kind < 10 {
            (u64::from(b'a') + r.below(26)) as u16
        } else {
            (u64::from(b'0') + r.below(10)) as u16
        });
    }
}

/// The generator's `prose`.
fn prose(r: &mut Random, out: &mut Vec<u16>) {
    let kind = r.below(100);
    let unit = match kind {
        0..55 => u64::from(b'a') + r.below(26),
        55..65 => u64::from(b' '),
        65..68 => u64::from(b'\n'),
        68..71 => u64::from(b','),
        71..73 => u64::from(b'\t'),
        73..75 => u64::from(b'"'),
        75 => u64::from(b'\r'),
        76..78 => r.below(0x20),
        78..80 => 0x7f + r.below(0x21),
        80..89 => 0xa0 + r.below(0xd700 - 0xa0),
        89..94 => {
            let code_point = 0x10000 + r.below(0x10_0000);
            let mut pair = [0_u16; 2];
            let encoded = char::from_u32(code_point as u32)
                .expect("supplementary")
                .encode_utf16(&mut pair);
            out.extend_from_slice(encoded);
            return;
        }
        94..96 => [0xfffe, 0xffff, 0xfeff, 0xfffd][r.below(4) as usize],
        96..98 => 0xd800 + r.below(0x800),
        _ => 0xe000 + r.below(0x1ffe),
    };
    out.push(unit as u16);
}

/// The generator's `text`.
fn text(length: usize, seed: u64, style: char) -> Vec<u16> {
    let mut r = Random(seed);
    let mut out = Vec::new();
    if style == 'p' {
        while out.len() < length {
            prose(&mut r, &mut out);
        }
    } else {
        let delimiter = if style == 't' {
            u16::from(b'\t')
        } else {
            u16::from(b',')
        };
        let columns = 2 + r.below(4);
        while out.len() < length {
            let count = if r.below(20) == 0 {
                1 + r.below(6)
            } else {
                columns
            };
            for column in 0..count {
                if column > 0 {
                    out.push(delimiter);
                }
                if style == 'q' {
                    out.push(u16::from(b'"'));
                    cell(&mut r, &mut out);
                    if r.below(10) == 0 {
                        out.extend_from_slice(&[u16::from(b'"'); 2]);
                    }
                    cell(&mut r, &mut out);
                    out.push(u16::from(b'"'));
                    if r.below(40) == 0 {
                        out.push(u16::from(b'x'));
                    }
                } else {
                    cell(&mut r, &mut out);
                }
            }
            if r.below(10) == 0 {
                out.push(u16::from(b'\r'));
            }
            out.push(u16::from(b'\n'));
        }
    }
    out.truncate(length);
    out
}

/// The generator's `encode`.
fn encode(units: &[u16], encoding: char) -> Vec<u8> {
    match encoding {
        'l' => units.iter().flat_map(|unit| unit.to_le_bytes()).collect(),
        'b' => units.iter().flat_map(|unit| unit.to_be_bytes()).collect(),
        _ => {
            let mut out = Vec::new();
            let mut at = 0;
            while at < units.len() {
                let unit = units[at];
                let low = units.get(at + 1).copied();
                if (0xd800..0xdc00).contains(&unit)
                    && low.is_some_and(|low| (0xdc00..0xe000).contains(&low))
                {
                    let low = low.expect("checked");
                    let code_point =
                        0x10000 + ((u32::from(unit) - 0xd800) << 10) + (u32::from(low) - 0xdc00);
                    push_utf8(&mut out, code_point);
                    at += 2;
                } else {
                    push_utf8(&mut out, u32::from(unit));
                    at += 1;
                }
            }
            out
        }
    }
}

/// The generator's `expand`.
fn expand(spec: &str) -> Vec<u8> {
    let mut out = Vec::new();
    if spec.is_empty() {
        return out;
    }
    for part in spec.split('+') {
        let (kind, rest) = part.split_at(1);
        let fields: Vec<&str> = rest.split('.').collect();
        let number = |index: usize| fields[index].parse::<usize>().expect("number");
        match kind {
            "s" => {
                let bytes = rest.as_bytes();
                let mut at = 0;
                while at < bytes.len() {
                    if bytes[at] == b'%' {
                        out.push(u8::from_str_radix(&rest[at + 1..at + 3], 16).expect("escape"));
                        at += 3;
                    } else {
                        out.push(bytes[at]);
                        at += 1;
                    }
                }
            }
            "r" => out.extend(random(number(0), number(1) as u64)),
            "f" => {
                let byte = u8::from_str_radix(fields[1], 16).expect("byte");
                out.extend(std::iter::repeat_n(byte, number(0)));
            }
            "T" => {
                let style = fields[2].chars().next().expect("style");
                let encoding = fields[3].chars().next().expect("encoding");
                out.extend(encode(&text(number(0), number(1) as u64, style), encoding));
            }
            _ => panic!("spec part {part}"),
        }
    }
    out
}

/// What `expected.tsv` holds for one value.
fn summary(units: &[u16]) -> String {
    let bytes: Vec<u8> = units.iter().flat_map(|unit| unit.to_be_bytes()).collect();
    if bytes.is_empty() {
        return "-".to_owned();
    }
    if bytes.len() <= 128 {
        return lower_hex(&bytes);
    }
    let mut digest = Sha256::new();
    digest.update(&bytes);
    format!("#{}:{}", units.len(), lower_hex(&digest.finish()[..8]))
}

/// Oak's `determineMaxExtractLength` for `tika/maxExtractLength`.
fn write_limit(limit: &str) -> i32 {
    if limit == "-" {
        return DEFAULT_WRITE_LIMIT;
    }
    let length: i32 = limit.parse().expect("limit");
    if length < 0 {
        length.wrapping_neg().wrapping_mul(10_000)
    } else {
        length
    }
}

/// One case's values, as froe extracts them; `None` for a type Oak does
/// not extract.
fn run(case: &str) -> Option<Vec<String>> {
    let fields: Vec<&str> = case.split('\t').collect();
    let optional = |field: &str| (field != "~").then(|| field.to_owned());
    let mime = optional(fields[1]);
    let encoding = optional(fields[2]).filter(|_| fields[4] == "jcr:data");
    let availability = if fields[5] == "Z" {
        Availability::Zero
    } else {
        Availability::Remaining
    };
    let mut extractor =
        TextExtractor::new(mime.as_deref(), encoding.as_deref(), write_limit(fields[3])).ok()?;
    Some(
        fields[6]
            .split(',')
            .map(|spec| summary(extractor.extract(&expand(spec), availability).units()))
            .collect(),
    )
}

#[test]
fn every_case_extracts_what_the_images_oak_extracted() {
    let mut failures = Vec::new();
    let mut count = 0;
    for (case, expected) in CASES.lines().zip(EXPECTED.lines()) {
        let expected: Vec<&str> = expected.split('\t').collect();
        let id = case.split('\t').next().expect("id");
        assert_eq!(id, expected[0], "the files are in step");
        let wanted: Vec<String> = expected[2..]
            .iter()
            .map(|value| (*value).to_owned())
            .collect();
        let actual = run(case).unwrap_or_default();
        count += 1;
        if actual != wanted {
            failures.push(format!("{id}: {actual:?} != {wanted:?}"));
        }
    }
    assert!(count > 2500, "{count} cases");
    assert!(
        failures.is_empty(),
        "{} of {count} differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn java_and_rust_agree_on_the_sniffers_powers() {
    let mut digest = Sha256::new();
    for n in 1..=20_000_u32 {
        for exponent in [Exponent::ThreeTenths, Exponent::Fifth] {
            digest.update(&java_pow(n as usize, exponent).to_bits().to_be_bytes());
        }
    }
    assert_eq!(lower_hex(&digest.finish()), POW.trim());
}

#[test]
fn the_single_value_api_is_the_extractor_with_defaults() {
    let text = extract_text(
        b"<meta charset=utf-8> h\xc3\xa9",
        Some("text/plain"),
        None,
        Some("a.txt"),
    )
    .expect("text path");
    let expected: Vec<u16> = "\n\n\n\n\n\n\n\n\n\n<meta charset=utf-8> h\u{e9}\n"
        .encode_utf16()
        .collect();
    assert_eq!(text.units(), expected.as_slice());
    assert!(
        extract_text(b"no meta", Some("text/csv"), None, None)
            .expect("text path")
            .is_extraction_error()
    );
    assert!(extract_text(b"x", Some("text/html"), None, None).is_err());
    assert!(extract_text(b"x", None, None, None).is_err());
}

/// One single-valued case through `crate::tika`'s parse chain, which
/// writes the XHTML document itself: the text `tika::parse_blob` gives,
/// with Oak's marker for a failed parse; `None` for a case that is not
/// one single text-path value, or whose limit `Options` cannot hold.
fn run_through_tika(case: &str) -> Option<String> {
    use crate::tika::{BlobContext, ExtractionError, Metadata, Options, oakstream::BlobStream};
    let fields: Vec<&str> = case.split('\t').collect();
    let optional = |field: &str| (field != "~").then(|| field.to_owned());
    let mime = optional(fields[1]);
    let encoding = optional(fields[2]).filter(|_| fields[4] == "jcr:data");
    if fields[6].contains(',') {
        return None;
    }
    TextExtractor::new(mime.as_deref(), encoding.as_deref(), DEFAULT_WRITE_LIMIT).ok()?;
    let media_type = super::media_type::MediaType::parse(mime.as_deref()?)?.to_string();
    let write_limit = match write_limit(fields[3]) {
        -1 => None,
        limit => Some(usize::try_from(limit).ok()?),
    };
    let stream = if fields[5] == "Z" {
        BlobStream::BlockList
    } else {
        BlobStream::Remaining
    };
    let mut metadata = Metadata::new();
    if let Some(encoding) = &encoding {
        metadata.set_name("Content-Encoding", encoding);
    }
    let anpa_format = std::cell::Cell::new(None);
    let blob = BlobContext {
        stream,
        anpa_format: &anpa_format,
    };
    let options = Options {
        write_limit,
        charsets: &crate::java_charset::JdkCharsets,
    };
    let result = crate::tika::parse_blob(
        &expand(fields[6]),
        &media_type,
        &mut metadata,
        options,
        &blob,
    );
    Some(match result {
        Ok(units) => summary(&units),
        Err(ExtractionError::Failed { .. }) => summary(
            &super::TEXT_EXTRACTION_ERROR
                .encode_utf16()
                .collect::<Vec<_>>(),
        ),
        Err(other) => format!("{other:?}"),
    })
}

/// `crate::tika`'s `TextAndCSVParser` — the handler chain froe models for
/// every parser, over this module's reader — gives what the image's Oak
/// extracted for every single-valued case.
#[test]
fn the_tika_parse_chain_extracts_what_the_images_oak_extracted() {
    let mut failures = Vec::new();
    let mut count = 0;
    for (case, expected) in CASES.lines().zip(EXPECTED.lines()) {
        let Some(actual) = run_through_tika(case) else {
            continue;
        };
        let expected: Vec<&str> = expected.split('\t').collect();
        count += 1;
        if actual != expected[2] {
            failures.push(format!("{}: {actual} != {}", expected[0], expected[2]));
        }
    }
    assert!(count > 2000, "{count} cases");
    assert!(
        failures.is_empty(),
        "{} of {count} differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
