//! The bidi port against the image's `java.text.Bidi`,
//! `PDFTextStripper.handleDirection` and
//! `TextPosition.getVisuallyOrderedUnicode`
//! (`tests/fixtures/tika/pdf-text/bidi-vectors.txt`).

use std::fmt::Write as _;

use super::{Bidi, handle_direction, visually_ordered_unicode};
use crate::sha256::{Sha256, lower_hex};

/// The vectors' lines per digest.
const CHUNK: usize = 1000;
/// The random strings the generator draws.
const RANDOM_COUNT: usize = 50_000;
/// The generator's `java.util.Random` seed.
const SEED: i64 = 20_261_209;
/// `PdfBidiVectors.CRAFTED`: the code points added to each pool's first
/// one to make the alphabet of the exhaustive strings.
const CRAFTED: [u32; 21] = [
    0x29, 0x5B, 0x5D, 0x2329, 0x3009, 0x202B, 0x202C, 0x202E, 0x2067, 0x2068, 0x2069, 0x627, 0x661,
    0x66B, 0x2D, 0x24, 0x2C, 0x5B0, 0x0D, 0x3C, 0x10800,
];

/// `java.util.Random`.
struct JavaRandom {
    /// The 48-bit state.
    seed: i64,
}

impl JavaRandom {
    /// The state mask.
    const MASK: i64 = (1 << 48) - 1;
    /// The multiplier.
    const MULTIPLIER: i64 = 0x5_DEEC_E66D;

    /// `new Random(seed)`.
    fn new(seed: i64) -> Self {
        Self {
            seed: (seed ^ Self::MULTIPLIER) & Self::MASK,
        }
    }

    /// `next(bits)`.
    fn next(&mut self, bits: u32) -> i32 {
        self.seed = self.seed.wrapping_mul(Self::MULTIPLIER).wrapping_add(0xB) & Self::MASK;
        (self.seed >> (48 - bits)) as i32
    }

    /// `nextInt(bound)`.
    fn next_int(&mut self, bound: i32) -> i32 {
        let mut random = self.next(31);
        let mask = bound - 1;
        if bound & mask == 0 {
            return ((i64::from(bound) * i64::from(random)) >> 31) as i32;
        }
        let mut unsigned = random;
        loop {
            random = unsigned % bound;
            if unsigned.wrapping_sub(random).wrapping_add(mask) >= 0 {
                return random;
            }
            unsigned = self.next(31);
        }
    }
}

/// `StringBuilder.appendCodePoint`.
fn append_code_point(units: &mut Vec<u16>, code_point: u32) {
    if code_point > 0xFFFF {
        let offset = code_point - 0x10000;
        units.push((0xD800 + (offset >> 10)) as u16);
        units.push((0xDC00 + (offset & 0x3FF)) as u16);
    } else {
        units.push(code_point as u16);
    }
}

/// Units as hex, `-` when empty.
fn hex(units: &[u16]) -> String {
    if units.is_empty() {
        return "-".to_owned();
    }
    units.iter().fold(String::new(), |mut text, unit| {
        let _ = write!(text, "{unit:04x}");
        text
    })
}

/// The generator's line for one string.
fn line(set: &str, text: &[u16]) -> String {
    let bidi = Bidi::new(text);
    let mut levels = String::new();
    for index in 0..text.len() {
        let _ = write!(levels, "{:02x}", bidi.level_at(index));
    }
    let runs: Vec<String> = bidi
        .runs()
        .iter()
        .map(|run| format!("{}:{}:{}", run.start, run.limit, run.level))
        .collect();
    format!(
        "{set} {} {} {} {} {} {} {}",
        hex(text),
        bidi.base_level(),
        u8::from(bidi.is_mixed()),
        if levels.is_empty() {
            "-".to_owned()
        } else {
            levels
        },
        if runs.is_empty() {
            "-".to_owned()
        } else {
            runs.join(",")
        },
        hex(&handle_direction(text)),
        hex(&visually_ordered_unicode(text)),
    )
}

/// The generator's strings: the random set, then every string of one to
/// three code points over the alphabet.
fn strings(pools: &[Vec<u32>]) -> Vec<(&'static str, Vec<u16>)> {
    let mut result = Vec::new();
    let mut random = JavaRandom::new(SEED);
    let pool_count = i32::try_from(pools.len()).expect("pools");
    for _ in 0..RANDOM_COUNT {
        let bound = if random.next_int(10) == 0 { 40 } else { 10 };
        let length = 1 + random.next_int(bound);
        let mut units = Vec::new();
        for _ in 0..length {
            let pool = &pools[usize::try_from(random.next_int(pool_count)).expect("index")];
            let size = i32::try_from(pool.len()).expect("pool");
            let pick = usize::try_from(random.next_int(size)).expect("index");
            append_code_point(&mut units, pool[pick]);
        }
        result.push(("R", units));
    }
    let alphabet: Vec<u32> = pools.iter().map(|pool| pool[0]).chain(CRAFTED).collect();
    for length in 1..=3_u32 {
        let total = alphabet.len().pow(length);
        for number in 0..total {
            let mut digits = Vec::new();
            let mut rest = number;
            for _ in 0..length {
                digits.push(rest % alphabet.len());
                rest /= alphabet.len();
            }
            let mut units = Vec::new();
            for &digit in digits.iter().rev() {
                append_code_point(&mut units, alphabet[digit]);
            }
            result.push(("C", units));
        }
    }
    result
}

/// The SHA-256 of lines, each ended by a newline.
fn digest(lines: &[String]) -> String {
    let mut hasher = Sha256::new();
    for line in lines {
        hasher.update(line.as_bytes());
        hasher.update(b"\n");
    }
    lower_hex(&hasher.finish())
}

/// The fixture: pools, chunk digests and full sample lines.
struct Vectors {
    /// `POOL` lines.
    pools: Vec<Vec<u32>>,
    /// `DIGEST <first line> <sha256>` lines.
    digests: Vec<(usize, String)>,
    /// `LINE <index> <line>` lines.
    samples: Vec<(usize, String)>,
}

/// Reads the fixture (`pdf-text/bidi-vectors.txt`, in `pdf-text.pack.zip`).
fn vectors() -> Vectors {
    let text = crate::tika::test_fixtures::text("pdf-text", "bidi-vectors.txt");
    let mut vectors = Vectors {
        pools: Vec::new(),
        digests: Vec::new(),
        samples: Vec::new(),
    };
    for line in text.lines() {
        let (kind, rest) = line.split_once(' ').expect("kind");
        match kind {
            "POOL" => vectors.pools.push(
                rest.split(' ')
                    .map(|value| u32::from_str_radix(value, 16).expect("code point"))
                    .collect(),
            ),
            "DIGEST" => {
                let (index, digest) = rest.split_once(' ').expect("digest");
                vectors
                    .digests
                    .push((index.parse().expect("index"), digest.to_owned()));
            }
            "LINE" => {
                let (index, line) = rest.split_once(' ').expect("line");
                vectors
                    .samples
                    .push((index.parse().expect("index"), line.to_owned()));
            }
            _ => panic!("unknown vector line {line}"),
        }
    }
    vectors
}

#[test]
fn bidi_matches_the_image_over_the_vectors() {
    let vectors = vectors();
    let lines: Vec<String> = strings(&vectors.pools)
        .iter()
        .map(|(set, units)| line(set, units))
        .collect();
    for (index, expected) in &vectors.samples {
        assert_eq!(&lines[*index], expected, "vector {index}");
    }
    let mut differing = Vec::new();
    for (start, expected) in &vectors.digests {
        let end = (start + CHUNK).min(lines.len());
        if &digest(&lines[*start..end]) != expected {
            differing.push(*start);
        }
    }
    assert_eq!(
        vectors.digests.last().map(|(start, _)| start + CHUNK),
        Some(lines.len().div_ceil(CHUNK) * CHUNK),
        "the fixture covers every line"
    );
    assert!(differing.is_empty(), "chunks differ: {differing:?}");
}

#[test]
fn reorder_visual_reverses_from_the_highest_level() {
    assert_eq!(
        super::reorder_visual(&[0, 1, 1, 2, 2, 1, 0]),
        [0, 5, 3, 4, 2, 1, 6]
    );
    assert_eq!(super::reorder_visual(&[2, 2]), [0, 1]);
    assert_eq!(super::reorder_visual(&[1]), [0]);
}
