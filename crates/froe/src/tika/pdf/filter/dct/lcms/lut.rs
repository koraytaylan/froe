//! `cmsio1.c`: the pipelines a profile contributes as input, output or
//! device link, from its LUT tags or its matrix and curves.

use std::rc::Rc;

use super::curve::ToneCurve;
use super::interpolate::TRILINEAR;
use super::number::{D50, MAX_ENCODEABLE_XYZ, space};
use super::pcs::{Matrix, flatten, inverse};
use super::pipeline::{Data, Pipeline, Stage};
use super::profile::{Profile, Value};
use super::types::LUT16;

/// `Device2PCS16`.
const DEVICE_TO_PCS16: [u32; 4] = [0x4132_4230, 0x4132_4231, 0x4132_4232, 0x4132_4231];
/// `Device2PCSFloat`.
const DEVICE_TO_PCS_FLOAT: [u32; 4] = [0x4432_4230, 0x4432_4231, 0x4432_4232, 0x4432_4233];
/// `PCS2Device16`.
const PCS_TO_DEVICE16: [u32; 4] = [0x4232_4130, 0x4232_4131, 0x4232_4132, 0x4232_4131];
/// `PCS2DeviceFloat`.
const PCS_TO_DEVICE_FLOAT: [u32; 4] = [0x4232_4430, 0x4232_4431, 0x4232_4432, 0x4232_4433];
/// `cmsSigGrayTRCTag`.
const GRAY_TRC: u32 = 0x6B54_5243;
/// `cmsSigRedColorantTag`, green and blue.
const COLORANTS: [u32; 3] = [0x7258_595A, 0x6758_595A, 0x6258_595A];
/// `cmsSigRedTRCTag`, green and blue.
const TRCS: [u32; 3] = [0x7254_5243, 0x6754_5243, 0x6254_5243];

/// `InpAdj`.
const INPUT_ADJUST: f64 = 1.0 / MAX_ENCODEABLE_XYZ;
/// `OutpAdj`.
const OUTPUT_ADJUST: f64 = MAX_ENCODEABLE_XYZ;

/// A cooked tag as the pipeline it holds.
fn read_pipeline(profile: &mut Profile, signature: u32) -> Option<Rc<Value>> {
    profile
        .read_tag(signature)
        .filter(|value| matches!(**value, Value::Pipeline(_)))
}

/// `cmsPipelineDup` of a cooked pipeline.
fn duplicate(value: &Value) -> Option<Pipeline> {
    match value {
        Value::Pipeline(lut) => lut.duplicate(),
        _ => None,
    }
}

/// A cooked tone curve.
fn read_curve(profile: &mut Profile, signature: u32) -> Option<Rc<Value>> {
    profile
        .read_tag(signature)
        .filter(|value| matches!(**value, Value::Curve(_)))
}

/// The curve of a value [`read_curve`] returned.
fn curve_of(value: &Value) -> &ToneCurve {
    match value {
        Value::Curve(curve) => curve,
        _ => unreachable!("read_curve returns curves"),
    }
}

/// `ReadICCMatrixRGB2XYZ`: all three colorants are read before any is
/// checked.
fn read_rgb_matrix(profile: &mut Profile) -> Option<Matrix> {
    let colorant = |profile: &mut Profile, signature| match profile.read_tag(signature).as_deref() {
        Some(Value::Xyz(xyz)) => Some(*xyz),
        _ => None,
    };
    let x = colorant(profile, COLORANTS[0]);
    let y = colorant(profile, COLORANTS[1]);
    let z = colorant(profile, COLORANTS[2]);
    let (red, green, blue) = (x?, y?, z?);
    Some([
        [red[0], green[0], blue[0]],
        [red[1], green[1], blue[1]],
        [red[2], green[2], blue[2]],
    ])
}

/// The three TRCs, all read before any is checked.
fn read_trcs(profile: &mut Profile) -> Option<[Rc<Value>; 3]> {
    let red = read_curve(profile, TRCS[0]);
    let green = read_curve(profile, TRCS[1]);
    let blue = read_curve(profile, TRCS[2]);
    Some([red?, green?, blue?])
}

/// `ChangeInterpolationToTrilinear`.
fn trilinear(lut: &mut Pipeline) {
    for stage in &mut lut.stages {
        if let Data::Table16(_, params) | Data::TableFloat(_, params) = &mut stage.data {
            let flags = params.flags | TRILINEAR;
            params.set_flags(flags);
        }
    }
}

/// The normalising stages of a `float` tag: `before` for the space it
/// takes, `after` for the one it gives.
fn normalize_float(lut: &mut Pipeline, before: u32, after: u32) -> Option<()> {
    let to = match before {
        space::LAB => Some(Stage::normalize_to_lab_float()),
        space::XYZ => Some(Stage::normalize_to_xyz_float()),
        _ => None,
    };
    if let Some(stage) = to
        && !lut.prepend(Some(stage))
    {
        return None;
    }
    let from = match after {
        space::LAB => Some(Stage::normalize_from_lab_float()),
        space::XYZ => Some(Stage::normalize_from_xyz_float()),
        _ => None,
    };
    if let Some(stage) = from
        && !lut.append(Some(stage))
    {
        return None;
    }
    Some(())
}

/// `_cmsReadFloatInputTag`, `_cmsReadFloatOutputTag` and
/// `_cmsReadFloatDevicelinkTag`.
fn read_float_tag(
    profile: &mut Profile,
    signature: u32,
    before: u32,
    after: u32,
) -> Option<Pipeline> {
    let value = read_pipeline(profile, signature);
    let mut lut = duplicate(value.as_deref()?)?;
    normalize_float(&mut lut, before, after)?;
    Some(lut)
}

/// `_cmsReadInputLUT` (a named colour profile never gets here).
pub(super) fn read_input(profile: &mut Profile, intent: u32) -> Option<Pipeline> {
    if intent <= 3 {
        let float = DEVICE_TO_PCS_FLOAT[intent as usize];
        if profile.has_tag(float) {
            let (color_space, pcs) = (profile.color_space, profile.pcs);
            return read_float_tag(profile, float, color_space, pcs);
        }
        let mut tag = DEVICE_TO_PCS16[intent as usize];
        if !profile.has_tag(tag) {
            tag = DEVICE_TO_PCS16[0];
        }
        if profile.has_tag(tag) {
            let value = read_pipeline(profile, tag)?;
            let original = profile.true_type(tag);
            let mut lut = duplicate(&value)?;
            if original != LUT16 || profile.pcs != space::LAB {
                return Some(lut);
            }
            if profile.color_space == space::LAB && !lut.prepend(Some(Stage::lab_v4_to_v2())) {
                return None;
            }
            return lut.append(Some(Stage::lab_v2_to_v4())).then_some(lut);
        }
    }
    if profile.color_space == space::GRAY {
        return gray_input(profile);
    }
    rgb_input(profile)
}

/// `BuildGrayInputMatrixPipeline`.
fn gray_input(profile: &mut Profile) -> Option<Pipeline> {
    let value = read_curve(profile, GRAY_TRC)?;
    let trc = curve_of(&value);
    let mut lut = Pipeline::new(1, 3)?;
    if profile.pcs == space::LAB {
        let empty = ToneCurve::tabulated(&[0x8080, 0x8080])?;
        let curves = [trc.clone(), empty.clone(), empty];
        let ok = lut.append(Stage::matrix(3, 1, &[1.0, 1.0, 1.0], None))
            && lut.append(Stage::curves(&curves));
        return ok.then_some(lut);
    }
    let matrix = [
        INPUT_ADJUST * D50[0],
        INPUT_ADJUST * D50[1],
        INPUT_ADJUST * D50[2],
    ];
    let ok = lut.append(Stage::curves(std::slice::from_ref(trc)))
        && lut.append(Stage::matrix(3, 1, &matrix, None));
    ok.then_some(lut)
}

/// `BuildRGBInputMatrixShaper`.
fn rgb_input(profile: &mut Profile) -> Option<Pipeline> {
    let mut matrix = read_rgb_matrix(profile)?;
    for row in &mut matrix {
        for value in row.iter_mut() {
            *value *= INPUT_ADJUST;
        }
    }
    let trcs = read_trcs(profile)?;
    let curves: Vec<ToneCurve> = trcs.iter().map(|value| curve_of(value).clone()).collect();
    let mut lut = Pipeline::new(3, 3)?;
    if !lut.append(Stage::curves(&curves))
        || !lut.append(Stage::matrix(3, 3, &flatten(&matrix), None))
    {
        return None;
    }
    if profile.pcs == space::LAB && !lut.append(Some(Stage::xyz_to_lab())) {
        return None;
    }
    Some(lut)
}

/// `_cmsReadOutputLUT`.
pub(super) fn read_output(profile: &mut Profile, intent: u32) -> Option<Pipeline> {
    if intent <= 3 {
        let float = PCS_TO_DEVICE_FLOAT[intent as usize];
        if profile.has_tag(float) {
            let (color_space, pcs) = (profile.color_space, profile.pcs);
            return read_float_tag(profile, float, pcs, color_space);
        }
        let mut tag = PCS_TO_DEVICE16[intent as usize];
        if !profile.has_tag(tag) {
            tag = PCS_TO_DEVICE16[0];
        }
        if profile.has_tag(tag) {
            let value = read_pipeline(profile, tag)?;
            let original = profile.true_type(tag);
            let mut lut = duplicate(&value)?;
            if profile.pcs == space::LAB {
                trilinear(&mut lut);
            }
            if original != LUT16 || profile.pcs != space::LAB {
                return Some(lut);
            }
            if !lut.prepend(Some(Stage::lab_v4_to_v2())) {
                return None;
            }
            if profile.color_space == space::LAB && !lut.append(Some(Stage::lab_v2_to_v4())) {
                return None;
            }
            return Some(lut);
        }
    }
    if profile.color_space == space::GRAY {
        return gray_output(profile);
    }
    rgb_output(profile)
}

/// `BuildGrayOutputPipeline`.
fn gray_output(profile: &mut Profile) -> Option<Pipeline> {
    let value = read_curve(profile, GRAY_TRC)?;
    let reversed = curve_of(&value).reverse()?;
    let mut lut = Pipeline::new(3, 1)?;
    let matrix = if profile.pcs == space::LAB {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, OUTPUT_ADJUST * D50[1], 0.0]
    };
    if !lut.append(Stage::matrix(1, 3, &matrix, None)) {
        return None;
    }
    lut.append(Stage::curves(&[reversed])).then_some(lut)
}

/// `BuildRGBOutputMatrixShaper`.
fn rgb_output(profile: &mut Profile) -> Option<Pipeline> {
    let matrix = read_rgb_matrix(profile)?;
    let mut inverted = inverse(&matrix)?;
    for row in &mut inverted {
        for value in row.iter_mut() {
            *value *= OUTPUT_ADJUST;
        }
    }
    let trcs = read_trcs(profile)?;
    let reversed: Vec<Option<ToneCurve>> =
        trcs.iter().map(|value| curve_of(value).reverse()).collect();
    let reversed = reversed.into_iter().collect::<Option<Vec<_>>>()?;
    let mut lut = Pipeline::new(3, 3)?;
    if profile.pcs == space::LAB && !lut.append(Some(Stage::lab_to_xyz())) {
        return None;
    }
    let ok = lut.append(Stage::matrix(3, 3, &flatten(&inverted), None))
        && lut.append(Stage::curves(&reversed));
    ok.then_some(lut)
}

/// `_cmsReadDevicelinkLUT` (a named colour profile never gets here).
pub(super) fn read_device_link(profile: &mut Profile, intent: u32) -> Option<Pipeline> {
    if intent > 3 {
        return None;
    }
    let float = DEVICE_TO_PCS_FLOAT[intent as usize];
    if profile.has_tag(float) {
        let (color_space, pcs) = (profile.color_space, profile.pcs);
        return read_float_tag(profile, float, color_space, pcs);
    }
    if profile.has_tag(DEVICE_TO_PCS_FLOAT[0]) {
        let value = read_pipeline(profile, DEVICE_TO_PCS_FLOAT[0]);
        return duplicate(value.as_deref()?);
    }
    let mut tag = DEVICE_TO_PCS16[intent as usize];
    if !profile.has_tag(tag) {
        tag = DEVICE_TO_PCS16[0];
        if !profile.has_tag(tag) {
            return None;
        }
    }
    let value = read_pipeline(profile, tag)?;
    let mut lut = duplicate(&value)?;
    if profile.pcs == space::LAB {
        trilinear(&mut lut);
    }
    if profile.true_type(tag) != LUT16 {
        return Some(lut);
    }
    if profile.color_space == space::LAB && !lut.prepend(Some(Stage::lab_v4_to_v2())) {
        return None;
    }
    if profile.pcs == space::LAB && !lut.append(Some(Stage::lab_v2_to_v4())) {
        return None;
    }
    Some(lut)
}

/// `cmsIsMatrixShaper`.
pub(super) fn is_matrix_shaper(profile: &Profile) -> bool {
    match profile.color_space {
        space::GRAY => profile.has_tag(GRAY_TRC),
        space::RGB => COLORANTS
            .iter()
            .chain(&TRCS)
            .all(|&tag| profile.has_tag(tag)),
        _ => false,
    }
}
