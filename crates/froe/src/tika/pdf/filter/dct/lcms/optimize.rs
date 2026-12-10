//! `cmsopt.c` for 8-bit `PT_ANY` formats: `PreOptimize`, then joining
//! curves or a matrix shaper, else the pipeline as it stands (the
//! linearization and resampling passes give up on `PT_ANY`).

use super::curve::ToneCurve;
use super::number::{c_int, from_8_to_16, from_16_to_8, quick_saturate_word};
use super::pcs::{Matrix, is_identity, multiply, unflatten};
use super::pipeline::{
    CURVES, Data, FLOAT_TO_LAB, FLOAT_TO_XYZ, IDENTITY, LAB_TO_FLOAT, LAB_TO_XYZ, LAB_V2_TO_V4,
    LAB_V4_TO_V2, MATRIX, Pipeline, Stage, XYZ_TO_FLOAT, XYZ_TO_LAB,
};
use super::transform::Format;

/// `PRELINEARIZATION_POINTS`.
const PRELINEARIZATION_POINTS: usize = 4096;

/// How the optimised pipeline evaluates 16-bit values.
pub(super) enum Evaluator {
    /// `FastIdentity16` over this many channels.
    Identity(usize),
    /// `FastEvaluateCurves8`: 256 entries a curve, indexed by the high
    /// byte.
    Curves8(Vec<Vec<u16>>),
    /// `FastEvaluateCurves16`.
    Curves16(Vec<Vec<u16>>),
    /// `MatShaperEval16`.
    MatrixShaper(Box<MatrixShaper>),
    /// `_LUTeval16`.
    Pipeline(Pipeline),
}

/// `MatShaper8Data`.
pub(super) struct MatrixShaper {
    /// `Shaper1R`, `Shaper1G`, `Shaper1B`.
    first: [[i32; 256]; 3],
    /// `Shaper2R`, `Shaper2G`, `Shaper2B`.
    second: Vec<Vec<u16>>,
    /// `Mat`.
    matrix: [[i32; 3]; 3],
    /// `Off`.
    offset: [i32; 3],
}

impl Evaluator {
    /// The evaluator's `Eval16Fn`.
    pub(super) fn evaluate(&self, input: &[u16], output: &mut [u16]) {
        match self {
            Self::Identity(channels) => output[..*channels].copy_from_slice(&input[..*channels]),
            Self::Curves8(curves) => {
                for (index, curve) in curves.iter().enumerate() {
                    output[index] = curve[usize::from(input[index] >> 8)];
                }
            }
            Self::Curves16(curves) => {
                for (index, curve) in curves.iter().enumerate() {
                    output[index] = curve[usize::from(input[index])];
                }
            }
            Self::MatrixShaper(shaper) => shaper.evaluate(input, output),
            Self::Pipeline(lut) => lut.evaluate16(input, output),
        }
    }
}

impl MatrixShaper {
    /// `MatShaperEval16`, in 32-bit wrapping arithmetic.
    fn evaluate(&self, input: &[u16], output: &mut [u16]) {
        let rgb: [i32; 3] =
            std::array::from_fn(|channel| self.first[channel][usize::from(input[channel] & 0xff)]);
        for (row, out) in output.iter_mut().take(3).enumerate() {
            let sum = self.matrix[row][0]
                .wrapping_mul(rgb[0])
                .wrapping_add(self.matrix[row][1].wrapping_mul(rgb[1]))
                .wrapping_add(self.matrix[row][2].wrapping_mul(rgb[2]))
                .wrapping_add(self.offset[row])
                .wrapping_add(0x2000)
                >> 14;
            let index = sum.clamp(0, 16384) as usize;
            *out = self.second[row][index];
        }
    }
}

/// `_cmsOptimizePipeline` for formats that are neither `float` nor
/// flagged `cmsFLAGS_NOOPTIMIZE`.
pub(super) fn optimize(lut: Pipeline, input: Format, output: Format) -> Evaluator {
    let mut lut = lut;
    if lut.stages.is_empty() {
        return Evaluator::Identity(lut.inputs);
    }
    pre_optimize(&mut lut);
    if lut.stages.is_empty() {
        return Evaluator::Identity(lut.inputs);
    }
    if let Some(evaluator) = join_curves(&lut, input) {
        return evaluator;
    }
    if let Some(evaluator) = matrix_shaper(&lut, input, output) {
        return evaluator;
    }
    Evaluator::Pipeline(lut)
}

/// `_Remove1Op`.
fn remove_one(lut: &mut Pipeline, op: u32) -> bool {
    let before = lut.stages.len();
    lut.stages.retain(|stage| stage.implements != op);
    lut.stages.len() != before
}

/// `_Remove2Op`.
fn remove_two(lut: &mut Pipeline, first: u32, second: u32) -> bool {
    let mut any = false;
    let mut index = 0;
    while index + 1 < lut.stages.len() {
        if lut.stages[index].implements == first && lut.stages[index + 1].implements == second {
            lut.stages.drain(index..index + 2);
            any = true;
        } else {
            index += 1;
        }
    }
    any
}

/// A 3×3 matrix stage's values and offset.
fn matrix_of(stage: &Stage) -> (Matrix, Option<&[f64]>) {
    match &stage.data {
        Data::Matrix(values, offset) => (unflatten(values), offset.as_deref()),
        _ => unreachable!("a stage of type matf holds a matrix"),
    }
}

/// `_MultiplyMatrix`: it gives up, reporting nothing, at the first pair
/// with an offset or that is not 3×3.
fn multiply_matrices(lut: &mut Pipeline) -> bool {
    let tolerance = f64::from(0.00001f32);
    let mut any = false;
    let mut index = 0;
    while index + 1 < lut.stages.len() {
        let (first, second) = (&lut.stages[index], &lut.stages[index + 1]);
        if first.implements != MATRIX || second.implements != MATRIX {
            index += 1;
            continue;
        }
        let (m1, offset1) = matrix_of(first);
        let (m2, offset2) = matrix_of(second);
        let square = |stage: &Stage| stage.inputs == 3 && stage.outputs == 3;
        if offset1.is_some() || offset2.is_some() || !square(first) || !square(second) {
            return false;
        }
        let result = multiply(&m2, &m1);
        lut.stages.drain(index..index + 2);
        let identity = (0..3).all(|row| {
            (0..3).all(|column| {
                (f64::from(u8::from(row == column)) - result[row][column]).abs() < tolerance
            })
        });
        if !identity {
            let values = super::pcs::flatten(&result);
            let stage = Stage::matrix(3, 3, &values, None).expect("a 3x3 matrix");
            lut.stages.insert(index, stage);
        }
        any = true;
    }
    any
}

/// `PreOptimize`.
fn pre_optimize(lut: &mut Pipeline) {
    loop {
        let mut changed = remove_one(lut, IDENTITY);
        changed |= remove_two(lut, XYZ_TO_LAB, LAB_TO_XYZ);
        changed |= remove_two(lut, LAB_TO_XYZ, XYZ_TO_LAB);
        changed |= remove_two(lut, LAB_V4_TO_V2, LAB_V2_TO_V4);
        changed |= remove_two(lut, LAB_V2_TO_V4, LAB_V4_TO_V2);
        changed |= remove_two(lut, LAB_TO_FLOAT, FLOAT_TO_LAB);
        changed |= remove_two(lut, XYZ_TO_FLOAT, FLOAT_TO_XYZ);
        changed |= multiply_matrices(lut);
        if !changed {
            return;
        }
    }
}

/// `OptimizeByJoiningCurves`.
fn join_curves(source: &Pipeline, input: Format) -> Option<Evaluator> {
    if source.stages.iter().any(|stage| stage.kind != CURVES) {
        return None;
    }
    let channels = source.inputs;
    let mut tables = vec![vec![0u16; PRELINEARIZATION_POINTS]; channels];
    let mut values = [0f32; 16];
    let mut results = [0f32; 16];
    for point in 0..PRELINEARIZATION_POINTS {
        let value = (point as f64 / (PRELINEARIZATION_POINTS - 1) as f64) as f32;
        values[..channels].fill(value);
        source.evaluate_float(&values, &mut results);
        for (table, result) in tables.iter_mut().zip(results) {
            table[point] = quick_saturate_word(f64::from(result) * 65535.0);
        }
    }
    let curves = tables
        .iter()
        .map(|table| ToneCurve::tabulated(table))
        .collect::<Option<Vec<_>>>()?;
    if curves.iter().all(ToneCurve::is_linear) {
        return Some(Evaluator::Identity(channels));
    }
    Some(if input.bytes == 1 {
        Evaluator::Curves8(
            curves
                .iter()
                .map(|curve| {
                    (0..=255u8)
                        .map(|byte| curve.eval16(from_8_to_16(byte)))
                        .collect()
                })
                .collect(),
        )
    } else {
        Evaluator::Curves16(
            curves
                .iter()
                .map(|curve| (0..=u16::MAX).map(|value| curve.eval16(value)).collect())
                .collect(),
        )
    })
}

/// `DOUBLE_TO_1FIXED14`.
fn fixed14(value: f64) -> i32 {
    c_int((value * 16384.0 + 0.5).floor())
}

/// `OptimizeMatrixShaper`.
fn matrix_shaper(source: &Pipeline, input: Format, output: Format) -> Option<Evaluator> {
    if input.channels != 3 || output.channels != 3 || input.bytes != 1 {
        return None;
    }
    let stages = &source.stages;
    let square = |stage: &Stage| stage.inputs == 3 && stage.outputs == 3;
    let (first, result, offset, second) = if source.has_kinds(&[CURVES, MATRIX, MATRIX, CURVES]) {
        if !square(&stages[1]) || !square(&stages[2]) {
            return None;
        }
        let (m1, offset1) = matrix_of(&stages[1]);
        let (m2, offset2) = matrix_of(&stages[2]);
        if offset1.is_some() {
            return None;
        }
        (&stages[0], multiply(&m2, &m1), offset2, &stages[3])
    } else if source.has_kinds(&[CURVES, MATRIX, CURVES]) {
        if !square(&stages[1]) {
            return None;
        }
        let (matrix, offset) = matrix_of(&stages[1]);
        (&stages[0], matrix, offset, &stages[2])
    } else {
        return None;
    };
    if is_identity(&result) && offset.is_none() {
        let mut joined = Pipeline::new(source.inputs, source.outputs)?;
        if !joined.append(Some(first.clone())) || !joined.append(Some(second.clone())) {
            return None;
        }
        return Some(join_curves(&joined, input).unwrap_or(Evaluator::Pipeline(joined)));
    }
    let eight_bit_output = output.bytes == 1;
    let mut shaper = MatrixShaper {
        first: [[0; 256]; 3],
        second: vec![vec![0; 16385]; 3],
        matrix: [[0; 3]; 3],
        offset: [0; 3],
    };
    for (table, curve) in shaper.first.iter_mut().zip(first.tone_curves()) {
        for (index, entry) in table.iter_mut().enumerate() {
            let value = curve.eval_float((index as f64 / 255.0) as f32);
            *entry = if f64::from(value) < 131_072.0 {
                fixed14(f64::from(value))
            } else {
                0x7fff_ffff
            };
        }
    }
    for (table, curve) in shaper.second.iter_mut().zip(second.tone_curves()) {
        for (index, entry) in table.iter_mut().enumerate() {
            let value = curve
                .eval_float((index as f64 / 16384.0) as f32)
                .clamp(0.0, 1.0);
            let word = quick_saturate_word(f64::from(value) * 65535.0);
            *entry = if eight_bit_output {
                from_8_to_16(from_16_to_8(word))
            } else {
                word
            };
        }
    }
    for (row, values) in shaper.matrix.iter_mut().enumerate() {
        for (column, value) in values.iter_mut().enumerate() {
            *value = fixed14(result[row][column]);
        }
    }
    if let Some(offset) = offset {
        for (target, value) in shaper.offset.iter_mut().zip(offset) {
            *target = fixed14(*value);
        }
    }
    Some(Evaluator::MatrixShaper(Box::new(shaper)))
}
