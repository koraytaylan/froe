//! The `multiProcessElementType` (`mpet`) reader of `cmstypes.c`: curve
//! sets of segmented curves, matrices and `float` CLUTs.

use super::curve::{MINUS_INF, PLUS_INF, Segment, ToneCurve};
use super::number::MAX_CHANNELS;
use super::pipeline::{Pipeline, Stage, can_allocate, prepare_table};
use super::profile::Io;
use super::{signal, signature_text};

/// `cmsSigBAcsElemType`.
const B_ACS: u32 = 0x6241_4353;
/// `cmsSigEAcsElemType`.
const E_ACS: u32 = 0x6541_4353;
/// `cmsSigCurveSetElemType`.
const CURVE_SET: u32 = 0x6376_7374;
/// `cmsSigMatrixElemType`.
const MATRIX: u32 = 0x6D61_7466;
/// `cmsSigCLutElemType`.
const CLUT: u32 = 0x636C_7574;
/// `cmsSigSegmentedCurve`.
const SEGMENTED_CURVE: u32 = 0x6375_7266;
/// `cmsSigFormulaCurveSeg`.
const FORMULA_SEGMENT: u32 = 0x7061_7266;
/// `cmsSigSampledCurveSeg`.
const SAMPLED_SEGMENT: u32 = 0x7361_6D66;

/// `ReadPositionTable`: the elements' offsets (from `base`), each handed
/// to `element` after a seek.
fn read_position_table(
    io: &mut Io<'_>,
    count: u32,
    base: u32,
    mut element: impl FnMut(&mut Io<'_>) -> bool,
) -> bool {
    if io.remaining() / 8 < count || !can_allocate(count, 4) {
        return false;
    }
    let mut offsets = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let (Some(offset), Some(_)) = (io.u32(), io.u32()) else {
            return false;
        };
        offsets.push(offset.wrapping_add(base));
    }
    offsets
        .into_iter()
        .all(|offset| io.seek(offset) && element(io))
}

/// `Type_MPE_Read`.
pub(super) fn read(io: &mut Io<'_>) -> Option<Pipeline> {
    let base = io.tell().wrapping_sub(8);
    let (inputs, outputs) = (io.u16()?, io.u16()?);
    let bad = |channels: u16| channels == 0 || usize::from(channels) >= MAX_CHANNELS;
    if bad(inputs) || bad(outputs) {
        return None;
    }
    let mut lut = Pipeline::new(usize::from(inputs), usize::from(outputs))?;
    let count = io.u32()?;
    if !read_position_table(io, count, base, |io| read_element(io, &mut lut)) {
        return None;
    }
    (usize::from(inputs) == lut.inputs && usize::from(outputs) == lut.outputs).then_some(lut)
}

/// `ReadMPEElem`.
fn read_element(io: &mut Io<'_>, lut: &mut Pipeline) -> bool {
    let (Some(signature), Some(_)) = (io.u32(), io.u32()) else {
        return false;
    };
    let stage = match signature {
        B_ACS | E_ACS => return true,
        CURVE_SET => read_curve_set(io),
        MATRIX => read_matrix(io),
        CLUT => read_clut(io),
        _ => {
            signal(
                8,
                &format!("Unknown MPE type '{}' found.", signature_text(signature)),
            );
            return false;
        }
    };
    lut.append(stage)
}

/// `Type_MPEcurve_Read`.
fn read_curve_set(io: &mut Io<'_>) -> Option<Stage> {
    let base = io.tell().wrapping_sub(8);
    let (inputs, outputs) = (io.u16()?, io.u16()?);
    if inputs != outputs || inputs == 0 {
        return None;
    }
    let mut curves = Vec::new();
    if !read_position_table(io, u32::from(inputs), base, |io| {
        read_segmented_curve(io)
            .map(|curve| curves.push(curve))
            .is_some()
    }) {
        return None;
    }
    Stage::curves(&curves)
}

/// `ReadSegmentedCurve`.
fn read_segmented_curve(io: &mut Io<'_>) -> Option<ToneCurve> {
    if io.u32()? != SEGMENTED_CURVE {
        return None;
    }
    io.u32()?;
    let count = io.u16()?;
    io.u16()?;
    if count < 1 {
        return None;
    }
    let mut segments = Vec::with_capacity(usize::from(count));
    let mut previous = MINUS_INF;
    for _ in 0..count - 1 {
        let x1 = io.float32()?;
        segments.push(Segment {
            x0: previous,
            x1,
            kind: 0,
            params: [0.0; 10],
            sampled: Vec::new(),
        });
        previous = x1;
    }
    segments.push(Segment {
        x0: previous,
        x1: PLUS_INF,
        kind: 0,
        params: [0.0; 10],
        sampled: Vec::new(),
    });
    for segment in &mut segments {
        read_segment(io, segment)?;
    }
    let mut curve = ToneCurve::segmented(&segments)?;
    for index in 0..curve.segments.len() {
        if curve.segments[index].kind == 0 {
            let first = curve.eval_float(curve.segments[index].x0);
            curve.segments[index].sampled[0] = first;
        }
    }
    Some(curve)
}

/// One segment's element of `ReadSegmentedCurve`.
fn read_segment(io: &mut Io<'_>, segment: &mut Segment) -> Option<()> {
    let signature = io.u32()?;
    io.u32()?;
    match signature {
        FORMULA_SEGMENT => {
            let kind = io.u16()?;
            io.u16()?;
            segment.kind = i32::from(kind) + 6;
            let count = [4, 5, 5].get(usize::from(kind))?;
            for param in segment.params.iter_mut().take(*count) {
                *param = f64::from(io.float32()?);
            }
        }
        SAMPLED_SEGMENT => {
            let count = io.u32()?.wrapping_add(1);
            if !can_allocate(count, 4) {
                return None;
            }
            segment.sampled.push(0.0);
            for _ in 1..count {
                segment.sampled.push(io.float32()?);
            }
        }
        _ => {
            signal(
                8,
                &format!(
                    "Unknown curve element type '{}' found.",
                    signature_text(signature)
                ),
            );
            return None;
        }
    }
    Some(())
}

/// `Type_MPEmatrix_Read`.
fn read_matrix(io: &mut Io<'_>) -> Option<Stage> {
    let (inputs, outputs) = (io.u16()?, io.u16()?);
    if usize::from(inputs) >= MAX_CHANNELS || usize::from(outputs) >= MAX_CHANNELS {
        return None;
    }
    let count = u32::from(inputs) * u32::from(outputs);
    if !can_allocate(count, 8) || !can_allocate(u32::from(outputs), 8) {
        return None;
    }
    let mut values = Vec::with_capacity(count as usize);
    for _ in 0..count {
        values.push(f64::from(io.float32()?));
    }
    let mut offsets = Vec::with_capacity(usize::from(outputs));
    for _ in 0..outputs {
        offsets.push(f64::from(io.float32()?));
    }
    Stage::matrix(
        usize::from(outputs),
        usize::from(inputs),
        &values,
        Some(&offsets),
    )
}

/// `Type_MPEclut_Read`.
fn read_clut(io: &mut Io<'_>) -> Option<Stage> {
    let (inputs, outputs) = (io.u16()?, io.u16()?);
    let bad = |channels: u16| channels == 0 || usize::from(channels) >= MAX_CHANNELS;
    if bad(inputs) || bad(outputs) {
        return None;
    }
    let dimensions = io.read(16, 1)?;
    if dimensions[..usize::from(inputs)].contains(&1) {
        return None;
    }
    let grid: Vec<u32> = dimensions.iter().map(|&points| u32::from(points)).collect();
    let (entries, params) = prepare_table(&grid, usize::from(inputs), usize::from(outputs), true)?;
    let mut table = Vec::new();
    for _ in 0..entries {
        table.push(io.float32()?);
    }
    Some(Stage::table_float(params, table))
}
