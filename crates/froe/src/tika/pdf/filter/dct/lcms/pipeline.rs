//! `cmslut.c`: stages and the pipelines that chain them, evaluated in
//! `float` the way `_LUTeval16` and `_LUTevalFloat` do.

use super::curve::ToneCurve;
use super::interpolate::{FLOAT, InterpParams};
use super::number::{
    MAX_CHANNELS, MAX_ENCODEABLE_XYZ, MAX_INPUT_DIMENSIONS, MAX_STAGE_CHANNELS, quick_saturate_word,
};
use super::pcs::{lab_to_xyz, xyz_to_lab};
use super::signal;

/// `cmsSigCurveSetElemType`.
pub(super) const CURVES: u32 = 0x6376_7374;
/// `cmsSigMatrixElemType`.
pub(super) const MATRIX: u32 = 0x6D61_7466;
/// `cmsSigCLutElemType`.
pub(super) const CLUT: u32 = 0x636C_7574;
/// `cmsSigLab2XYZElemType`.
pub(super) const LAB_TO_XYZ: u32 = 0x6C32_7820;
/// `cmsSigXYZ2LabElemType`.
pub(super) const XYZ_TO_LAB: u32 = 0x7832_6C20;
/// `cmsSigLabV2toV4`.
pub(super) const LAB_V2_TO_V4: u32 = 0x3220_3420;
/// `cmsSigLabV4toV2`.
pub(super) const LAB_V4_TO_V2: u32 = 0x3420_3220;
/// `cmsSigIdentityElemType`.
pub(super) const IDENTITY: u32 = 0x6964_6E20;
/// `cmsSigLab2FloatPCS`.
pub(super) const LAB_TO_FLOAT: u32 = 0x6432_6C20;
/// `cmsSigFloatPCS2Lab`.
pub(super) const FLOAT_TO_LAB: u32 = 0x6C32_6420;
/// `cmsSigXYZ2FloatPCS`.
pub(super) const XYZ_TO_FLOAT: u32 = 0x6432_7820;
/// `cmsSigFloatPCS2XYZ`.
pub(super) const FLOAT_TO_XYZ: u32 = 0x7832_6420;
/// `MAX_MEMORY_FOR_ALLOC`.
pub(super) const MEMORY_LIMIT: u64 = 512 * 1024 * 1024;

/// What a stage holds and evaluates.
#[derive(Clone, Debug)]
pub(super) enum Data {
    /// `_cmsStageToneCurvesData`.
    Curves(Vec<ToneCurve>),
    /// `_cmsStageMatrixData`: rows × columns, and an offset per row.
    Matrix(Vec<f64>, Option<Vec<f64>>),
    /// A 16-bit `_cmsStageCLutData`.
    Table16(Vec<u16>, InterpParams),
    /// A `float` `_cmsStageCLutData`.
    TableFloat(Vec<f32>, InterpParams),
    /// `EvaluateLab2XYZ`.
    LabToXyz,
    /// `EvaluateXYZ2Lab`.
    XyzToLab,
}

/// `cmsStage`.
#[derive(Clone, Debug)]
pub(super) struct Stage {
    /// `Type`.
    pub(super) kind: u32,
    /// `Implements`.
    pub(super) implements: u32,
    /// `InputChannels`.
    pub(super) inputs: usize,
    /// `OutputChannels`.
    pub(super) outputs: usize,
    /// `Data`.
    pub(super) data: Data,
}

impl Stage {
    /// `_cmsStageAllocPlaceholder`.
    fn new(kind: u32, inputs: usize, outputs: usize, data: Data) -> Self {
        Self {
            kind,
            implements: kind,
            inputs,
            outputs,
            data,
        }
    }

    /// `cmsStageAllocToneCurves` with these curves.
    pub(super) fn curves(curves: &[ToneCurve]) -> Option<Self> {
        if curves.is_empty() {
            return None;
        }
        let curves = curves
            .iter()
            .map(ToneCurve::duplicate)
            .collect::<Option<Vec<_>>>()?;
        Some(Self::new(
            CURVES,
            curves.len(),
            curves.len(),
            Data::Curves(curves),
        ))
    }

    /// `cmsStageAllocMatrix(rows, columns, values, offset)`.
    pub(super) fn matrix(
        rows: usize,
        columns: usize,
        values: &[f64],
        offset: Option<&[f64]>,
    ) -> Option<Self> {
        let count = rows * columns;
        if count == 0 {
            return None;
        }
        Some(Self::new(
            MATRIX,
            columns,
            rows,
            Data::Matrix(
                values[..count].to_vec(),
                offset.map(|offset| offset[..rows].to_vec()),
            ),
        ))
    }

    /// `cmsStageAllocMatrix` with an `Implements` of its own.
    fn special_matrix(implements: u32, diagonal: [f64; 3], offset: Option<[f64; 3]>) -> Self {
        let values = [
            diagonal[0],
            0.0,
            0.0,
            0.0,
            diagonal[1],
            0.0,
            0.0,
            0.0,
            diagonal[2],
        ];
        let mut stage = Self::matrix(3, 3, &values, offset.as_ref().map(|offset| &offset[..]))
            .expect("a 3x3 matrix");
        stage.implements = implements;
        stage
    }

    /// `_cmsStageAllocLabV2ToV4`.
    pub(super) fn lab_v2_to_v4() -> Self {
        let scale = 65535.0 / 65280.0;
        Self::special_matrix(LAB_V2_TO_V4, [scale; 3], None)
    }

    /// `_cmsStageAllocLabV4ToV2`.
    pub(super) fn lab_v4_to_v2() -> Self {
        let scale = 65280.0 / 65535.0;
        Self::special_matrix(LAB_V4_TO_V2, [scale; 3], None)
    }

    /// `_cmsStageNormalizeFromLabFloat`.
    pub(super) fn normalize_from_lab_float() -> Self {
        Self::special_matrix(
            LAB_TO_FLOAT,
            [1.0 / 100.0, 1.0 / 255.0, 1.0 / 255.0],
            Some([0.0, 128.0 / 255.0, 128.0 / 255.0]),
        )
    }

    /// `_cmsStageNormalizeFromXyzFloat`.
    pub(super) fn normalize_from_xyz_float() -> Self {
        Self::special_matrix(XYZ_TO_FLOAT, [32768.0 / 65535.0; 3], None)
    }

    /// `_cmsStageNormalizeToLabFloat`.
    pub(super) fn normalize_to_lab_float() -> Self {
        Self::special_matrix(
            FLOAT_TO_LAB,
            [100.0, 255.0, 255.0],
            Some([0.0, -128.0, -128.0]),
        )
    }

    /// `_cmsStageNormalizeToXyzFloat`.
    pub(super) fn normalize_to_xyz_float() -> Self {
        Self::special_matrix(FLOAT_TO_XYZ, [65535.0 / 32768.0; 3], None)
    }

    /// `_cmsStageAllocLab2XYZ`.
    pub(super) fn lab_to_xyz() -> Self {
        Self::new(LAB_TO_XYZ, 3, 3, Data::LabToXyz)
    }

    /// `_cmsStageAllocXYZ2Lab`.
    pub(super) fn xyz_to_lab() -> Self {
        Self::new(XYZ_TO_LAB, 3, 3, Data::XyzToLab)
    }

    /// A CLUT stage over a table [`prepare_table`] sized.
    pub(super) fn table16(params: InterpParams, table: Vec<u16>) -> Self {
        Self::new(
            CLUT,
            params.inputs,
            params.outputs,
            Data::Table16(table, params),
        )
    }

    /// A `float` CLUT stage over a table [`prepare_table`] sized.
    pub(super) fn table_float(params: InterpParams, table: Vec<f32>) -> Self {
        Self::new(
            CLUT,
            params.inputs,
            params.outputs,
            Data::TableFloat(table, params),
        )
    }

    /// `_cmsStageAllocIdentityCLut`: a 2-point CLUT sampled as identity.
    pub(super) fn identity_table(channels: usize) -> Option<Self> {
        let (entries, params) =
            prepare_table(&[2; MAX_INPUT_DIMENSIONS], channels, channels, false)?;
        let points = entries as usize / channels;
        let mut table = vec![0u16; entries as usize];
        for point in 0..points {
            let mut rest = point;
            for input in (0..channels).rev() {
                let colorant = rest % 2;
                rest /= 2;
                table[point * channels + input] = super::number::quantize(colorant as f64, 2);
            }
        }
        let mut stage = Self::table16(params, table);
        stage.implements = IDENTITY;
        Some(stage)
    }

    /// The stage's `EvalPtr`.
    pub(super) fn evaluate(&self, input: &[f32], output: &mut [f32]) {
        match &self.data {
            Data::Curves(curves) => {
                for (index, curve) in curves.iter().enumerate() {
                    output[index] = curve.eval_float(input[index]);
                }
            }
            Data::Matrix(values, offset) => {
                for row in 0..self.outputs {
                    let mut sum = 0.0f64;
                    for column in 0..self.inputs {
                        sum += f64::from(input[column]) * values[row * self.inputs + column];
                    }
                    if let Some(offset) = offset {
                        sum += offset[row];
                    }
                    output[row] = sum as f32;
                }
            }
            Data::Table16(table, params) => {
                let mut input16 = [0u16; MAX_STAGE_CHANNELS];
                let mut output16 = [0u16; MAX_STAGE_CHANNELS];
                for index in 0..self.inputs {
                    input16[index] = quick_saturate_word(f64::from(input[index]) * 65535.0);
                }
                params.lerp16(table, &input16, &mut output16);
                for index in 0..self.outputs {
                    output[index] = f32::from(output16[index]) / 65535.0f32;
                }
            }
            Data::TableFloat(table, params) => params.lerp_float(table, input, output),
            Data::LabToXyz => {
                let lab = [
                    f64::from(input[0]) * 100.0,
                    f64::from(input[1]) * 255.0 - 128.0,
                    f64::from(input[2]) * 255.0 - 128.0,
                ];
                let xyz = lab_to_xyz(&lab);
                for index in 0..3 {
                    output[index] = (xyz[index] / MAX_ENCODEABLE_XYZ) as f32;
                }
            }
            Data::XyzToLab => {
                let xyz = [
                    f64::from(input[0]) * MAX_ENCODEABLE_XYZ,
                    f64::from(input[1]) * MAX_ENCODEABLE_XYZ,
                    f64::from(input[2]) * MAX_ENCODEABLE_XYZ,
                ];
                let lab = xyz_to_lab(&xyz);
                output[0] = (lab[0] / 100.0) as f32;
                output[1] = ((lab[1] + 128.0) / 255.0) as f32;
                output[2] = ((lab[2] + 128.0) / 255.0) as f32;
            }
        }
    }

    /// The curves of a curve set.
    pub(super) fn tone_curves(&self) -> &[ToneCurve] {
        match &self.data {
            Data::Curves(curves) => curves,
            _ => &[],
        }
    }
}

/// `CubeSize(dims, b)`: 0 for a dimension under 2 or an overflow.
fn cube_size(dimensions: &[u32], inputs: usize) -> u32 {
    let mut size: u32 = 1;
    for &dimension in dimensions[..inputs].iter().rev() {
        if dimension <= 1 {
            return 0;
        }
        size = size.wrapping_mul(dimension);
        if size > u32::MAX / dimension {
            return 0;
        }
    }
    if size > u32::MAX / 15 {
        return 0;
    }
    size
}

/// `_cmsCalloc(count, size)`'s refusals: nothing for an empty or
/// overflowing request, or one over [`MEMORY_LIMIT`].
pub(super) fn can_allocate(count: u32, size: u32) -> bool {
    let total = count.wrapping_mul(size);
    total != 0
        && count < u32::MAX / size
        && total >= count
        && total >= size
        && u64::from(total) <= MEMORY_LIMIT
}

/// The checks `cmsStageAllocCLut16bitGranular` and
/// `cmsStageAllocCLutFloatGranular` make before they fill the table: its
/// entry count, and the interpolation over it.
pub(super) fn prepare_table(
    grid: &[u32],
    inputs: usize,
    outputs: usize,
    float: bool,
) -> Option<(u32, InterpParams)> {
    if inputs > MAX_INPUT_DIMENSIONS {
        signal(
            2,
            &format!("Too many input channels ({inputs} channels, max={MAX_INPUT_DIMENSIONS})"),
        );
        return None;
    }
    let entries = (outputs as u32).wrapping_mul(cube_size(grid, inputs));
    if entries == 0 || !can_allocate(entries, if float { 4 } else { 2 }) {
        return None;
    }
    let params = InterpParams::new(grid, inputs, outputs, if float { FLOAT } else { 0 })?;
    Some((entries, params))
}

/// `cmsPipeline`.
#[derive(Clone, Debug)]
pub(super) struct Pipeline {
    /// `Elements`.
    pub(super) stages: Vec<Stage>,
    /// `InputChannels`.
    pub(super) inputs: usize,
    /// `OutputChannels`.
    pub(super) outputs: usize,
}

impl Pipeline {
    /// `cmsPipelineAlloc`.
    pub(super) fn new(inputs: usize, outputs: usize) -> Option<Self> {
        if inputs >= MAX_CHANNELS || outputs >= MAX_CHANNELS {
            return None;
        }
        Some(Self {
            stages: Vec::new(),
            inputs,
            outputs,
        })
    }

    /// `BlessLUT`.
    fn bless(&mut self) -> bool {
        let (Some(first), Some(last)) = (self.stages.first(), self.stages.last()) else {
            return true;
        };
        self.inputs = first.inputs;
        self.outputs = last.outputs;
        self.stages
            .windows(2)
            .all(|pair| pair[1].inputs == pair[0].outputs)
    }

    /// `cmsPipelineInsertStage(lut, cmsAT_BEGIN, stage)`: the stage stays
    /// even when the chain no longer fits.
    pub(super) fn prepend(&mut self, stage: Option<Stage>) -> bool {
        let Some(stage) = stage else {
            return false;
        };
        self.stages.insert(0, stage);
        self.bless()
    }

    /// `cmsPipelineInsertStage(lut, cmsAT_END, stage)`.
    pub(super) fn append(&mut self, stage: Option<Stage>) -> bool {
        let Some(stage) = stage else {
            return false;
        };
        self.stages.push(stage);
        self.bless()
    }

    /// `cmsPipelineCat(self, other)`.
    pub(super) fn concatenate(&mut self, other: &Self) -> bool {
        if self.stages.is_empty() && other.stages.is_empty() {
            self.inputs = other.inputs;
            self.outputs = other.outputs;
        }
        for stage in &other.stages {
            if !self.append(Some(stage.clone())) {
                return false;
            }
        }
        self.bless()
    }

    /// `cmsPipelineDup`.
    pub(super) fn duplicate(&self) -> Option<Self> {
        let mut copy = self.clone();
        copy.bless().then_some(copy)
    }

    /// `cmsPipelineCheckAndRetreiveStages`: whether the stage types are
    /// exactly these.
    pub(super) fn has_kinds(&self, kinds: &[u32]) -> bool {
        self.stages.len() == kinds.len()
            && self
                .stages
                .iter()
                .zip(kinds)
                .all(|(stage, &kind)| stage.kind == kind)
    }

    /// `_LUTevalFloat`.
    pub(super) fn evaluate_float(&self, input: &[f32], output: &mut [f32]) {
        let mut storage = [[0f32; MAX_STAGE_CHANNELS]; 2];
        storage[0][..self.inputs].copy_from_slice(&input[..self.inputs]);
        let mut phase = 0;
        for stage in &self.stages {
            let (low, high) = storage.split_at_mut(1);
            if phase == 0 {
                stage.evaluate(&low[0], &mut high[0]);
            } else {
                stage.evaluate(&high[0], &mut low[0]);
            }
            phase ^= 1;
        }
        output[..self.outputs].copy_from_slice(&storage[phase][..self.outputs]);
    }

    /// `_LUTeval16`.
    pub(super) fn evaluate16(&self, input: &[u16], output: &mut [u16]) {
        let mut values = [0f32; MAX_STAGE_CHANNELS];
        for index in 0..self.inputs {
            values[index] = f32::from(input[index]) / 65535.0f32;
        }
        let mut result = [0f32; MAX_STAGE_CHANNELS];
        self.evaluate_float(&values, &mut result);
        for index in 0..self.outputs {
            output[index] = quick_saturate_word(f64::from(result[index]) * 65535.0);
        }
    }
}
