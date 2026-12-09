//! The port against vectors the pinned image's JDK 21 `Deflater`/`Inflater`
//! and Lucene 4.7.2 `CompressionMode.HIGH_COMPRESSION` produced; see
//! `tests/fixtures/zlib-deflate/README.md` for how they were generated.

use std::collections::HashMap;

use super::vector_inputs::{Recipe, SplitMix, drive, input, java_string_hash, strategy};
use super::{CompressionLevel, Deflater, FlushMode, InflateOutcome, Wrapper, inflate};
use crate::sha256::{Sha256, lower_hex};

const DEFLATE_VECTORS: &str = include_str!("../../tests/fixtures/zlib-deflate/deflate-vectors.tsv");
const BOUNDARY_VECTORS: &str =
    include_str!("../../tests/fixtures/zlib-deflate/deflate-boundary-vectors.tsv");
const INFLATE_VECTORS: &str = include_str!("../../tests/fixtures/zlib-deflate/inflate-vectors.tsv");

/// The first 64 bits of the SHA-256, as the generator records them.
fn digest_prefix(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    lower_hex(&hasher.finish()[..8])
}

fn wrapper(field: &str) -> Wrapper {
    if field == "r" {
        Wrapper::Raw
    } else {
        Wrapper::Zlib
    }
}

/// Inputs shared by many vectors, built once.
#[derive(Default)]
struct Inputs(HashMap<(String, usize, i64), Vec<u8>>);

impl Inputs {
    fn get(&mut self, kind: &str, size: usize, seed: i64) -> &[u8] {
        self.0
            .entry((kind.to_owned(), size, seed))
            .or_insert_with(|| input(kind, size, seed))
    }
}

/// Replay every deflate vector `select` picks; returns how many ran.
fn check_deflate_vectors(select: impl Fn(&str, usize) -> bool) -> usize {
    check_vectors(DEFLATE_VECTORS, select)
}

/// Replay every vector of `vectors` that `select` picks.
fn check_vectors(vectors: &str, select: impl Fn(&str, usize) -> bool) -> usize {
    let mut inputs = Inputs::default();
    let mut failures = Vec::new();
    let mut checked = 0;
    for line in vectors.lines().filter(|line| !line.starts_with('#')) {
        let fields: Vec<&str> = line.split('\t').collect();
        let size: usize = fields[1].parse().expect("size");
        if !select(fields[3], size) {
            continue;
        }
        let recipe = Recipe {
            driver: fields[3],
            level: fields[4].parse().expect("level"),
            strategy: strategy(fields[5].parse().expect("strategy")),
            wrapper: wrapper(fields[6]),
        };
        let source = inputs.get(fields[0], size, fields[2].parse().expect("seed"));
        let output = drive(&recipe, source);
        let actual = format!("{}\t{}", output.len(), digest_prefix(&output));
        let expected = format!("{}\t{}", fields[7], fields[8]);
        if actual != expected {
            failures.push(format!("{line} -> {actual}"));
        }
        checked += 1;
    }
    assert!(
        failures.is_empty(),
        "{} of {checked} vectors differ, first: {:#?}",
        failures.len(),
        &failures[..failures.len().min(5)]
    );
    checked
}

const LARGE: usize = 100_000;

#[test]
fn one_shot_deflate_matches_the_image_at_every_level_and_strategy() {
    let checked = check_deflate_vectors(|driver, size| driver.starts_with("O:") && size < LARGE);
    assert!(checked > 7_000, "only {checked} vectors");
}

#[test]
fn chunked_and_flushed_deflate_matches_the_image() {
    let checked = check_deflate_vectors(|driver, size| driver.starts_with("C:") && size < LARGE);
    assert!(checked > 300, "only {checked} vectors");
}

#[test]
fn mid_stream_parameter_changes_match_the_image() {
    let checked = check_deflate_vectors(|driver, _| driver.starts_with("P:"));
    assert!(checked > 150, "only {checked} vectors");
}

#[test]
fn reuse_after_reset_matches_the_image() {
    let checked = check_deflate_vectors(|driver, _| driver.starts_with("R:"));
    assert!(checked > 150, "only {checked} vectors");
}

#[test]
fn lucene_high_compression_matches_the_image() {
    let checked = check_deflate_vectors(|driver, _| driver.starts_with("L:"));
    assert!(checked > 200, "only {checked} vectors");
}

#[test]
fn large_inputs_match_the_image() {
    let checked = check_deflate_vectors(|driver, size| !driver.starts_with("L:") && size >= LARGE);
    assert!(checked > 300, "only {checked} vectors");
}

#[test]
fn length_three_matches_around_the_too_far_distance_match_the_image() {
    let checked = check_vectors(BOUNDARY_VECTORS, |_, size| size < 5_000);
    assert_eq!(checked, 110);
}

#[test]
fn stored_blocks_around_the_direct_copy_size_match_the_image() {
    let checked = check_vectors(BOUNDARY_VECTORS, |_, size| size >= 5_000);
    assert_eq!(checked, 20);
}

/// `ZlibVectors.InflateVectors.mutate`.
fn mutate(source: &[u8], mutation: &str, seed: i64) -> Vec<u8> {
    let parts: Vec<&str> = mutation.split(':').collect();
    let mut random = SplitMix::new(seed);
    let number = |index: usize| -> usize { parts[index].parse().expect("mutation number") };
    match parts[0] {
        "K" => source.to_vec(),
        "T" => source[..number(1)].to_vec(),
        "F" => {
            let mut copy = source.to_vec();
            let bit = number(1);
            copy[bit / 8] ^= 1 << (bit % 8);
            copy
        }
        "S" => {
            let mut copy = source.to_vec();
            copy[number(1)] = number(2) as u8;
            copy
        }
        "A" => {
            let mut copy = source.to_vec();
            copy.extend((0..number(1)).map(|_| random.next_byte()));
            copy
        }
        "G" => (0..number(1)).map(|_| random.next_byte()).collect(),
        "H" => {
            let hex = parts.get(1).copied().unwrap_or("");
            (0..hex.len() / 2)
                .map(|index| u8::from_str_radix(&hex[2 * index..2 * index + 2], 16).expect("hex"))
                .collect()
        }
        _ => panic!("unknown mutation {mutation}"),
    }
}

/// The generator's verdict line for `outcome`.
fn verdict(outcome: &Result<InflateOutcome, super::InflateError>, input_length: usize) -> String {
    match outcome {
        Ok(InflateOutcome::Finished { output, consumed }) => format!(
            "F\t{}\t{}\t{}",
            output.len(),
            digest_prefix(output),
            input_length - consumed
        ),
        Ok(InflateOutcome::NeedsInput { output }) => {
            format!("N\t{}\t{}\t-", output.len(), digest_prefix(output))
        }
        Ok(InflateOutcome::NeedsDictionary {
            dictionary_identifier,
        }) => format!("D\t0\t-\t{dictionary_identifier:x}"),
        Err(error) => format!("E\t0\t-\t{}", error.zlib_message()),
    }
}

#[test]
fn inflate_verdicts_match_the_image_on_valid_truncated_and_damaged_streams() {
    let mut failures = Vec::new();
    let mut checked = 0;
    for line in INFLATE_VECTORS
        .lines()
        .filter(|line| !line.starts_with('#'))
    {
        let fields: Vec<&str> = line.split('\t').collect();
        let (kind, size) = (fields[0], fields[1].parse::<usize>().expect("size"));
        let seed: i64 = fields[2].parse().expect("seed");
        let mutation = fields[6];
        let source = if mutation.starts_with("H:") {
            Vec::new()
        } else {
            let recipe = Recipe {
                driver: &format!("O:{}", 2 * size + 1024),
                level: fields[3].parse().expect("level"),
                strategy: strategy(fields[4].parse().expect("strategy")),
                wrapper: wrapper(fields[5]),
            };
            drive(&recipe, &input(kind, size, seed))
        };
        let mutation_seed = seed.wrapping_add(i64::from(java_string_hash(mutation)));
        let damaged = mutate(&source, mutation, mutation_seed);
        let outcome = inflate(&damaged, wrapper(fields[5]), 1 << 24);
        let actual = verdict(&outcome, damaged.len());
        let expected = fields[7..].join("\t");
        if actual != expected {
            failures.push(format!("{line} -> {actual}"));
        }
        checked += 1;
    }
    assert!(
        failures.is_empty(),
        "{} of {checked} vectors differ, first: {:#?}",
        failures.len(),
        &failures[..failures.len().min(8)]
    );
    assert!(checked > 1_000, "only {checked} vectors");
}

#[test]
fn inflate_refuses_output_past_its_limit() {
    let mut deflater = Deflater::new(CompressionLevel::BEST_COMPRESSION, Wrapper::Raw);
    deflater.set_input(&[0; 1000]);
    deflater.finish();
    let mut buffer = [0; 64];
    let length = deflater
        .deflate(&mut buffer, FlushMode::None)
        .expect("deflate");
    let stream = &buffer[..length];
    assert!(matches!(
        inflate(stream, Wrapper::Raw, 1000),
        Ok(InflateOutcome::Finished { ref output, .. }) if output.len() == 1000
    ));
    assert_eq!(
        inflate(stream, Wrapper::Raw, 999),
        Err(super::InflateError::OutputLimitExceeded { limit: 999 })
    );
}
