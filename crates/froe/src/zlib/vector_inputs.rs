//! The seeded inputs and call patterns of the image-generated vectors in
//! `tests/fixtures/zlib-deflate/`, mirroring `ZlibVectors.java` there
//! step for step: the same `SplitMix64` stream, the same draws in the same
//! order.

use super::{
    CompressionLevel, Deflater, FlushMode, LuceneHighCompressionCompressor, Strategy, Wrapper,
};

/// `SplitMix64`, as `ZlibVectors.SplitMix`.
pub(super) struct SplitMix(u64);

impl SplitMix {
    pub(super) fn new(seed: i64) -> Self {
        Self(seed as u64)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// `Long.remainderUnsigned(next(), bound)`.
    fn below(&mut self, bound: u64) -> usize {
        (self.next() % bound) as usize
    }

    pub(super) fn next_byte(&mut self) -> u8 {
        self.next() as u8
    }
}

/// `ZlibVectors.WORDS`.
const WORDS: [&str; 54] = [
    "the",
    "of",
    "and",
    "to",
    "in",
    "a",
    "is",
    "that",
    "for",
    "it",
    "as",
    "was",
    "with",
    "be",
    "by",
    "on",
    "not",
    "he",
    "this",
    "are",
    "or",
    "his",
    "from",
    "at",
    "which",
    "but",
    "have",
    "an",
    "had",
    "they",
    "you",
    "were",
    "their",
    "one",
    "all",
    "we",
    "can",
    "her",
    "has",
    "there",
    "been",
    "if",
    "more",
    "jcr:content",
    "sling:resourceType",
    "oak:index",
    "lucene",
    "repository",
    "segment",
    "compaction",
    "Überprüfung",
    "naïve",
    "日本語",
    "content/dam",
];

fn append_text(output: &mut Vec<u8>, random: &mut SplitMix, target: usize) {
    while output.len() < target {
        output.extend_from_slice(WORDS[random.below(WORDS.len() as u64)].as_bytes());
        match random.below(16) {
            0 => output.extend_from_slice(b".\n"),
            1 => output.extend_from_slice(b", "),
            _ => output.push(b' '),
        }
    }
}

/// `ZlibVectors.input(kind, size, seed)`.
pub(super) fn input(kind: &str, size: usize, seed: i64) -> Vec<u8> {
    let mut random = SplitMix::new(seed);
    let mut output = Vec::with_capacity(size + 64);
    match kind {
        "zeros" => output.resize(size, 0),
        "random" => output.extend((0..size).map(|_| random.next_byte())),
        "text" => append_text(&mut output, &mut random, size),
        "repeat" => {
            let length = 1 + random.below(300);
            let pattern: Vec<u8> = (0..length).map(|_| random.next_byte()).collect();
            for index in 0..size {
                let mut byte = pattern[index % length];
                if random.below(64) == 0 {
                    byte = random.next_byte();
                }
                output.push(byte);
            }
        }
        "runs" => {
            while output.len() < size {
                let byte = random.next_byte();
                let run = 1 + random.below(600);
                output.resize(output.len() + run, byte);
            }
        }
        "lowentropy" => output.extend((0..size).map(|_| b'a' + random.below(4) as u8)),
        "sparse" => {
            for _ in 0..size {
                let byte = if random.below(32) == 0 {
                    random.next_byte()
                } else {
                    0
                };
                output.push(byte);
            }
        }
        "mixed" => append_mixed(&mut output, &mut random, size),
        "toofar" => {
            output.extend_from_slice(&[0xff, 1, 2, 3]);
            output.extend((0..size - 9).map(|_| random.next_byte() | 0x80));
            output.extend_from_slice(&[1, 2, 3, 4, 5]);
        }
        _ => panic!("unknown input kind {kind}"),
    }
    output.truncate(size);
    output
}

fn append_mixed(output: &mut Vec<u8>, random: &mut SplitMix, size: usize) {
    while output.len() < size {
        let segment = random.below(3);
        let length = 1 + random.below(2000);
        let target = output.len() + length;
        match segment {
            0 => output.extend((0..length).map(|_| random.next_byte())),
            1 => append_text(output, random, target),
            _ => {
                let byte = random.next_byte();
                output.resize(target, byte);
            }
        }
    }
}

/// Java's `String.hashCode` for ASCII text.
pub(super) fn java_string_hash(text: &str) -> i32 {
    text.bytes().fold(0i32, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(i32::from(byte))
    })
}

fn level(value: i32) -> CompressionLevel {
    CompressionLevel::new(value).expect("vector levels are valid")
}

pub(super) fn strategy(value: u8) -> Strategy {
    match value {
        0 => Strategy::Default,
        1 => Strategy::Filtered,
        _ => Strategy::HuffmanOnly,
    }
}

/// One `ZlibVectors.drive` call pattern.
pub(super) struct Recipe<'a> {
    pub(super) driver: &'a str,
    pub(super) level: i32,
    pub(super) strategy: Strategy,
    pub(super) wrapper: Wrapper,
}

/// Bound on calls per loop, as the generator's `GUARD`.
const GUARD: usize = 5_000_000;

fn one_shot(deflater: &mut Deflater, input: &[u8], length: usize, output: &mut Vec<u8>) {
    let mut buffer = vec![0; length];
    deflater.set_input(input);
    deflater.finish();
    for _ in 0..GUARD {
        if deflater.finished() {
            return;
        }
        let count = deflater
            .deflate(&mut buffer, FlushMode::None)
            .expect("deflate");
        output.extend_from_slice(&buffer[..count]);
    }
    panic!("no progress");
}

fn feed(
    deflater: &mut Deflater,
    input: &[u8],
    length: usize,
    flush: FlushMode,
    output: &mut Vec<u8>,
) {
    let mut buffer = vec![0; length];
    deflater.set_input(input);
    for _ in 0..GUARD {
        let count = deflater.deflate(&mut buffer, flush).expect("deflate");
        output.extend_from_slice(&buffer[..count]);
        if deflater.needs_input() && count != length {
            return;
        }
    }
    panic!("no progress");
}

fn finish(deflater: &mut Deflater, length: usize, output: &mut Vec<u8>) {
    let mut buffer = vec![0; length];
    deflater.finish();
    for _ in 0..GUARD {
        if deflater.finished() {
            return;
        }
        let count = deflater
            .deflate(&mut buffer, FlushMode::None)
            .expect("deflate");
        output.extend_from_slice(&buffer[..count]);
    }
    panic!("no progress");
}

fn flush_mode(value: &str) -> FlushMode {
    match value {
        "0" => FlushMode::None,
        "2" => FlushMode::Sync,
        _ => FlushMode::Full,
    }
}

fn number(value: &str) -> usize {
    value.parse().expect("numeric driver field")
}

/// `ZlibVectors.drive`: replay a call pattern through [`Deflater`].
pub(super) fn drive(recipe: &Recipe, input: &[u8]) -> Vec<u8> {
    let parts: Vec<&str> = recipe.driver.split(':').collect();
    let mut output = Vec::new();
    let mut deflater = Deflater::new(level(recipe.level), recipe.wrapper);
    deflater.set_strategy(recipe.strategy);
    match parts[0] {
        "O" => one_shot(&mut deflater, input, number(parts[1]), &mut output),
        "C" => {
            let (chunk, length) = (number(parts[1]), number(parts[2]));
            for piece in input.chunks(chunk) {
                feed(
                    &mut deflater,
                    piece,
                    length,
                    flush_mode(parts[3]),
                    &mut output,
                );
            }
            finish(&mut deflater, length, &mut output);
        }
        "P" => {
            let split = number(parts[1]).min(input.len());
            let length = number(parts[2]);
            feed(
                &mut deflater,
                &input[..split],
                length,
                FlushMode::None,
                &mut output,
            );
            deflater.set_level(level(parts[3].parse().expect("level")));
            deflater.set_strategy(strategy(parts[4].parse().expect("strategy")));
            feed(
                &mut deflater,
                &input[split..],
                length,
                FlushMode::None,
                &mut output,
            );
            finish(&mut deflater, length, &mut output);
        }
        "R" => {
            let length = number(parts[1]);
            let (first, second) = input.split_at(input.len() / 2);
            one_shot(&mut deflater, first, length, &mut output);
            deflater.reset();
            one_shot(&mut deflater, second, length, &mut output);
        }
        "L" => {
            let pieces = number(parts[1]);
            let mut compressor = LuceneHighCompressionCompressor::new();
            for piece in 0..pieces {
                let from = input.len() * piece / pieces;
                let to = input.len() * (piece + 1) / pieces;
                output.extend(compressor.compress(&input[from..to]));
            }
        }
        _ => panic!("unknown driver {}", recipe.driver),
    }
    output
}
