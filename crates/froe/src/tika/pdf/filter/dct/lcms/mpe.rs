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
/// Maximum total bytes allocated across all elements and curves in an MPE tag.
const MAX_MPE_BYTES: usize = 64 * 1024 * 1024;
/// Maximum elements in an MPE tag.
const MAX_MPE_ELEMENTS: u32 = 1_024;

/// Aggregate allocation budget for a single MPE tag read.
struct MpeBudget {
    remaining_bytes: usize,
}

impl MpeBudget {
    fn new() -> Self {
        Self {
            remaining_bytes: MAX_MPE_BYTES,
        }
    }

    fn charge(&mut self, bytes: usize) -> Option<()> {
        self.remaining_bytes = self.remaining_bytes.checked_sub(bytes)?;
        Some(())
    }
}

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
    if count > MAX_MPE_ELEMENTS {
        return None;
    }
    let mut budget = MpeBudget::new();
    if !read_position_table(io, count, base, |io| {
        read_element(io, &mut lut, &mut budget)
    }) {
        return None;
    }
    (usize::from(inputs) == lut.inputs && usize::from(outputs) == lut.outputs).then_some(lut)
}

/// `ReadMPEElem`.
fn read_element(io: &mut Io<'_>, lut: &mut Pipeline, budget: &mut MpeBudget) -> bool {
    let (Some(signature), Some(_)) = (io.u32(), io.u32()) else {
        return false;
    };
    let stage = match signature {
        B_ACS | E_ACS => return true,
        CURVE_SET => read_curve_set(io, budget),
        MATRIX => read_matrix(io, budget),
        CLUT => read_clut(io, budget),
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
fn read_curve_set(io: &mut Io<'_>, budget: &mut MpeBudget) -> Option<Stage> {
    let base = io.tell().wrapping_sub(8);
    let (inputs, outputs) = (io.u16()?, io.u16()?);
    if inputs != outputs || inputs == 0 || usize::from(inputs) > MAX_CHANNELS {
        return None;
    }
    let mut curves = Vec::new();
    if !read_position_table(io, u32::from(inputs), base, |io| {
        read_segmented_curve(io, budget)
            .map(|curve| curves.push(curve))
            .is_some()
    }) {
        return None;
    }
    Stage::curves(&curves)
}

/// `ReadSegmentedCurve`.
fn read_segmented_curve(io: &mut Io<'_>, budget: &mut MpeBudget) -> Option<ToneCurve> {
    if io.u32()? != SEGMENTED_CURVE {
        return None;
    }
    io.u32()?;
    let count = io.u16()?;
    io.u16()?;
    if count < 1 {
        return None;
    }
    // Account for both the parsed curve and `Stage::curves` duplicating it.
    let seg_bytes = usize::from(count).checked_mul(std::mem::size_of::<Segment>() * 2)?;
    budget.charge(seg_bytes)?;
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
        read_segment(io, segment, budget)?;
    }
    let mut curve = ToneCurve::segmented(&segments)?;
    budget.charge(curve.table.len().checked_mul(4)?)?;
    for index in 0..curve.segments.len() {
        if curve.segments[index].kind == 0 {
            let first = curve.eval_float(curve.segments[index].x0);
            curve.segments[index].sampled[0] = first;
        }
    }
    Some(curve)
}

/// One segment's element of `ReadSegmentedCurve`.
fn read_segment(io: &mut Io<'_>, segment: &mut Segment, budget: &mut MpeBudget) -> Option<()> {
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
            // Account for both the segment buffer and `Stage::curves` duplicating it.
            budget.charge((count as usize).checked_mul(8)?)?;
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
fn read_matrix(io: &mut Io<'_>, budget: &mut MpeBudget) -> Option<Stage> {
    let (inputs, outputs) = (io.u16()?, io.u16()?);
    if usize::from(inputs) >= MAX_CHANNELS || usize::from(outputs) >= MAX_CHANNELS {
        return None;
    }
    let count = u32::from(inputs) * u32::from(outputs);
    if !can_allocate(count, 8) || !can_allocate(u32::from(outputs), 8) {
        return None;
    }
    budget.charge((count as usize).checked_mul(8)?)?;
    budget.charge(usize::from(outputs).checked_mul(8)?)?;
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
fn read_clut(io: &mut Io<'_>, budget: &mut MpeBudget) -> Option<Stage> {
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
    budget.charge((entries as usize).checked_mul(4)?)?;
    let mut table = Vec::new();
    for _ in 0..entries {
        table.push(io.float32()?);
    }
    Some(Stage::table_float(params, table))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_u16(buf: &mut Vec<u8>, value: u16) {
        buf.extend_from_slice(&value.to_be_bytes());
    }

    fn push_u32(buf: &mut Vec<u8>, value: u32) {
        buf.extend_from_slice(&value.to_be_bytes());
    }

    #[test]
    fn curve_set_rejects_65535_channels_before_position_table() {
        let mut data = Vec::new();
        // 8-byte MPE tag header
        push_u32(&mut data, 0x6D70_6574); // 'mpet'
        push_u32(&mut data, 0);
        // MPE inputs=3, outputs=3, element count=1
        push_u16(&mut data, 3);
        push_u16(&mut data, 3);
        push_u32(&mut data, 1);
        let curve_set_offset = 24_u32;
        push_u32(&mut data, curve_set_offset);
        push_u32(&mut data, 16);
        // CurveSet element at offset 24 with 65535 channels
        push_u32(&mut data, CURVE_SET);
        push_u32(&mut data, 0);
        push_u16(&mut data, 65535);
        push_u16(&mut data, 65535);
        // Pad enough bytes that `remaining() / 8 >= 65535` if unchecked
        data.resize(data.len() + 65535 * 8, 0);

        let mut io = Io::new(&data);
        io.seek(8);
        assert!(read(&mut io).is_none());
    }

    #[test]
    fn aliased_mpe_elements_hit_aggregate_budget() {
        let mut data = Vec::new();
        // 8-byte MPE tag header
        push_u32(&mut data, 0x6D70_6574);
        push_u32(&mut data, 0);
        // MPE inputs=3, outputs=3, element count=1024 (all aliased to one CurveSet)
        let elem_count = 1_024_u32;
        push_u16(&mut data, 3);
        push_u16(&mut data, 3);
        push_u32(&mut data, elem_count);
        let curve_set_offset = 16 + elem_count * 8;
        for _ in 0..elem_count {
            push_u32(&mut data, curve_set_offset);
            push_u32(&mut data, 16);
        }
        // CurveSet element: 3 inputs, 3 outputs, all aliased to one SegmentedCurve
        push_u32(&mut data, CURVE_SET);
        push_u32(&mut data, 0);
        push_u16(&mut data, 3);
        push_u16(&mut data, 3);
        let curve_rel_offset = 12 + 3 * 8;
        for _ in 0..3 {
            push_u32(&mut data, curve_rel_offset);
            push_u32(&mut data, 16);
        }
        // SegmentedCurve with 1 SampledSegment of 50_000 floats (~200 KB)
        push_u32(&mut data, SEGMENTED_CURVE);
        push_u32(&mut data, 0);
        push_u16(&mut data, 1);
        push_u16(&mut data, 0);
        push_u32(&mut data, SAMPLED_SEGMENT);
        push_u32(&mut data, 0);
        let sample_count = 50_000_u32;
        push_u32(&mut data, sample_count);
        for _ in 0..sample_count {
            push_u32(&mut data, 0.5_f32.to_bits());
        }

        let mut io = Io::new(&data);
        io.seek(8);
        assert!(read(&mut io).is_none());
    }
}
