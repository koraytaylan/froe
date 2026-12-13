//! The clean-room differential harness, proved end to end on trivially
//! public behaviour (`String.hashCode`, `Integer.toString(int, int)`,
//! `Objects.checkIndex`) whose vectors `HarnessExampleProbe.java` recorded
//! in the pinned image, plus the harness's own escaping, decompression,
//! parsing, divergence reporting and probe lint.
//!
//! Spec: docs/clean-room/process.md §4 and docs/clean-room/harness.md.
//! References: the Java SE 21 Javadoc of the three methods; RFC 1951/1952.
//! Probe corpus: tests/fixtures/clean-room/harness-example/.
//! Written clean-room; no JDK or prior-port source consulted.

#![allow(
    unreachable_pub,
    reason = "test binaries have no external interface; pub only means module-visible"
)]

mod clean_room;

use clean_room::escape::{self, FieldError};
use clean_room::gzip::gunzip;
use clean_room::{Case, Outcome, VectorFile};

const HAND_PICKED: &str = "harness-example/harness-example.tsv";
const FUZZ: &str = "harness-example/harness-example-fuzz-seed-20261210.tsv.gz";

fn string_hash_code(case: &Case) -> Outcome {
    let text = case.input_text().expect("hash inputs are well-formed text");
    Outcome::returned_display(froe::hashing::utf16_string_hash(&text))
}

/// The two `int`s of an `a,b` input column.
fn integer_pair(case: &Case) -> (i32, i32) {
    let (first, second) = case.input.split_once(',').expect("an a,b input");
    (
        first.parse().expect("an int"),
        second.parse().expect("an int"),
    )
}

/// `Integer.toString(int, int)` per its Javadoc: a radix outside
/// `Character.MIN_RADIX..=MAX_RADIX` (2..=36) means 10; digits are
/// `0-9a-z`; a negative value gets a leading `-`.
fn integer_to_string(case: &Case) -> Outcome {
    let (value, radix) = integer_pair(case);
    let radix = if (2..=36).contains(&radix) {
        radix as u32
    } else {
        10
    };
    let mut magnitude = i64::from(value).unsigned_abs();
    let mut digits = Vec::new();
    loop {
        digits.push(char::from_digit((magnitude % u64::from(radix)) as u32, radix).expect("digit"));
        magnitude /= u64::from(radix);
        if magnitude == 0 {
            break;
        }
    }
    if value < 0 {
        digits.push('-');
    }
    Outcome::returned(&digits.iter().rev().collect::<String>())
}

/// `Objects.checkIndex(int, int)`: the index when `0 <= index < length`;
/// otherwise the exception the probe recorded.
fn objects_check_index(case: &Case) -> Outcome {
    let (index, length) = integer_pair(case);
    if (0..length).contains(&index) {
        Outcome::returned_display(index)
    } else {
        Outcome::threw(
            "java.lang.IndexOutOfBoundsException",
            &format!("Index {index} out of bounds for length {length}"),
        )
    }
}

/// The probe returns its input unchanged, so this checks that escaping
/// and unescaping are inverse for every class of UTF-16 content.
fn escape_identity(case: &Case) -> Outcome {
    match case.input_utf16() {
        Ok(units) => Outcome::returned_utf16(&units),
        Err(FieldError::Null) => Outcome::returned_null(),
        Err(error) => panic!("{}: {error:?}", case.identifier),
    }
}

#[test]
fn string_hash_code_matches_java_on_hand_picked_cases() {
    clean_room::load(HAND_PICKED)
        .compare_prefix("string-hash-code/", string_hash_code)
        .assert_conforms();
}

#[test]
fn integer_to_string_matches_java_for_every_radix_class() {
    clean_room::load(HAND_PICKED)
        .compare_prefix("integer-to-string/", integer_to_string)
        .assert_conforms();
}

#[test]
fn objects_check_index_matches_java_exception_class_and_message() {
    let vectors = clean_room::load(HAND_PICKED);
    let comparison = vectors.compare_prefix("objects-check-index/", objects_check_index);
    comparison.assert_conforms();
    let thrown = vectors
        .cases
        .iter()
        .filter(|case| matches!(case.expected, Outcome::Threw { .. }))
        .count();
    assert_eq!(thrown, 5, "the corpus must exercise exception rows");
}

#[test]
fn escaping_round_trips_lone_surrogates_controls_and_null() {
    clean_room::load(HAND_PICKED)
        .compare_prefix("escape-identity/", escape_identity)
        .assert_conforms();
}

#[test]
fn string_hash_code_matches_java_on_the_seeded_fuzz_corpus() {
    let vectors = clean_room::load(FUZZ);
    assert_eq!(vectors.seed(), Some(20_261_210));
    assert_eq!(vectors.cases.len(), 5000);
    assert_eq!(vectors.metadata["java.runtime.version"], "21.0.10+7-LTS");
    vectors.compare(string_hash_code).assert_conforms();
}

#[test]
fn probes_use_only_public_api() {
    let root = clean_room::fixture_root();
    let findings = clean_room::forbidden_probe_lines(&root);
    assert!(
        findings.is_empty(),
        "probe sources use non-public API markers (process.md §2.1.5):\n{}",
        findings.join("\n")
    );
    assert_ne!(
        clean_room::probe_sources(&root),
        Vec::<std::path::PathBuf>::new()
    );
}

#[test]
fn the_probe_lint_reports_every_process_marker() {
    let directory = std::env::temp_dir().join(format!("froe-probe-lint-{}", std::process::id()));
    std::fs::create_dir_all(directory.join("nested")).expect("temporary directory");
    let markers = [
        "jdk.internal.misc.VM",
        "sun.misc.Unsafe",
        "field.setAccessible(true)",
        "--add-opens",
    ];
    let source = markers.map(|marker| format!("// {marker}\n")).concat();
    std::fs::write(
        directory.join("nested/Bad.java"),
        format!("class Bad {{}}\n{source}"),
    )
    .expect("write probe");
    std::fs::write(directory.join("notes.txt"), "sun.misc.Unsafe").expect("write non-probe");
    let findings = clean_room::forbidden_probe_lines(&directory);
    std::fs::remove_dir_all(&directory).expect("remove temporary directory");
    assert_eq!(findings.len(), markers.len(), "{findings:#?}");
    for (finding, line) in findings.iter().zip(2..) {
        assert!(finding.contains(&format!("Bad.java:{line}: ")), "{finding}");
    }
}

#[test]
fn a_diverging_implementation_is_reported_by_case_id_and_field() {
    let vectors = clean_room::load(HAND_PICKED);
    let comparison = vectors.compare_prefix("objects-check-index/", |case| {
        let (index, _) = integer_pair(case);
        Outcome::returned_display(index)
    });
    assert_eq!(
        comparison.divergences.len(),
        15,
        "5 thrown cases x 3 fields"
    );
    let report = comparison.to_string();
    assert!(report.contains("5 of 7 cases diverge"), "{report}");
    assert!(report.contains("objects-check-index/3/3 (line"), "{report}");
    assert!(
        report.contains("exception_class expected \"java.lang.IndexOutOfBoundsException\""),
        "{report}"
    );
    let panic = std::panic::catch_unwind(|| comparison.assert_conforms());
    assert!(panic.is_err());
}

#[test]
fn a_prefix_selecting_no_cases_fails() {
    let vectors = clean_room::load(HAND_PICKED);
    let comparison = vectors.compare_prefix("no-such-operation/", |_| Outcome::returned_null());
    assert_eq!(comparison.compared, 0);
    assert!(std::panic::catch_unwind(|| comparison.assert_conforms()).is_err());
}

const VALID_FILE: &str = "# probe: Test\ncase_id\tinput\tresult\texception_class\texception_message\n\
                          a\tx\t1\t\\N\t\\N\nb\t\\N\t\\N\tjava.lang.Error\t\\N\n# end: 2\n";

#[test]
fn a_vector_file_parses_returns_throws_and_null_messages() {
    let file = VectorFile::parse("valid", VALID_FILE).expect("valid file");
    assert_eq!(file.metadata["probe"], "Test");
    assert_eq!(file.cases[0].expected, Outcome::returned("1"));
    assert_eq!(
        file.cases[1].expected,
        Outcome::threw_without_message("java.lang.Error")
    );
    assert_eq!(file.cases[1].input_text(), Err(FieldError::Null));
}

#[test]
fn a_truncated_vector_file_is_refused() {
    let truncated = VALID_FILE.trim_end_matches("# end: 2\n");
    let error = VectorFile::parse("truncated", truncated).expect_err("no trailer");
    assert!(error.contains("no '# end' trailer"), "{error}");
    let miscounted = VALID_FILE.replace("# end: 2", "# end: 3");
    let error = VectorFile::parse("miscounted", &miscounted).expect_err("bad count");
    assert!(
        error.contains("trailer says 3 cases, file has 2"),
        "{error}"
    );
}

#[test]
fn duplicate_case_ids_are_refused() {
    let duplicated = VALID_FILE.replace("b\t\\N", "a\t\\N");
    let error = VectorFile::parse("duplicated", &duplicated).expect_err("duplicate");
    assert!(error.contains("duplicate case id a"), "{error}");
}

#[test]
fn a_row_both_returning_and_throwing_is_refused() {
    let both = VALID_FILE.replace("a\tx\t1\t\\N", "a\tx\t1\tjava.lang.Error");
    let error = VectorFile::parse("both", &both).expect_err("ambiguous row");
    assert!(error.contains("either return or throw"), "{error}");
}

#[test]
fn escape_matches_the_probe_format() {
    assert_eq!(
        escape::escape("a\\b\tc\n\r\u{7f}é😀"),
        "a\\\\b\\tc\\n\\r\\u007F\\u00E9\\uD83D\\uDE00"
    );
    assert_eq!(escape::escape_utf16(&[0xD800, 0x41]), "\\uD800A");
    assert_eq!(escape::unescape_utf16("\\uD800A"), Ok(vec![0xD800, 0x41]));
    assert_eq!(escape::unescape("\\uD800"), Err(FieldError::LoneSurrogate));
    assert_eq!(escape::unescape("\\u+0FF"), Err(FieldError::Malformed(0)));
    assert_eq!(escape::unescape("tab\there"), Err(FieldError::Malformed(3)));
    assert_eq!(escape::decode_hex("00ff7A"), Ok(vec![0x00, 0xFF, 0x7A]));
    assert_eq!(escape::decode_hex("+f"), Err(FieldError::BadHex));
    assert_eq!(escape::encode_hex(&[0x00, 0xAB]), "00ab");
}

#[test]
fn gunzip_reads_fixed_huffman_stored_and_empty_members() {
    let fixed = [
        0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x03, 0xcb, 0x48, 0xcd, 0xc9, 0xc9,
        0x57, 0xc8, 0x40, 0x90, 0x00, 0x80, 0x88, 0xf9, 0xe5, 0x11, 0x00, 0x00, 0x00,
    ];
    assert_eq!(gunzip(&fixed).unwrap(), b"hello hello hello");
    let zeros = [
        0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x03, 0x63, 0x60, 0x18, 0x05, 0xc4,
        0x02, 0x00, 0xd2, 0x8f, 0x34, 0xb5, 0x2c, 0x01, 0x00, 0x00,
    ];
    assert_eq!(gunzip(&zeros).unwrap(), vec![0; 300]);
    let stored = [
        0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03, 0x01, 0x03, 0x00, 0xfc, 0xff,
        b'a', b'b', b'c', 0xc2, 0x41, 0x24, 0x35, 0x03, 0x00, 0x00, 0x00,
    ];
    assert_eq!(gunzip(&stored).unwrap(), b"abc");
    let empty = [
        0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x04, 0x03, 0x03, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00,
    ];
    assert_eq!(gunzip(&empty).unwrap(), b"");
}

#[test]
fn gunzip_refuses_damaged_members() {
    let good = [
        0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03, 0x01, 0x03, 0x00, 0xfc, 0xff,
        b'a', b'b', b'c', 0xc2, 0x41, 0x24, 0x35, 0x03, 0x00, 0x00, 0x00,
    ];
    let reason = |bytes: &[u8]| gunzip(bytes).expect_err("damaged").0;
    let mut bad_crc = good;
    bad_crc[18] ^= 1;
    assert_eq!(reason(&bad_crc), "gzip CRC-32 mismatch");
    let mut bad_length = good;
    bad_length[13] ^= 1;
    assert_eq!(reason(&bad_length), "stored block LEN and NLEN disagree");
    assert_eq!(reason(&good[..good.len() - 1]), "truncated gzip trailer");
    let mut trailing = good.to_vec();
    trailing.push(0);
    assert_eq!(reason(&trailing), "data after the gzip member");
    let mut reserved_type = good;
    reserved_type[10] = 0x07;
    assert_eq!(reason(&reserved_type), "reserved deflate block type");
}
