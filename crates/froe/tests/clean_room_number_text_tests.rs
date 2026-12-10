//! `froe::java_number` against the pinned JDK: `Double`/`Float.toString`,
//! `Double.parseDouble`, `Float.parseFloat`, `Integer.parseInt`,
//! `Long.parseLong` and the `BigDecimal` subset, replayed from the vectors
//! `NumberTextProbe.java` recorded in the image.
//!
//! Spec: docs/clean-room/spec-java-number-text.md (§8 lists the corpora,
//! §10 the acceptance criteria).
//! References: the Java SE 21 Javadoc of the methods above.
//! Probe corpus: tests/fixtures/clean-room/wp2-number-text/.
//! Written clean-room; no JDK or prior-port source consulted.

#![allow(
    unreachable_pub,
    reason = "test binaries have no external interface; pub only means module-visible"
)]

mod clean_room;

use std::fmt::Write as _;

use clean_room::{Case, Outcome, VectorFile};
use froe::java_number::{
    BigDecimal, NumberFormatError, double_to_string, float_to_string, parse_double, parse_float,
    parse_int, parse_long,
};

const DIRECTORY: &str = "wp2-number-text";

fn load(name: &str) -> VectorFile {
    clean_room::load(&format!("{DIRECTORY}/{name}"))
}

/// The `NumberFormatException` as the probe records it.
fn refused(error: &NumberFormatError) -> Outcome {
    match error.message_units() {
        Some(units) => Outcome::Threw {
            class: NumberFormatError::CLASS_NAME.to_owned(),
            message: clean_room::escape::escape_utf16(units),
        },
        None => Outcome::threw_without_message(NumberFormatError::CLASS_NAME),
    }
}

fn outcome<T>(result: Result<T, NumberFormatError>, render: impl FnOnce(T) -> String) -> Outcome {
    match result {
        Ok(value) => Outcome::returned(&render(value)),
        Err(error) => refused(&error),
    }
}

/// A `null` input: the Rust API takes no null, and froe never passes one, so
/// these cases document Java's behaviour (spec §3, §4) without a Rust call.
fn is_null(field: &str) -> bool {
    field == "\\N"
}

fn double_bits(case: &Case) -> f64 {
    f64::from_bits(u64::from_str_radix(&case.input, 16).expect("hex bits"))
}

fn float_bits(case: &Case) -> f32 {
    f32::from_bits(u32::from_str_radix(&case.input, 16).expect("hex bits"))
}

fn dtoa(case: &Case) -> Outcome {
    Outcome::returned(&double_to_string(double_bits(case)))
}

fn ftoa(case: &Case) -> Outcome {
    Outcome::returned(&float_to_string(float_bits(case)))
}

fn value_of(case: &Case) -> Outcome {
    outcome(BigDecimal::value_of_double(double_bits(case)), |value| {
        value.to_string()
    })
}

fn parse_as_double(case: &Case) -> Outcome {
    if is_null(&case.input) {
        return case.expected.clone();
    }
    let text = case.input_text().expect("well-formed parse input");
    outcome(parse_double(&text), |value| {
        format!("{:016x}", value.to_bits())
    })
}

fn parse_as_float(case: &Case) -> Outcome {
    if is_null(&case.input) {
        return case.expected.clone();
    }
    let text = case.input_text().expect("well-formed parse input");
    outcome(parse_float(&text), |value| {
        format!("{:08x}", value.to_bits())
    })
}

/// The `RADIX,TEXT` input of an integer case; a bare `RADIX` is `null` text.
fn radix_and_text(case: &Case) -> (i32, Option<Vec<u16>>) {
    let (radix, text) = match case.input.split_once(',') {
        Some((radix, text)) => (
            radix,
            Some(clean_room::escape::unescape_utf16(text).expect("escaped text")),
        ),
        None => (case.input.as_str(), None),
    };
    (radix.parse().expect("radix"), text)
}

fn parse_as_int(case: &Case) -> Outcome {
    match radix_and_text(case) {
        (radix, Some(text)) => outcome(parse_int(&text, radix), |value| value.to_string()),
        (_, None) => case.expected.clone(),
    }
}

fn parse_as_long(case: &Case) -> Outcome {
    match radix_and_text(case) {
        (radix, Some(text)) => outcome(parse_long(&text, radix), |value| value.to_string()),
        (_, None) => case.expected.clone(),
    }
}

/// The probe's digit table: runs of units whose one-unit parse gives
/// consecutive values, `START-END=FIRST`.
fn digit_table(case: &Case) -> Outcome {
    let (radix, method) = case.input.split_once(',').expect("RADIX,METHOD");
    let radix: i32 = radix.parse().expect("radix");
    let value = |unit: u16| -> Option<i64> {
        match method {
            "parseInt" => parse_int(&[unit], radix).ok().map(i64::from),
            "parseLong" => parse_long(&[unit], radix).ok(),
            _ => panic!("unknown method {method}"),
        }
    };
    let mut table = String::new();
    let mut run: Option<(u32, i64)> = None;
    let mut previous: Option<i64> = None;
    for unit in 0..=0x1_0000_u32 {
        let current = u16::try_from(unit).ok().and_then(value);
        let continues =
            run.is_some() && current.is_some() && current == previous.map(|value| value + 1);
        if !continues && let Some((start, first)) = run.take() {
            if !table.is_empty() {
                table.push(',');
            }
            write!(table, "{start:04x}-{:04x}={first}", unit - 1).expect("write to String");
        }
        if let (Some(current), None) = (current, run) {
            run = Some((unit, current));
        }
        previous = current;
    }
    Outcome::returned(&table)
}

fn big_decimal(case: &Case) -> Outcome {
    if is_null(&case.input) {
        return case.expected.clone();
    }
    let text = case.input_utf16().expect("escaped text");
    outcome(BigDecimal::parse_utf16(&text), |value| {
        format!("{value}|{}|{}", value.long_value(), value.int_value())
    })
}

fn big_decimal_compare(case: &Case) -> Outcome {
    let (left, right) = case.input.split_once('|').expect("A|B");
    let parse = |text: &str| BigDecimal::parse(text).expect("comparable decimal");
    Outcome::returned_display(parse(left).compare_to(&parse(right)) as i32)
}

/// `new BigDecimal(new BigInteger(UNSCALED), SCALE).toString()`.
fn big_decimal_layout(case: &Case) -> Outcome {
    let (unscaled, scale) = case.input.split_once(',').expect("UNSCALED,SCALE");
    let scale: i64 = scale.parse().expect("scale");
    let value = BigDecimal::parse(&format!("{unscaled}e{}", -scale)).expect("a decimal");
    assert_eq!(i64::from(value.scale()), scale);
    Outcome::returned(&value.to_string())
}

/// Every case of a mixed file, routed by its id.
fn any_case(case: &Case) -> Outcome {
    let id = case.identifier.as_str();
    let route: fn(&Case) -> Outcome = match id.split('/').next().expect("an id") {
        "dtoa" => dtoa,
        "ftoa" => ftoa,
        "valueof" => value_of,
        "parse-double" => parse_as_double,
        "parse-float" => parse_as_float,
        "parse-int" => parse_as_int,
        "parse-long" => parse_as_long,
        "digit-table" => digit_table,
        "bigdecimal" => big_decimal,
        "bigdecimal-compare" => big_decimal_compare,
        "bigdecimal-layout" => big_decimal_layout,
        other => panic!("unrouted case family {other}"),
    };
    route(case)
}

#[test]
fn hand_picked_cases_match_java() {
    load("hand.tsv").compare(any_case).assert_conforms();
}

#[test]
fn the_double_sweep_matches_java() {
    load("double-sweep.tsv.gz").compare(dtoa).assert_conforms();
}

#[test]
fn the_float_sweep_matches_java() {
    load("float-sweep.tsv.gz").compare(ftoa).assert_conforms();
}

#[test]
fn random_doubles_print_as_java_prints_them() {
    load("double-fuzz-seed-20261210.tsv.gz")
        .compare(dtoa)
        .assert_conforms();
}

#[test]
fn random_floats_print_as_java_prints_them() {
    load("float-fuzz-seed-20261210.tsv.gz")
        .compare(ftoa)
        .assert_conforms();
}

#[test]
fn random_parse_inputs_match_java() {
    load("parse-fuzz-seed-20261210.tsv.gz")
        .compare(any_case)
        .assert_conforms();
}

#[test]
fn random_integer_inputs_match_java() {
    load("int-fuzz-seed-20261210.tsv.gz")
        .compare(any_case)
        .assert_conforms();
}

#[test]
fn random_big_decimal_inputs_match_java() {
    load("bigdecimal-fuzz-seed-20261210.tsv.gz")
        .compare(big_decimal)
        .assert_conforms();
}

#[test]
fn random_big_decimal_value_of_matches_java() {
    load("valueof-fuzz-seed-20261210.tsv.gz")
        .compare(value_of)
        .assert_conforms();
}

/// The FNV-1a digest the probe computes over one block of 2^24 float bit
/// patterns: the ASCII of each `Float.toString` and a newline.
fn float_block_digest(block: u32) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for offset in 0..1u32 << 24 {
        let text = float_to_string(f32::from_bits((block << 24) | offset));
        for byte in text.bytes().chain(std::iter::once(b'\n')) {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{hash:016x}")
}

const DIGEST_FILES: [&str; 4] = [
    "float-digest-000-064.tsv",
    "float-digest-064-128.tsv",
    "float-digest-128-192.tsv",
    "float-digest-192-256.tsv",
];

fn digest_case(case: &Case) -> Outcome {
    let block: u32 = case
        .identifier
        .strip_prefix("float-digest/")
        .and_then(|block| block.parse().ok())
        .expect("float-digest/BLOCK");
    Outcome::returned(&float_block_digest(block))
}

/// The block holding every positive subnormal float and the smallest
/// normals, where the two-digit rule of `Float.toString` applies.
#[test]
fn every_float_in_the_subnormal_block_prints_as_java_prints_it() {
    load(DIGEST_FILES[0])
        .compare_prefix("float-digest/0", digest_case)
        .assert_conforms();
}

/// All 2^32 float bit patterns (spec §10.1). Slow unoptimised; run with
/// `cargo test --release -p froe --test clean_room_number_text_tests -- --ignored`.
#[test]
#[ignore = "hashes all 2^32 floats; run in release"]
fn every_float_bit_pattern_prints_as_java_prints_it() {
    for name in DIGEST_FILES {
        let file = load(name);
        assert_eq!(file.cases.len(), 64, "{name}");
        let actual: Vec<Outcome> = std::thread::scope(|scope| {
            let handles: Vec<_> = file
                .cases
                .iter()
                .map(|case| scope.spawn(move || digest_case(case)))
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().expect("digest thread"))
                .collect()
        });
        let mut index = 0;
        file.compare(|_| {
            index += 1;
            actual[index - 1].clone()
        })
        .assert_conforms();
    }
}

/// The full local parity corpora (spec §8, process.md §4.5): every
/// `*.tsv.gz` the probe wrote into the directory named by
/// `FROE_WP2_PARITY_CORPUS` (an absolute path), for example ten runs of
/// `double-fuzz SEED 1000000` and one each of `parse-fuzz`, `int-fuzz` and
/// `bigdecimal-fuzz` with 10^6 inputs. Too large to commit; run with
/// `cargo test --release -p froe --test clean_room_number_text_tests -- --ignored`.
#[test]
#[ignore = "needs the uncommitted parity corpora; run in release"]
fn the_local_parity_corpora_match_java() {
    let Some(directory) = std::env::var_os("FROE_WP2_PARITY_CORPUS") else {
        return;
    };
    let mut files: Vec<_> = std::fs::read_dir(&directory)
        .expect("FROE_WP2_PARITY_CORPUS is a directory")
        .map(|entry| entry.expect("directory entry").path())
        .filter(|path| path.to_string_lossy().ends_with(".tsv.gz"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no *.tsv.gz in the parity directory");
    for path in files {
        let file = clean_room::load(&path.to_string_lossy());
        file.compare(any_case).assert_conforms();
        println!("{}: {} cases conform", path.display(), file.cases.len());
    }
}
