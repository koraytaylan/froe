//! `cmsgamma.c`: tone curves — tabulated, parametric and segmented — their
//! evaluation, reversal and the checks the optimiser makes on them.

#![expect(clippy::float_cmp, reason = "LittleCMS compares the doubles exactly")]

use super::interpolate::{FLOAT, InterpParams};
use super::libm::{exp, log, log10, pow};
use super::number::{MATRIX_DET_TOLERANCE, quantize, quick_saturate_word};
use super::signal;

/// `MINUS_INF`.
pub(super) const MINUS_INF: f32 = -1e22;
/// `PLUS_INF`.
pub(super) const PLUS_INF: f32 = 1e22;

/// The parametric types `DefaultCurves` knows and their parameter counts.
const PARAMETRIC: [(i32, usize); 10] = [
    (1, 1),
    (2, 3),
    (3, 4),
    (4, 5),
    (5, 7),
    (6, 4),
    (7, 5),
    (8, 5),
    (108, 1),
    (109, 1),
];

/// `GetParametricCurveByType`: the parameter count of a known type.
pub(super) fn parameter_count(kind: i32) -> Option<usize> {
    PARAMETRIC
        .iter()
        .find(|(known, _)| *known == kind.wrapping_abs())
        .map(|&(_, count)| count)
}

/// `cmsCurveSegment`.
#[derive(Clone, Debug)]
pub(super) struct Segment {
    /// `x0`.
    pub(super) x0: f32,
    /// `x1`.
    pub(super) x1: f32,
    /// `Type`: 0 for sampled, else a parametric type.
    pub(super) kind: i32,
    /// `Params`.
    pub(super) params: [f64; 10],
    /// `SampledPoints` (type 0 only).
    pub(super) sampled: Vec<f32>,
}

/// `cmsToneCurve`.
#[derive(Clone, Debug)]
pub(super) struct ToneCurve {
    /// `Segments`.
    pub(super) segments: Vec<Segment>,
    /// `SegInterp`: a float interpolator for each sampled segment.
    segment_interpolators: Vec<Option<InterpParams>>,
    /// `Table16`.
    pub(super) table: Vec<u16>,
    /// `InterpParams` over [`Self::table`].
    interpolator: InterpParams,
}

impl ToneCurve {
    /// `AllocateToneCurveStruct`.
    fn allocate(entries: usize, segments: &[Segment], values: Option<&[u16]>) -> Option<Self> {
        if entries > 65530 {
            signal(2, "Couldn't create tone curve of more than 65530 entries");
            return None;
        }
        if entries == 0 && segments.is_empty() {
            signal(
                2,
                "Couldn't create tone curve with zero segments and no table",
            );
            return None;
        }
        let mut segment_interpolators = Vec::with_capacity(segments.len());
        for segment in segments {
            segment_interpolators.push(if segment.kind == 0 {
                InterpParams::uniform(segment.sampled.len() as u32, 1, 1, FLOAT)
            } else {
                None
            });
        }
        let table = values.map_or_else(|| vec![0; entries], <[u16]>::to_vec);
        let interpolator = InterpParams::uniform(entries as u32, 1, 1, 0)?;
        Some(Self {
            segments: segments.to_vec(),
            segment_interpolators,
            table,
            interpolator,
        })
    }

    /// `cmsBuildTabulatedToneCurve16`.
    pub(super) fn tabulated(values: &[u16]) -> Option<Self> {
        Self::allocate(values.len(), &[], Some(values))
    }

    /// `cmsBuildTabulatedToneCurve16(n, NULL)`: a zeroed table.
    pub(super) fn zeroed(entries: usize) -> Option<Self> {
        Self::allocate(entries, &[], None)
    }

    /// `cmsBuildSegmentedToneCurve`.
    pub(super) fn segmented(segments: &[Segment]) -> Option<Self> {
        let mut points = 4096;
        if segments.len() == 1 && segments[0].kind == 1 {
            points = if (segments[0].params[0] - 1.0).abs() < 0.001 {
                2
            } else {
                4096
            };
        }
        let mut curve = Self::allocate(points, segments, None)?;
        for index in 0..points {
            let value = curve.eval_segmented(index as f64 / (points - 1) as f64);
            curve.table[index] = quick_saturate_word(value * 65535.0);
        }
        Some(curve)
    }

    /// `cmsBuildParametricToneCurve`.
    pub(super) fn parametric(kind: i32, params: &[f64]) -> Option<Self> {
        let Some(count) = parameter_count(kind) else {
            signal(8, &format!("Invalid parametric curve type {kind}"));
            return None;
        };
        let mut all = [0.0; 10];
        all[..count].copy_from_slice(&params[..count]);
        Self::segmented(&[Segment {
            x0: MINUS_INF,
            x1: PLUS_INF,
            kind,
            params: all,
            sampled: Vec::new(),
        }])
    }

    /// `cmsDupToneCurve`.
    pub(super) fn duplicate(&self) -> Option<Self> {
        Self::allocate(self.table.len(), &self.segments, Some(&self.table))
    }

    /// `EvalSegmentedFn`.
    fn eval_segmented(&self, value: f64) -> f64 {
        for (index, segment) in self.segments.iter().enumerate().rev() {
            if value > f64::from(segment.x0) && value <= f64::from(segment.x1) {
                let out = if segment.kind == 0 {
                    let scaled = (value - f64::from(segment.x0)) as f32 / (segment.x1 - segment.x0);
                    let mut out = [0f32];
                    if let Some(interpolator) = &self.segment_interpolators[index] {
                        interpolator.lerp_float(&segment.sampled, &[scaled], &mut out);
                    }
                    f64::from(out[0])
                } else {
                    evaluate_parametric(segment.kind, &segment.params, value)
                };
                // `isinf` is true either way, so -inf comes out as PLUS_INF.
                if out.is_infinite() {
                    return f64::from(PLUS_INF);
                }
                return out;
            }
        }
        f64::from(MINUS_INF)
    }

    /// `cmsEvalToneCurveFloat`.
    pub(super) fn eval_float(&self, value: f32) -> f32 {
        if self.segments.is_empty() {
            let input = quick_saturate_word(f64::from(value) * 65535.0);
            return (f64::from(self.eval16(input)) / 65535.0) as f32;
        }
        self.eval_segmented(f64::from(value)) as f32
    }

    /// `cmsEvalToneCurve16`.
    pub(super) fn eval16(&self, value: u16) -> u16 {
        let mut out = [0u16];
        self.interpolator.lerp16(&self.table, &[value], &mut out);
        out[0]
    }

    /// `cmsIsToneCurveDescending`.
    pub(super) fn is_descending(&self) -> bool {
        self.table[0] > self.table[self.table.len() - 1]
    }

    /// `cmsIsToneCurveLinear`.
    pub(super) fn is_linear(&self) -> bool {
        let entries = self.table.len() as u32;
        self.table.iter().enumerate().all(|(index, &value)| {
            (i32::from(value) - i32::from(quantize(index as f64, entries))).abs() <= 0x0f
        })
    }

    /// `cmsReverseToneCurveEx`.
    pub(super) fn reverse_with(&self, samples: usize) -> Option<Self> {
        if self.segments.len() == 1
            && self.segments[0].kind > 0
            && parameter_count(self.segments[0].kind).is_some()
        {
            return Self::parametric(-self.segments[0].kind, &self.segments[0].params);
        }
        let mut out = Self::zeroed(samples)?;
        let ascending = !self.is_descending();
        let entries = self.table.len();
        let (mut a, mut b) = (0.0, 0.0);
        for (index, slot) in out.table.iter_mut().enumerate() {
            let y = index as f64 * 65535.0 / (samples - 1) as f64;
            if let Some(cell) = self.interval(y) {
                let x1 = f64::from(self.table[cell]);
                let x2 = f64::from(self.table[cell + 1]);
                let y1 = (cell as f64 * 65535.0) / (entries - 1) as f64;
                let y2 = ((cell + 1) as f64 * 65535.0) / (entries - 1) as f64;
                if x1 == x2 {
                    *slot = quick_saturate_word(if ascending { y2 } else { y1 });
                    continue;
                }
                a = (y2 - y1) / (x2 - x1);
                b = y2 - a * x2;
            }
            *slot = quick_saturate_word(a * y + b);
        }
        Some(out)
    }

    /// `cmsReverseToneCurve`.
    pub(super) fn reverse(&self) -> Option<Self> {
        self.reverse_with(4096)
    }

    /// `GetInterval`.
    fn interval(&self, value: f64) -> Option<usize> {
        let domain = self.interpolator.domain[0] as usize;
        if domain < 1 {
            return None;
        }
        let table = &self.table;
        let contains = |cell: usize| {
            let (y0, y1) = (f64::from(table[cell]), f64::from(table[cell + 1]));
            if y0 <= y1 {
                value >= y0 && value <= y1
            } else {
                value >= y1 && value <= y0
            }
        };
        if table[0] < table[domain] {
            (0..domain).rev().find(|&cell| contains(cell))
        } else {
            (0..domain).find(|&cell| contains(cell))
        }
    }
}

/// `sigmoid_base`.
fn sigmoid_base(k: f64, t: f64) -> f64 {
    (1.0 / (1.0 + exp(-k * t))) - 0.5
}

/// `inverted_sigmoid_base`.
fn inverted_sigmoid_base(k: f64, t: f64) -> f64 {
    -log((1.0 / (t + 0.5)) - 1.0) / k
}

/// `DefaultEvalParametricFn` for the positive (forward) types.
fn evaluate_forward(kind: i32, p: &[f64; 10], r: f64) -> f64 {
    let near_zero = |value: f64| value.abs() < MATRIX_DET_TOLERANCE;
    match kind {
        1 if r < 0.0 => {
            if (p[0] - 1.0).abs() < MATRIX_DET_TOLERANCE {
                r
            } else {
                0.0
            }
        }
        1 => pow(r, p[0]),
        2 | 3 if near_zero(p[1]) => 0.0,
        2 => {
            let e = p[1] * r + p[2];
            if r >= -p[2] / p[1] && e > 0.0 {
                pow(e, p[0])
            } else {
                0.0
            }
        }
        3 => {
            let disc = -p[2] / p[1];
            let disc = if disc < 0.0 { 0.0 } else { disc };
            if r >= disc {
                let e = p[1] * r + p[2];
                if e > 0.0 { pow(e, p[0]) + p[3] } else { 0.0 }
            } else {
                p[3]
            }
        }
        4 => {
            if r >= p[4] {
                let e = p[1] * r + p[2];
                if e > 0.0 { pow(e, p[0]) } else { 0.0 }
            } else {
                r * p[3]
            }
        }
        5 => {
            if r >= p[4] {
                let e = p[1] * r + p[2];
                if e > 0.0 { pow(e, p[0]) + p[5] } else { p[5] }
            } else {
                r * p[3] + p[6]
            }
        }
        6 => {
            let e = p[1] * r + p[2];
            if p[0] == 1.0 {
                e + p[3]
            } else if e < 0.0 {
                p[3]
            } else {
                pow(e, p[0]) + p[3]
            }
        }
        7 => {
            let e = p[2] * pow(r, p[0]) + p[3];
            if e <= 0.0 {
                p[4]
            } else {
                p[1] * log10(e) + p[4]
            }
        }
        8 => p[0] * pow(p[1], p[2] * r + p[3]) + p[4],
        108 if near_zero(p[0]) => 0.0,
        108 => pow(1.0 - pow(1.0 - r, 1.0 / p[0]), 1.0 / p[0]),
        109 => {
            let correction = 0.5 / sigmoid_base(p[0], 1.0);
            correction * sigmoid_base(p[0], 2.0 * r - 1.0) + 0.5
        }
        _ => 0.0,
    }
}

/// `DefaultEvalParametricFn` for the negative (inverse) types.
#[expect(
    clippy::manual_midpoint,
    reason = "C's `(x + 1) / 2`, overflow included"
)]
fn evaluate_inverse(kind: i32, p: &[f64; 10], r: f64) -> f64 {
    let near_zero = |value: f64| value.abs() < MATRIX_DET_TOLERANCE;
    match kind {
        -1 if r < 0.0 => {
            if (p[0] - 1.0).abs() < MATRIX_DET_TOLERANCE {
                r
            } else {
                0.0
            }
        }
        -1 if near_zero(p[0]) => f64::from(PLUS_INF),
        -1 => pow(r, 1.0 / p[0]),
        -2 | -3 | -6 if near_zero(p[0]) || near_zero(p[1]) => 0.0,
        -2 => {
            let value = if r < 0.0 {
                0.0
            } else {
                (pow(r, 1.0 / p[0]) - p[2]) / p[1]
            };
            if value < 0.0 { 0.0 } else { value }
        }
        -3 => {
            if r >= p[3] {
                let e = r - p[3];
                if e > 0.0 {
                    (pow(e, 1.0 / p[0]) - p[2]) / p[1]
                } else {
                    0.0
                }
            } else {
                -p[2] / p[1]
            }
        }
        -4 => {
            let e = p[1] * p[4] + p[2];
            let disc = if e < 0.0 { 0.0 } else { pow(e, p[0]) };
            if r >= disc {
                if near_zero(p[0]) || near_zero(p[1]) {
                    0.0
                } else {
                    (pow(r, 1.0 / p[0]) - p[2]) / p[1]
                }
            } else if near_zero(p[3]) {
                0.0
            } else {
                r / p[3]
            }
        }
        -5 => {
            let disc = p[3] * p[4] + p[6];
            if r >= disc {
                let e = r - p[5];
                if e < 0.0 || near_zero(p[0]) || near_zero(p[1]) {
                    0.0
                } else {
                    (pow(e, 1.0 / p[0]) - p[2]) / p[1]
                }
            } else if near_zero(p[3]) {
                0.0
            } else {
                (r - p[6]) / p[3]
            }
        }
        -6 => {
            let e = r - p[3];
            if e < 0.0 {
                0.0
            } else {
                (pow(e, 1.0 / p[0]) - p[2]) / p[1]
            }
        }
        -7 if near_zero(p[0]) || near_zero(p[1]) || near_zero(p[2]) => 0.0,
        -7 => pow((pow(10.0, (r - p[4]) / p[1]) - p[3]) / p[2], 1.0 / p[0]),
        -8 => {
            let disc = r - p[4];
            if disc < 0.0 || near_zero(p[0]) || near_zero(p[2]) {
                0.0
            } else {
                (log(disc / p[0]) / log(p[1]) - p[3]) / p[2]
            }
        }
        -108 => 1.0 - pow(1.0 - pow(r, p[0]), p[0]),
        -109 => {
            let correction = 0.5 / sigmoid_base(p[0], 1.0);
            (inverted_sigmoid_base(p[0], (r - 0.5) / correction) + 1.0) / 2.0
        }
        _ => 0.0,
    }
}

/// `DefaultEvalParametricFn`.
pub(super) fn evaluate_parametric(kind: i32, params: &[f64; 10], value: f64) -> f64 {
    if kind > 0 {
        evaluate_forward(kind, params, value)
    } else {
        evaluate_inverse(kind, params, value)
    }
}
