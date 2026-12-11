//! Lucene 4.7.2's `DefaultSimilarity` as Oak's searcher uses it: the
//! one-byte norm encoding, `lengthNorm`, `idf` and phrase `idf`,
//! `queryNorm`, `coord`, and the `getValueForNormalization` and
//! `normalize` steps of `createNormalizedWeight`, in Java's float and
//! double order.
//!
//! QI §5.3 (with §5.3.2) and §5.4 specify it; the sources are
//! `search/similarities/DefaultSimilarity.java` and `TFIDFSimilarity.java`,
//! `util/SmallFloat.java` and `search/BooleanQuery.java` of `oak-lucene`
//! 1.90.0's vendored Lucene. Every function performs the operations Java
//! performs, on the operand types Java uses, in Java's order: a `float`
//! operation is one `f32` operation and a `double` one is one `f64`
//! operation, both round-to-nearest-even with no fused multiply-add, which
//! is what Java does (QI §5 notation). `Math.sqrt` is correctly rounded in
//! Java as in IEEE 754, so `f64::sqrt` is it.
//!
//! # `Math.log`
//!
//! `idf` is the one formula with a transcendental function, and Rust's
//! `f64::ln` is whatever the platform's C library returns. [`java_log`] is
//! instead a correctly rounded natural logarithm built from IEEE basic
//! operations alone (a double-double evaluation, so it is the same on every
//! machine), which is what QI §5.4.2 prescribes. Java only promises
//! `Math.log` within one unit in the last place, and the image's JVM runs
//! an intrinsic; the `idf` vectors of `ScoringVectors` (seeded, boundary and
//! near-rounding-boundary cases, and a digest of every `idf(df, n)` with
//! `0 <= df <= n <= 1024`) are where the two are compared, bit for bit.
//!
//! # Not-a-number results
//!
//! A float NaN's sign is whatever the hardware produced (`x86-64` writes the
//! default NaN negative, `AArch64` positive; `codec::norms::norm_byte`
//! explains the one place that leaks into bytes). Nothing here returns a
//! NaN for statistics Lucene can produce; for the inputs that do give one
//! (a negative frequency, `coord(0, 0)`), the value is a NaN of Rust's
//! choosing and the vectors compare NaN as NaN.

#![allow(
    dead_code,
    reason = "the weights, scorers and explanations of plan 0013's scoring tasks are the callers"
)]

pub(crate) mod normalization;

use crate::index::lucene::codec::norms::float_to_byte_315;

/// `DefaultSimilarity.idf(docFreq, numDocs)`:
/// `(float)(Math.log(numDocs/(double)(docFreq+1)) + 1.0)`.
///
/// `docFreq + 1` is a `long` add (wrapping, as Java's does), both longs
/// are widened to double with one rounding each, then one double division,
/// `Math.log`, one double add and one narrowing.
#[must_use]
#[expect(
    clippy::cast_precision_loss,
    reason = "Java's widening to floating point, which rounds to nearest exactly as `as` does"
)]
pub(crate) fn idf(doc_freq: i64, num_docs: i64) -> f32 {
    let ratio = num_docs as f64 / doc_freq.wrapping_add(1) as f64;
    (java_log(ratio) + 1.0) as f32
}

/// `TFIDFSimilarity.idfExplain(collectionStats, termStats[])`'s value: the
/// float sum, from `0.0f`, of each term's [`idf`] in the phrase's term
/// order (QI §5.4.3).
#[must_use]
pub(crate) fn phrase_idf(doc_freqs: &[i64], max_doc: i64) -> f32 {
    let mut sum = 0.0_f32;
    for &doc_freq in doc_freqs {
        sum += idf(doc_freq, max_doc);
    }
    sum
}

/// The idf `TFIDFSimilarity.computeWeight` gives a weight over these
/// terms' document frequencies: [`idf`] for one term, [`phrase_idf`] for
/// any other count.
#[must_use]
pub(crate) fn weight_idf(doc_freqs: &[i64], max_doc: i64) -> f32 {
    match doc_freqs {
        [doc_freq] => idf(*doc_freq, max_doc),
        _ => phrase_idf(doc_freqs, max_doc),
    }
}

/// `DefaultSimilarity.tf(freq)`: `(float)Math.sqrt(freq)`, the float
/// widened to double first. A term scorer passes its integer frequency
/// widened to float; a sloppy phrase scorer its float sum of
/// [`sloppy_freq`]s.
#[must_use]
pub(crate) fn tf(freq: f32) -> f32 {
    f64::from(freq).sqrt() as f32
}

/// `DefaultSimilarity.sloppyFreq(distance)`: `1.0f / (distance + 1)`, the
/// add an `int` add (wrapping) and the sum widened to float.
#[must_use]
#[expect(
    clippy::cast_precision_loss,
    reason = "Java's widening to floating point, which rounds to nearest exactly as `as` does"
)]
pub(crate) fn sloppy_freq(distance: i32) -> f32 {
    1.0 / distance.wrapping_add(1) as f32
}

/// `DefaultSimilarity.lengthNorm(state)` with `discountOverlaps` (the
/// default): `boost * (float)(1.0 / Math.sqrt(length - numOverlap))`, the
/// subtraction an `int` one.
///
/// `codec::norms::norm_byte` is the same computation fused with the
/// encoding, for the writer.
#[must_use]
pub(crate) fn length_norm(boost: f32, length: i32, num_overlap: i32) -> f32 {
    let num_terms = length.wrapping_sub(num_overlap);
    boost * (1.0 / f64::from(num_terms).sqrt()) as f32
}

/// `DefaultSimilarity.encodeNormValue(f)`: `SmallFloat.floatToByte315`,
/// with a NaN — which only `length_norm` of a zero boost over zero terms
/// produces — encoded as the `x86-64` JVM encodes the negative NaN its
/// arithmetic yields, `0` (see `codec::norms::norm_byte`).
#[must_use]
pub(crate) fn encode_norm_value(value: f32) -> u8 {
    if value.is_nan() {
        return 0;
    }
    float_to_byte_315(value)
}

/// `DefaultSimilarity.decodeNormValue(norm)`: `NORM_TABLE[(int)(norm &
/// 0xFF)]`, the table being `SmallFloat.byte315ToFloat` of every byte.
#[must_use]
pub(crate) fn decode_norm_value(norm: i64) -> f32 {
    byte_315_to_float((norm & 0xff) as u8)
}

/// `SmallFloat.byte315ToFloat(b)`: `0` for the zero byte, else the byte's
/// eight bits placed at bit 21 of a float whose exponent is offset by
/// `(63 - 15) << 24`.
#[must_use]
pub(crate) fn byte_315_to_float(byte: u8) -> f32 {
    if byte == 0 {
        return 0.0;
    }
    f32::from_bits((u32::from(byte) << 21) + ((63 - 15) << 24))
}

/// `DefaultSimilarity.queryNorm(sumOfSquaredWeights)`:
/// `(float)(1.0 / Math.sqrt(sumOfSquaredWeights))`.
#[must_use]
pub(crate) fn query_norm(sum_of_squared_weights: f32) -> f32 {
    (1.0 / f64::from(sum_of_squared_weights).sqrt()) as f32
}

/// `DefaultSimilarity.coord(overlap, maxOverlap)`:
/// `overlap / (float)maxOverlap`, the dividend widened to float too.
#[must_use]
#[expect(
    clippy::cast_precision_loss,
    reason = "Java's widening to floating point, which rounds to nearest exactly as `as` does"
)]
pub(crate) fn coord(overlap: i32, max_overlap: i32) -> f32 {
    overlap as f32 / max_overlap as f32
}

/// `BooleanWeight.coord(overlap, maxOverlap)`: exactly `1` when
/// `maxOverlap` is one (LUCENE-4300), else [`coord`].
#[must_use]
pub(crate) fn boolean_coord(overlap: i32, max_overlap: i32) -> f32 {
    if max_overlap == 1 {
        1.0
    } else {
        coord(overlap, max_overlap)
    }
}

/// `TFIDFSimScorer.score(doc, freq)`: `tf(freq) * weightValue`, times the
/// decoded norm when the leaf has norms for the field (`norm` is
/// `norms.get(doc)`).
#[must_use]
pub(crate) fn sim_score(weight_value: f32, freq: f32, norm: Option<i64>) -> f32 {
    let raw = tf(freq) * weight_value;
    match norm {
        Some(norm) => raw * decode_norm_value(norm),
        None => raw,
    }
}

/// `Math.log(x)`, correctly rounded.
///
/// `x = m * 2^k` with `m` in `[sqrt(1/2), sqrt(2))`, both exact; then
/// `ln x = k * ln 2 + 2 * atanh(s)` with `s = (m - 1) / (m + 1)`, the
/// series `atanh(s) = s * sum(s^(2i) / (2i + 1))` summed in double-double
/// arithmetic until its terms fall below `2^-112` of the first
/// (`|s| <= 0.1716`, so `s^2 <= 0.0295`). The double-double result carries
/// roughly 100 correct bits; its rounding to double is the correctly
/// rounded logarithm unless the exact value lies within about `2^-47` units
/// in the last place of a rounding midpoint. The special values are
/// `Math.log`'s: NaN for NaN and negative arguments, negative infinity for
/// both zeros, positive infinity for itself.
#[must_use]
pub(crate) fn java_log(x: f64) -> f64 {
    if x.is_nan() || x < 0.0 {
        return f64::NAN;
    }
    if x == 0.0 {
        return f64::NEG_INFINITY;
    }
    if x.is_infinite() {
        return x;
    }
    // Scale subnormals into the normal range; the exponent compensates.
    let (x, scale) = if x < f64::MIN_POSITIVE {
        (x * f64::from_bits(0x4350_0000_0000_0000), -54_i32) // 2^54
    } else {
        (x, 0)
    };
    let bits = x.to_bits();
    let mut exponent = ((bits >> 52) & 0x7ff) as i32 - 1023 + scale;
    let mut mantissa = f64::from_bits((bits & 0x000f_ffff_ffff_ffff) | 0x3ff0_0000_0000_0000);
    if mantissa > std::f64::consts::SQRT_2 {
        mantissa /= 2.0; // exact
        exponent += 1;
    }
    // m - 1 is exact (Sterbenz); m + 1 is carried as a double-double.
    let numerator = Dd::from(mantissa - 1.0);
    let denominator = Dd::sum(mantissa, 1.0);
    let s = numerator.div(denominator);
    let atanh2 = two_atanh(s, SERIES_TERMS);
    let result = LN_2.mul_f64(f64::from(exponent)).add(atanh2);
    result.hi + result.lo
}

/// `2 * atanh(s)`: `2 * s * sum(s^(2i) / (2i + 1))` for `i` up to
/// `terms`, Horner's scheme in double-double.
fn two_atanh(s: Dd, terms: i32) -> Dd {
    let s2 = s.mul(s);
    let mut series = Dd::from(1.0).div(Dd::from(f64::from(2 * terms + 1)));
    for i in (0..terms).rev() {
        let reciprocal = Dd::from(1.0).div(Dd::from(f64::from(2 * i + 1)));
        series = series.mul(s2).add(reciprocal);
    }
    s.mul(series).scale(2.0)
}

/// The series index of the last `s^(2i) / (2i + 1)` term: `0.0295^22` is
/// below `2^-112`.
const SERIES_TERMS: i32 = 22;

/// `ln 2` as a double-double: the double nearest it and the double nearest
/// the remainder. The unit test re-derives both from `2 * atanh(1/3)`,
/// the low word to within the series' own two units.
const LN_2: Dd = Dd {
    hi: f64::from_bits(0x3fe6_2e42_fefa_39ef),
    lo: f64::from_bits(0x3c7a_bc9e_3b39_803f),
};

/// A double-double: the unevaluated sum `hi + lo`, `|lo| <= ulp(hi) / 2`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Dd {
    hi: f64,
    lo: f64,
}

impl Dd {
    const fn new(hi: f64, lo: f64) -> Self {
        Self { hi, lo }
    }

    const fn from(value: f64) -> Self {
        Self { hi: value, lo: 0.0 }
    }

    /// `a + b` exactly (Knuth's two-sum).
    fn sum(a: f64, b: f64) -> Self {
        let s = a + b;
        let bb = s - a;
        let e = (a - (s - bb)) + (b - bb);
        Self { hi: s, lo: e }
    }

    /// `a + b` exactly when `|a| >= |b|` or `a` is zero (Dekker).
    fn fast_sum(a: f64, b: f64) -> Self {
        let s = a + b;
        Self {
            hi: s,
            lo: b - (s - a),
        }
    }

    /// `a * b` exactly, through one fused multiply-add for the error.
    fn product(a: f64, b: f64) -> Self {
        let p = a * b;
        Self {
            hi: p,
            lo: a.mul_add(b, -p),
        }
    }

    fn add(self, other: Self) -> Self {
        let s = Self::sum(self.hi, other.hi);
        let t = Self::sum(self.lo, other.lo);
        let u = Self::fast_sum(s.hi, s.lo + t.hi);
        Self::fast_sum(u.hi, u.lo + t.lo)
    }

    fn mul(self, other: Self) -> Self {
        let p = Self::product(self.hi, other.hi);
        let lo = p.lo + (self.hi * other.lo + self.lo * other.hi);
        Self::fast_sum(p.hi, lo)
    }

    /// `self * factor` for a power of two: exact.
    fn scale(self, factor: f64) -> Self {
        Self {
            hi: self.hi * factor,
            lo: self.lo * factor,
        }
    }

    fn mul_f64(self, factor: f64) -> Self {
        self.mul(Self::from(factor))
    }

    fn sub(self, other: Self) -> Self {
        self.add(Self::new(-other.hi, -other.lo))
    }

    /// Long division to three partial quotients.
    fn div(self, divisor: Self) -> Self {
        let q1 = self.hi / divisor.hi;
        let r = self.sub(divisor.mul_f64(q1));
        let q2 = r.hi / divisor.hi;
        let r = r.sub(divisor.mul_f64(q2));
        let q3 = r.hi / divisor.hi;
        Self::fast_sum(q1, q2).add(Self::from(q3))
    }
}

#[cfg(test)]
mod tests {
    //! Replays every formula row of `lucene-scoring-vectors.tsv`, which
    //! `crates/froe-cli/tests/interop/judge/ScoringVectors.java` printed
    //! from Lucene's own classes inside the pinned image. The `boolean` and
    //! `search` rows belong to the scorer tasks and are only counted here.

    use super::normalization::{
        ConstantStats, IdfStats, boolean_top_level_boost, boolean_value_for_normalization,
        normalization_norm,
    };
    use super::{
        Dd, LN_2, boolean_coord, coord, decode_norm_value, encode_norm_value, idf, java_log,
        length_norm, phrase_idf, query_norm, sim_score, sloppy_freq, tf, two_atanh, weight_idf,
    };
    use crate::checksum::Crc32;

    struct Row {
        line: usize,
        kind: String,
        input: String,
        expected: String,
    }

    fn rows() -> Vec<Row> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/lucene-scoring-vectors.tsv");
        let text = std::fs::read_to_string(&path).expect("the scoring vectors");
        text.lines()
            .enumerate()
            .filter(|(_, line)| !line.is_empty() && !line.starts_with('#'))
            .map(|(at, line)| {
                let mut fields = line.split('\t');
                let mut next = || fields.next().expect("three columns").to_owned();
                Row {
                    line: at + 1,
                    kind: next(),
                    input: next(),
                    expected: next(),
                }
            })
            .collect()
    }

    fn float(hex: &str) -> f32 {
        f32::from_bits(u32::from_str_radix(hex, 16).expect("float bits"))
    }

    fn int(text: &str) -> i64 {
        text.parse().expect("an integer")
    }

    /// Bits, except that every NaN is one rendering: Java's NaN sign is the
    /// hardware's (module documentation).
    fn bits(value: f32) -> String {
        if value.is_nan() {
            "nan".to_owned()
        } else {
            format!("{:08x}", value.to_bits())
        }
    }

    fn canonical(expected: &str) -> String {
        expected
            .split([',', ';'])
            .map(|part| {
                if part.len() == 8 && float(part).is_nan() {
                    "nan".to_owned()
                } else {
                    part.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join(",")
    }

    fn list(text: &str) -> Vec<i64> {
        text.split(',').map(int).collect()
    }

    /// `top-boost;clauses;sub-boost;clauses` of fixed-value leaves.
    fn boolean_norm(input: &str) -> String {
        let parts: Vec<&str> = input.split(';').collect();
        let clauses = |text: &str| -> Vec<(f32, bool)> {
            text.split(',')
                .map(|clause| {
                    let (occur, value) = clause.split_once(':').expect("occur:value");
                    (float(value), occur == "-")
                })
                .collect()
        };
        let (top_boost, top) = (float(parts[0]), clauses(parts[1]));
        let (sub_boost, sub) = (float(parts[2]), clauses(parts[3]));
        let sub_value = boolean_value_for_normalization(sub.iter().copied(), sub_boost);
        let all = top.iter().copied().chain([(sub_value, false)]);
        let v = boolean_value_for_normalization(all, top_boost);
        let norm = normalization_norm(v);
        let top_level = boolean_top_level_boost(1.0, top_boost);
        let sub_level = boolean_top_level_boost(top_level, sub_boost);
        let mut out = vec![bits(v), bits(norm)];
        out.extend(top.iter().map(|_| bits(top_level)));
        out.extend(sub.iter().map(|_| bits(sub_level)));
        out.join(",")
    }

    fn replay(row: &Row) -> Option<String> {
        let input = row.input.as_str();
        let pair = || {
            let (a, b) = input.split_once(',').expect("a pair");
            (int(a), int(b))
        };
        Some(match row.kind.as_str() {
            "idf" => {
                let (doc_freq, max_doc) = pair();
                bits(idf(doc_freq, max_doc))
            }
            "idf-digest" => {
                let bound = int(input);
                let mut crc = Crc32::new();
                for max_doc in 0..=bound {
                    for doc_freq in 0..=max_doc {
                        crc.update(&idf(doc_freq, max_doc).to_bits().to_be_bytes());
                    }
                }
                format!("{:08x}", crc.finish())
            }
            "phrase-idf" => {
                let (max_doc, doc_freqs) = input.split_once(';').expect("maxDoc;dfs");
                bits(phrase_idf(&list(doc_freqs), int(max_doc)))
            }
            "tf" => bits(tf(float(input))),
            "sloppy-freq" => bits(sloppy_freq(int(input) as i32)),
            "length-norm" => {
                let parts: Vec<&str> = input.split(',').collect();
                let norm = length_norm(float(parts[0]), int(parts[1]) as i32, int(parts[2]) as i32);
                format!("{},{:02x}", bits(norm), encode_norm_value(norm))
            }
            "decode-norm" => bits(decode_norm_value(int(input))),
            "encode-norm" => format!("{:02x}", encode_norm_value(float(input))),
            "query-norm" => bits(query_norm(float(input))),
            "sim-coord" => {
                let (overlap, max) = pair();
                bits(coord(overlap as i32, max as i32))
            }
            "coord" => {
                let (overlap, max) = pair();
                bits(boolean_coord(overlap as i32, max as i32))
            }
            "idf-weight" => {
                let parts: Vec<&str> = input.split(';').collect();
                let (norm, top_level) = parts[3].split_once(',').expect("norm,tlb");
                let idf = weight_idf(&list(parts[2]), int(parts[1]));
                let mut stats = IdfStats::new(idf, float(parts[0]));
                let v = stats.value_for_normalization();
                stats.normalize(float(norm), float(top_level));
                format!("{},{}", bits(v), bits(stats.value()))
            }
            "sim-score" => {
                let parts: Vec<&str> = input.split(',').collect();
                let norm = i64::from_str_radix(parts[2], 16).expect("norm byte");
                bits(sim_score(float(parts[0]), float(parts[1]), Some(norm)))
            }
            "normalized" => bits(normalization_norm(float(input))),
            "boolean-norm" => boolean_norm(input),
            "constant" => {
                let mut stats = ConstantStats::new(float(input));
                let norm = normalization_norm(stats.value_for_normalization());
                stats.normalize(norm, 1.0);
                bits(stats.query_weight())
            }
            "boolean" | "search" => return None,
            other => panic!("line {}: unknown row kind {other}", row.line),
        })
    }

    #[test]
    fn every_formula_row_reproduces_bit_for_bit() {
        let rows = rows();
        let mut replayed = std::collections::BTreeMap::<String, usize>::new();
        let mut failures = Vec::new();
        for row in &rows {
            let Some(actual) = replay(row) else { continue };
            *replayed.entry(row.kind.clone()).or_default() += 1;
            let expected = canonical(&row.expected);
            if actual != expected {
                failures.push(format!(
                    "line {} {} {}: expected {expected}, got {actual}",
                    row.line, row.kind, row.input
                ));
            }
        }
        assert!(
            failures.is_empty(),
            "{} of the formula rows diverge:\n{}",
            failures.len(),
            failures
                .iter()
                .take(30)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        );
        for kind in [
            "idf",
            "idf-digest",
            "phrase-idf",
            "tf",
            "sloppy-freq",
            "length-norm",
            "decode-norm",
            "encode-norm",
            "query-norm",
            "sim-coord",
            "coord",
            "idf-weight",
            "sim-score",
            "normalized",
            "boolean-norm",
            "constant",
        ] {
            assert!(
                replayed.get(kind).is_some_and(|&count| count > 0),
                "no {kind} rows"
            );
        }
        assert!(rows.iter().any(|row| row.kind == "search"));
        assert!(rows.iter().any(|row| row.kind == "boolean"));
    }

    /// The series agrees with the constant to the double-double's own
    /// accuracy: the high word exactly, the low word within two units (the
    /// last bit of the constant is the published `0x3c7abc9e3b39803f`).
    #[test]
    fn ln_2_is_the_series_value() {
        let third = Dd::from(1.0).div(Dd::from(3.0));
        let series = two_atanh(third, 60);
        assert_eq!(series.hi.to_bits(), LN_2.hi.to_bits());
        assert!((series.lo.to_bits() as i64 - LN_2.lo.to_bits() as i64).abs() <= 2);
    }

    #[test]
    fn log_special_values_are_java_s() {
        assert!(java_log(f64::NAN).is_nan());
        assert!(java_log(-1.0).is_nan());
        assert!(java_log(f64::NEG_INFINITY).is_nan());
        assert_eq!(java_log(0.0).to_bits(), f64::NEG_INFINITY.to_bits());
        assert_eq!(java_log(-0.0).to_bits(), f64::NEG_INFINITY.to_bits());
        assert_eq!(java_log(f64::INFINITY).to_bits(), f64::INFINITY.to_bits());
        assert_eq!(java_log(1.0).to_bits(), 0);
        assert_eq!(java_log(2.0).to_bits(), LN_2.hi.to_bits());
        assert_eq!(java_log(std::f64::consts::E).to_bits(), 1.0_f64.to_bits());
        assert_eq!(java_log(10.0).to_bits(), std::f64::consts::LN_10.to_bits());
    }

    #[test]
    fn log_stays_within_an_ulp_of_the_platform_log() {
        let mut x = 1.0e-300_f64;
        while x < 1.0e300 {
            let ours = java_log(x).to_bits() as i64;
            let platform = x.ln().to_bits() as i64;
            assert!((ours - platform).abs() <= 1, "{x}");
            x = f64::from_bits((x * 1.000_37).to_bits() ^ 0x5a5);
        }
        let subnormal = f64::from_bits(0x0000_0000_0123_4567);
        assert!(
            (java_log(subnormal).to_bits() as i64 - subnormal.ln().to_bits() as i64).abs() <= 1
        );
    }
}
