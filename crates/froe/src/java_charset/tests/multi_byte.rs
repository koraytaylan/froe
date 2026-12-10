//! The clean-room probe vectors of the multi-byte charsets
//! (`tests/fixtures/clean-room/wp4b-charsets/`, `MultiByteProbe.java`):
//! hand-picked inputs, every x-ISCII91 byte pair, seeded fuzz, and the
//! step tables replayed through the decoder.

use super::probes::clean_room::{self, Case, Outcome};
use clean_room::escape::escape_utf16;

use crate::java_charset::multi_byte::{Family, trie};
use crate::java_charset::trie::Cell;
use crate::java_charset::{Availability, Charset, CoderResult};

fn coded(result: Result<Vec<u16>, CoderResult>) -> String {
    match result {
        Ok(units) => escape_utf16(&units),
        Err(CoderResult::Malformed(length)) => format!("malformed:{length}"),
        Err(CoderResult::Unmappable(length)) => format!("unmappable:{length}"),
        Err(other) => format!("{other:?}"),
    }
}

/// A replacing decode over the windows `[0, split)` and the rest, then a
/// flush, as the probe's `splitDecode`.
fn split_decode(charset: Charset, bytes: &[u8], split: usize) -> Vec<u16> {
    let mut decoder = charset.new_decoder();
    let mut output = vec![0; bytes.len() * 4 + 16];
    let (mut read, mut written) = (0, 0);
    let first = decoder.decode(&bytes[..split], &mut read, &mut output, &mut written, false);
    assert_eq!(first, CoderResult::Underflow);
    let rest = &bytes[read..];
    let mut read = 0;
    let second = decoder.decode(rest, &mut read, &mut output, &mut written, true);
    assert_eq!(second, CoderResult::Underflow);
    assert_eq!(
        decoder.flush(&mut output, &mut written),
        CoderResult::Underflow
    );
    output.truncate(written);
    output
}

/// The probe's `outcome`: `R:<REPLACE> P:<REPORT> S<k>:<split REPLACE>`.
fn outcome(charset: Charset, bytes: &[u8], split: usize) -> String {
    let replaced = charset.decode_complete(bytes);
    let reported = coded(charset.new_reporting_decoder().decode_all(bytes));
    format!(
        "R:{} P:{reported} S{split}:{}",
        escape_utf16(&replaced),
        escape_utf16(&split_decode(charset, bytes, split))
    )
}

/// The case id's charset: its second segment.
fn charset_of(case: &Case) -> Charset {
    Charset::fixed(case.identifier.split('/').nth(1).expect("a charset"))
}

#[test]
fn hand_picked_inputs_match_the_image() {
    clean_room::load("wp4b-charsets/cases.tsv.gz")
        .compare_prefix("case/", |case| {
            let split = case
                .identifier
                .rsplit('/')
                .next()
                .and_then(|split| split.parse().ok())
                .expect("a split");
            let bytes = case.input_bytes().expect("hex");
            Outcome::returned(&outcome(charset_of(case), &bytes, split))
        })
        .assert_conforms();
}

#[test]
fn iscii_pairs_match_the_image() {
    let charset = Charset::fixed("x-ISCII91");
    clean_room::load("wp4b-charsets/iscii-pairs.tsv.gz")
        .compare_prefix("iscii/", |case| {
            let bytes = case.input_bytes().expect("hex");
            let streamed = charset.decode(&bytes, Availability::Remaining);
            Outcome::returned(&format!(
                "{} I:{}",
                outcome(charset, &bytes, 1),
                escape_utf16(&streamed)
            ))
        })
        .assert_conforms();
}

/// The committed fuzz subset, or the file `FROE_WP4B_FUZZ` names (the full
/// local run).
#[test]
fn fuzz_matches_the_image() {
    let path = std::env::var("FROE_WP4B_FUZZ")
        .unwrap_or_else(|_| "wp4b-charsets/fuzz-seed-20261212.tsv.gz".into());
    clean_room::load(&path)
        .compare_prefix("fuzz/", |case| {
            // "fuzz/<index>/<split>/<charset>"
            let parts: Vec<&str> = case.identifier.split('/').collect();
            let [_, _, split, name] = parts[..] else {
                panic!("case id {}", case.identifier);
            };
            let split = split.parse().expect("a split");
            let bytes = case.input_bytes().expect("hex");
            Outcome::returned(&outcome(Charset::fixed(name), &bytes, split))
        })
        .assert_conforms();
}

/// What a reporting decoder does with `bytes` as one step from a fresh
/// state: the cell the tables record for them.
fn replayed(charset: Charset, bytes: &[u8], room: usize) -> (CoderResult, usize, Vec<u16>) {
    let mut decoder = charset.new_reporting_decoder();
    let mut output = vec![0; room];
    let (mut read, mut written) = (0, 0);
    let result = decoder.decode(bytes, &mut read, &mut output, &mut written, false);
    output.truncate(written);
    (result, read, output)
}

/// Every cell of every stateless charset's tables, replayed through the
/// decoder with ample and with no output room: the loop over the tables
/// does what each cell says.
#[test]
fn stateless_tables_replay_through_the_decoder() {
    let mut checked = 0;
    for charset in Charset::available() {
        if Family::of(charset.name()) != Some(Family::Stateless) || charset.name() == "GB18030" {
            continue;
        }
        let trie = trie(charset.name());
        let mut paths = vec![(Vec::new(), trie.root("initial"))];
        let mut seen = std::collections::HashSet::new();
        while let Some((path, row)) = paths.pop() {
            if !seen.insert(row) {
                continue;
            }
            for byte in 0..=255_u8 {
                let mut bytes = path.clone();
                bytes.push(byte);
                let cell = trie.row(row)[usize::from(byte)];
                let (ample, read, units) = replayed(charset, &bytes, 8);
                let (tight, _, _) = replayed(charset, &bytes, 0);
                checked += 1;
                match cell {
                    Cell::Need { row, full_first } => {
                        assert_eq!((ample, read), (CoderResult::Underflow, 0), "{bytes:02x?}");
                        let want = if full_first {
                            CoderResult::Overflow
                        } else {
                            CoderResult::Underflow
                        };
                        assert_eq!(tight, want, "{} {bytes:02x?}", charset.name());
                        paths.push((bytes, row));
                    }
                    Cell::Map { units: want, count } => {
                        assert_eq!(units, want[..usize::from(count)], "{bytes:02x?}");
                        assert_eq!(read, bytes.len());
                        assert_eq!(tight, CoderResult::Overflow);
                    }
                    Cell::Error {
                        malformed,
                        length,
                        full_first,
                    } => {
                        let error = if malformed {
                            CoderResult::Malformed(usize::from(length))
                        } else {
                            CoderResult::Unmappable(usize::from(length))
                        };
                        assert_eq!(ample, error, "{bytes:02x?}");
                        assert_eq!(
                            tight,
                            if full_first {
                                CoderResult::Overflow
                            } else {
                                error
                            }
                        );
                    }
                    Cell::Shift { .. } | Cell::Linear => panic!("{bytes:02x?}: {cell:?}"),
                }
            }
        }
    }
    assert!(checked > 1_000_000, "{checked} cells");
}
