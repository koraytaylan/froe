//! Oak's `LSHAnalyzer`, which the writer configuration installs for every
//! `sim:<name>` field of a `useInSimilarity` property.
//!
//! `oak-lucene` 1.90.0 `util/fv`: `FVTokenizer` (a Lucene 4.7.2
//! `CharTokenizer` splitting on `,` and `Character.isWhitespace`), a
//! `TruncateTokenFilter` at three chars, a `FeaturePositionTokenFilter`
//! prefixing each token with its one-based position and `_`, a
//! `ShingleFilter` of exactly five tokens joined by a space, and a
//! `MinHashFilter` of one hash, 512 buckets, a set of one and rotation.
//!
//! The min-hash stage reads every shingle before it emits anything, and
//! what it emits depends only on the set of shingle texts: per bucket, the
//! least 128-bit hash (unsigned, high word first) of the shingle's
//! UTF-16LE bytes, combined with the hash of the integer 0; an empty bucket
//! takes the least hash of the next non-empty one, wrapping. Each emitted
//! term is the hash's eight 16-bit units, high word first — which may be
//! lone surrogates, and become U+FFFD in the term's UTF-8 bytes as
//! `UnicodeUtil.UTF16toUTF8` makes them. The first token advances the
//! position by one and every later one by none; all carry the type
//! `MIN_HASH` and the offsets 0 to the last shingle's end.

use super::{BuiltToken as Token, EndState, Staged, StagedToken};

/// `CharTokenizer.MAX_WORD_LEN`.
const MAXIMUM_WORD_LENGTH: usize = 255;
/// `LSHAnalyzer`'s `TruncateTokenFilter(source, 3)`.
const TRUNCATED_LENGTH: usize = 3;
/// `LSHAnalyzer.DEFAULT_SHINGLE_SIZE`, both the minimum and the maximum.
const SHINGLE_SIZE: usize = 5;
/// `MinHashFilter.DEFAULT_BUCKET_COUNT`.
const BUCKET_COUNT: u64 = 512;
/// `MinHashFilter.MIN_HASH_TYPE`.
const MIN_HASH_TYPE: &str = "MIN_HASH";

/// Analyzes one value.
pub(super) fn analyze(units: &[u16]) -> Staged {
    let tokens = feature_tokens(units);
    let end = EndState {
        position_increment: 0,
        offset: u32::try_from(units.len()).unwrap_or(u32::MAX),
    };
    if tokens.len() < SHINGLE_SIZE {
        return Staged {
            tokens: Vec::new(),
            end,
        };
    }
    let mut buckets: Vec<Option<(u64, u64)>> = vec![None; BUCKET_COUNT as usize];
    let seed = murmur3_x64_128(&0i32.to_be_bytes());
    let mut last_end = 0;
    for window in tokens.windows(SHINGLE_SIZE) {
        let mut shingle: Vec<u16> = Vec::new();
        for (at, (term, _)) in window.iter().enumerate() {
            if at > 0 {
                shingle.push(u16::from(b' '));
            }
            shingle.extend_from_slice(term);
        }
        last_end = window[SHINGLE_SIZE - 1].1;
        let hash = murmur3_x64_128(&utf16_little_endian(&shingle));
        // `combineOrdered(hash, intHash(0))`, from a zero pair.
        let combined = (
            hash.0.wrapping_mul(37).wrapping_add(seed.0),
            hash.1.wrapping_mul(37).wrapping_add(seed.1),
        );
        let bucket = usize::try_from((combined.1 >> 32) / bucket_size()).unwrap_or(0);
        if buckets[bucket].is_none_or(|kept| less(combined, kept)) {
            buckets[bucket] = Some(combined);
        }
    }
    rotate(&mut buckets);

    let mut out = Vec::with_capacity(buckets.len());
    for (at, hash) in buckets.into_iter().flatten().enumerate() {
        let (low, high) = hash;
        let units = [
            (high >> 48) as u16,
            (high >> 32) as u16,
            (high >> 16) as u16,
            high as u16,
            (low >> 48) as u16,
            (low >> 32) as u16,
            (low >> 16) as u16,
            low as u16,
        ];
        out.push(StagedToken {
            token: Token {
                term: String::from_utf16_lossy(&units),
                position_increment: u32::from(at == 0),
                start_offset: 0,
                end_offset: last_end,
                token_type: MIN_HASH_TYPE.to_owned(),
            },
            stop: end,
        });
    }
    Staged { tokens: out, end }
}

/// `(1L << 32) / bucketCount`, rounded up.
const fn bucket_size() -> u64 {
    (1u64 << 32).div_ceil(BUCKET_COUNT)
}

/// `LongPair.compareTo`: the high word, then the low, both unsigned.
fn less(left: (u64, u64), right: (u64, u64)) -> bool {
    (left.1, left.0) < (right.1, right.0)
}

/// The rotation: in bucket order, an empty bucket takes the first hash of
/// the next bucket that holds one, buckets filled earlier in the pass
/// included.
fn rotate(buckets: &mut [Option<(u64, u64)>]) {
    let count = buckets.len();
    for bucket in 0..count {
        if buckets[bucket].is_some() {
            continue;
        }
        for offset in 1..count {
            if let Some(hash) = buckets[(bucket + offset) % count] {
                buckets[bucket] = Some(hash);
                break;
            }
        }
    }
}

/// `FVTokenizer` under `TruncateTokenFilter` and
/// `FeaturePositionTokenFilter`: each token's text, and its end offset.
fn feature_tokens(units: &[u16]) -> Vec<(Vec<u16>, u32)> {
    let mut tokens = Vec::new();
    let mut current: Vec<u16> = Vec::new();
    let mut end = 0usize;
    let mut at = 0usize;
    while at < units.len() {
        let (point, width) = super::code_point_at(units, at);
        at += width;
        if is_token_char(point) {
            current.extend_from_slice(&units[at - width..at]);
            end = at;
            if current.len() >= MAXIMUM_WORD_LENGTH {
                finish(&mut current, end, &mut tokens);
            }
        } else if !current.is_empty() {
            finish(&mut current, end, &mut tokens);
        }
    }
    if !current.is_empty() {
        finish(&mut current, end, &mut tokens);
    }
    tokens
}

/// Closes the token being read: truncated to three chars, then prefixed
/// with its one-based position and `_`.
fn finish(current: &mut Vec<u16>, end: usize, tokens: &mut Vec<(Vec<u16>, u32)>) {
    let mut term = current.clone();
    term.truncate(TRUNCATED_LENGTH);
    let mut text: Vec<u16> = (tokens.len() + 1).to_string().encode_utf16().collect();
    text.push(u16::from(b'_'));
    text.extend_from_slice(&term);
    tokens.push((text, u32::try_from(end).unwrap_or(u32::MAX)));
    current.clear();
}

/// `FVTokenizer.isTokenChar`: `Character.toChars(c)[0] != ','` and not
/// `Character.isWhitespace(c)`.
fn is_token_char(point: u32) -> bool {
    point != u32::from(b',') && !is_java_whitespace(point)
}

/// `Character.isWhitespace` under JDK 21 (Unicode 15): the space, line and
/// paragraph separators but the three no-break spaces, and the ASCII
/// controls `\t`–`\r` and `\u001C`–`\u001F`.
pub(crate) const fn is_java_whitespace(point: u32) -> bool {
    matches!(
        point,
        0x09..=0x0d
            | 0x1c..=0x20
            | 0x1680
            | 0x2000..=0x2006
            | 0x2008..=0x200a
            | 0x2028
            | 0x2029
            | 0x205f
            | 0x3000
    )
}

/// `String.getBytes("UTF-16LE")`: a lone surrogate is the encoder's
/// replacement, U+FFFD.
fn utf16_little_endian(units: &[u16]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(units.len() * 2);
    for decoded in char::decode_utf16(units.iter().copied()) {
        let mut pair = [0u16; 2];
        let encoded = decoded
            .unwrap_or(char::REPLACEMENT_CHARACTER)
            .encode_utf16(&mut pair);
        for unit in encoded {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
    }
    bytes
}

/// `MinHashFilter.murmurhash3_x64_128` with seed 0: `(val1, val2)`.
pub(crate) fn murmur3_x64_128(key: &[u8]) -> (u64, u64) {
    const C1: u64 = 0x87c3_7b91_1142_53d5;
    const C2: u64 = 0x4cf5_ad43_2745_937f;
    let mut h1: u64 = 0;
    let mut h2: u64 = 0;
    let blocks = key.len() / 16;
    for block in 0..blocks {
        let at = block * 16;
        let mut k1 = u64::from_le_bytes(key[at..at + 8].try_into().expect("eight bytes"));
        let mut k2 = u64::from_le_bytes(key[at + 8..at + 16].try_into().expect("eight bytes"));
        k1 = k1.wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
        h1 ^= k1;
        h1 = h1.rotate_left(27).wrapping_add(h2);
        h1 = h1.wrapping_mul(5).wrapping_add(0x52dc_e729);
        k2 = k2.wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
        h2 ^= k2;
        h2 = h2.rotate_left(31).wrapping_add(h1);
        h2 = h2.wrapping_mul(5).wrapping_add(0x3849_5ab5);
    }
    let tail = &key[blocks * 16..];
    let mut k1: u64 = 0;
    let mut k2: u64 = 0;
    for (at, byte) in tail.iter().enumerate() {
        if at < 8 {
            k1 |= u64::from(*byte) << (8 * at);
        } else {
            k2 |= u64::from(*byte) << (8 * (at - 8));
        }
    }
    if tail.len() > 8 {
        k2 = k2.wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
        h2 ^= k2;
    }
    if !tail.is_empty() {
        k1 = k1.wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
        h1 ^= k1;
    }
    let length = key.len() as u64;
    h1 ^= length;
    h2 ^= length;
    h1 = h1.wrapping_add(h2);
    h2 = h2.wrapping_add(h1);
    h1 = final_mix(h1);
    h2 = final_mix(h2);
    h1 = h1.wrapping_add(h2);
    h2 = h2.wrapping_add(h1);
    (h1, h2)
}

/// `fmix64`.
const fn final_mix(mut k: u64) -> u64 {
    k ^= k >> 33;
    k = k.wrapping_mul(0xff51_afd7_ed55_8ccd);
    k ^= k >> 33;
    k = k.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    k ^= k >> 33;
    k
}

#[cfg(test)]
mod tests {
    use crate::index::lucene::analysis::{Analyzer, AnalyzerSettings};
    use crate::sha256::{Sha256, lower_hex};

    fn hex_decode(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&text[at..at + 2], 16).expect("hex"))
            .collect()
    }

    /// Every vector `tests/fixtures/oak-lsh-analyzer-vectors.tsv` holds:
    /// Oak 1.90.0's own `LSHAnalyzer`, run by the image's JVM.
    #[test]
    fn the_tokens_are_oak_s_lsh_analyzer_s() {
        let analyzer = Analyzer::new(AnalyzerSettings::default())
            .with_similarity_fields(vec!["sim:v".to_owned()]);
        let vectors = include_str!("../../../../tests/fixtures/oak-lsh-analyzer-vectors.tsv");
        let mut checked = 0;
        for line in vectors.lines().filter(|line| !line.starts_with('#')) {
            let columns: Vec<&str> = line.split('\t').collect();
            let input = String::from_utf8(hex_decode(columns[0])).expect("UTF-8 input");
            let produced = analyzer.tokens("sim:v", &input);
            let listing = produced
                .tokens
                .iter()
                .map(|token| {
                    format!(
                        "{}:{}:{}:{}:{}",
                        token.position_increment,
                        token.token_type,
                        token.start_offset,
                        token.end_offset,
                        lower_hex(token.term.as_bytes())
                    )
                })
                .collect::<Vec<_>>()
                .join(" ");
            let mut digest = Sha256::new();
            digest.update(listing.as_bytes());
            assert_eq!(
                (
                    lower_hex(&digest.finish()),
                    produced.tokens.len().to_string()
                ),
                (columns[1].to_owned(), columns[2].to_owned()),
                "{input:?}"
            );
            assert_eq!(
                format!(
                    "{}:{}",
                    produced.final_offset, produced.final_position_increment
                ),
                columns[3],
                "{input:?}"
            );
            checked += 1;
        }
        assert_eq!(checked, 48);
    }
}
