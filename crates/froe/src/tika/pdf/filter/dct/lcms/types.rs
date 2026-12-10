//! `cmstypes.c`: the readers of the tag types the transforms read, and
//! whether a cooked tag can be written back (`DecideType` and the
//! writers' refusals).

use super::curve::{ToneCurve, parameter_count};
use super::number::{MAX_CHANNELS, MAX_INPUT_DIMENSIONS, from_8_to_16, from_u8_fixed8};
use super::pcs::{is_identity, unflatten};
use super::pipeline::{CLUT, CURVES, Data, MATRIX, Pipeline, Stage, can_allocate, prepare_table};
use super::profile::{Io, Value};
use super::{signal, signature_text};

/// `cmsSigXYZType`.
const XYZ: u32 = 0x5859_5A20;
/// `cmsCorbisBrokenXYZtype`.
const CORBIS_XYZ: u32 = 0x17A5_05B8;
/// `cmsSigCurveType`.
pub(super) const CURVE: u32 = 0x6375_7276;
/// `cmsSigParametricCurveType`.
const PARAMETRIC: u32 = 0x7061_7261;
/// `cmsMonacoBrokenCurveType`.
const MONACO_CURVE: u32 = 0x9478_EE00;
/// `cmsSigS15Fixed16ArrayType`.
const FIXED_ARRAY: u32 = 0x7366_3332;
/// `cmsSigLut8Type`.
const LUT8: u32 = 0x6D66_7431;
/// `cmsSigLut16Type`.
pub(super) const LUT16: u32 = 0x6D66_7432;
/// `cmsSigLutAtoBType`.
const LUT_A_TO_B: u32 = 0x6D41_4220;
/// `cmsSigLutBtoAType`.
const LUT_B_TO_A: u32 = 0x6D42_4120;
/// `cmsSigMultiProcessElementType`.
const MULTI_PROCESS: u32 = 0x6D70_6574;
/// `cmsSigColorantTableType`.
const COLORANT_TABLE: u32 = 0x636C_7274;
/// `cmsSigColorantOrderType`.
const COLORANT_ORDER: u32 = 0x636C_726F;

/// The type handler's `ReadPtr` for `base`: the value and its item count.
pub(super) fn read(io: &mut Io<'_>, base: u32, size: u32) -> Option<(Value, u32)> {
    match base {
        XYZ | CORBIS_XYZ => Some((Value::Xyz(io.xyz()?), 1)),
        CURVE | MONACO_CURVE => Some((Value::Curve(read_curve(io)?), 1)),
        PARAMETRIC => Some((Value::Curve(read_parametric(io)?), 1)),
        FIXED_ARRAY => {
            let count = size / 4;
            if !can_allocate(count, 8) {
                return None;
            }
            for _ in 0..count {
                io.s15()?;
            }
            Some((Value::Array, count))
        }
        LUT8 => Some((Value::Pipeline(read_lut8(io)?), 1)),
        LUT16 => Some((Value::Pipeline(read_lut16(io)?), 1)),
        LUT_A_TO_B => Some((Value::Pipeline(read_lut_a_to_b(io)?), 1)),
        LUT_B_TO_A => Some((Value::Pipeline(read_lut_b_to_a(io)?), 1)),
        MULTI_PROCESS => Some((Value::Pipeline(super::mpe::read(io)?), 1)),
        COLORANT_TABLE => {
            read_colorants(io)?;
            Some((Value::Colorants, 1))
        }
        COLORANT_ORDER => {
            let count = io.u32()?;
            if count > MAX_CHANNELS as u32 {
                return None;
            }
            io.read(1, count)?;
            Some((Value::Colorants, 1))
        }
        _ => None,
    }
}

/// `Type_Curve_Read`.
pub(super) fn read_curve(io: &mut Io<'_>) -> Option<ToneCurve> {
    match io.u32()? {
        0 => ToneCurve::parametric(1, &[1.0]),
        1 => {
            let gamma = from_u8_fixed8(io.u16()?);
            ToneCurve::parametric(1, &[gamma])
        }
        count if count > 0x7fff => None,
        count => {
            let mut curve = ToneCurve::zeroed(count as usize)?;
            curve.table = io.u16_array(count)?;
            Some(curve)
        }
    }
}

/// `Type_ParametricCurve_Read`.
pub(super) fn read_parametric(io: &mut Io<'_>) -> Option<ToneCurve> {
    let kind = io.u16()?;
    io.u16()?;
    if kind > 4 {
        signal(8, &format!("Unknown parametric curve type '{kind}'"));
        return None;
    }
    let count = parameter_count(i32::from(kind) + 1)?;
    let mut params = [0.0; 10];
    for param in params.iter_mut().take(count) {
        *param = io.s15()?;
    }
    ToneCurve::parametric(i32::from(kind) + 1, &params)
}

/// `uipow(n, a, b)`: `a^b · n`, `None` on overflow.
fn uipow(n: u32, a: u32, b: u32) -> Option<u32> {
    if a == 0 || n == 0 {
        return Some(0);
    }
    let mut value: u32 = 1;
    for _ in 0..b {
        value = value.wrapping_mul(a);
        if value > u32::MAX / a {
            return None;
        }
    }
    let result = value.wrapping_mul(n);
    (value == result / n).then_some(result)
}

/// The nine `s15Fixed16` of a `lut8`/`lut16` matrix.
fn read_matrix9(io: &mut Io<'_>) -> Option<[f64; 9]> {
    let mut matrix = [0.0; 9];
    for value in &mut matrix {
        *value = io.s15()?;
    }
    Some(matrix)
}

/// `Read8bitTables`.
fn read_8bit_tables(io: &mut Io<'_>, lut: &mut Pipeline, channels: u8) -> Option<()> {
    if channels == 0 || usize::from(channels) > MAX_CHANNELS {
        return None;
    }
    let mut curves = Vec::new();
    for _ in 0..channels {
        let bytes = io.read(256, 1)?;
        let table: Vec<u16> = bytes.iter().map(|&byte| from_8_to_16(byte)).collect();
        curves.push(ToneCurve::tabulated(&table)?);
    }
    lut.append(Stage::curves(&curves)).then_some(())
}

/// `Read16bitTables`.
fn read_16bit_tables(
    io: &mut Io<'_>,
    lut: &mut Pipeline,
    channels: u8,
    entries: u16,
) -> Option<()> {
    if entries == 0 {
        return Some(());
    }
    if entries < 2 || usize::from(channels) > MAX_CHANNELS {
        return None;
    }
    let mut curves = Vec::new();
    for _ in 0..channels {
        let mut curve = ToneCurve::zeroed(usize::from(entries))?;
        curve.table = io.u16_array(u32::from(entries))?;
        curves.push(curve);
    }
    lut.append(Stage::curves(&curves)).then_some(())
}

/// The CLUT stage of a `lut8`/`lut16` over its table.
fn lut_clut(points: u8, inputs: u8, outputs: u8, table: Vec<u16>) -> Option<Stage> {
    let grid = [u32::from(points); MAX_INPUT_DIMENSIONS];
    let (_, params) = prepare_table(&grid, usize::from(inputs), usize::from(outputs), false)?;
    Some(Stage::table16(params, table))
}

/// `Type_LUT8_Read`.
fn read_lut8(io: &mut Io<'_>) -> Option<Pipeline> {
    let (inputs, outputs, points) = (io.u8()?, io.u8()?, io.u8()?);
    if points == 1 {
        return None;
    }
    io.u8()?;
    if inputs == 0
        || usize::from(inputs) > MAX_CHANNELS
        || outputs == 0
        || usize::from(outputs) > MAX_CHANNELS
    {
        return None;
    }
    let mut lut = Pipeline::new(usize::from(inputs), usize::from(outputs))?;
    let matrix = read_matrix9(io)?;
    if inputs == 3
        && !is_identity(&unflatten(&matrix))
        && !lut.prepend(Stage::matrix(3, 3, &matrix, None))
    {
        return None;
    }
    read_8bit_tables(io, &mut lut, inputs)?;
    let size = uipow(u32::from(outputs), u32::from(points), u32::from(inputs))?;
    if size > 0 {
        if !can_allocate(size, 2) || !can_allocate(size, 1) {
            return None;
        }
        let bytes = io.read(size, 1)?;
        let table: Vec<u16> = bytes.iter().map(|&byte| from_8_to_16(byte)).collect();
        if !lut.append(lut_clut(points, inputs, outputs, table)) {
            return None;
        }
    }
    read_8bit_tables(io, &mut lut, outputs)?;
    Some(lut)
}

/// `Type_LUT16_Read`.
fn read_lut16(io: &mut Io<'_>) -> Option<Pipeline> {
    let (inputs, outputs, points) = (io.u8()?, io.u8()?, io.u8()?);
    io.u8()?;
    if inputs == 0
        || usize::from(inputs) > MAX_CHANNELS
        || outputs == 0
        || usize::from(outputs) > MAX_CHANNELS
    {
        return None;
    }
    let mut lut = Pipeline::new(usize::from(inputs), usize::from(outputs))?;
    let matrix = read_matrix9(io)?;
    if inputs == 3
        && !is_identity(&unflatten(&matrix))
        && !lut.append(Stage::matrix(3, 3, &matrix, None))
    {
        return None;
    }
    let (input_entries, output_entries) = (io.u16()?, io.u16()?);
    if input_entries > 0x7fff || output_entries > 0x7fff || points == 1 {
        return None;
    }
    read_16bit_tables(io, &mut lut, inputs, input_entries)?;
    let size = uipow(u32::from(outputs), u32::from(points), u32::from(inputs))?;
    if size > 0 {
        if !can_allocate(size, 2) {
            return None;
        }
        let table = io.u16_array(size)?;
        if !lut.append(lut_clut(points, inputs, outputs, table)) {
            return None;
        }
    }
    read_16bit_tables(io, &mut lut, outputs, output_entries)?;
    Some(lut)
}

/// `ReadMatrix`: 3×3 and an offset.
fn read_offset_matrix(io: &mut Io<'_>, offset: u32) -> Option<Stage> {
    if !io.seek(offset) {
        return None;
    }
    let mut values = [0.0; 12];
    for value in &mut values {
        *value = io.s15()?;
    }
    Stage::matrix(3, 3, &values[..9], Some(&values[9..]))
}

/// `ReadCLUT`.
fn read_clut(io: &mut Io<'_>, offset: u32, inputs: u8, outputs: u8) -> Option<Stage> {
    if !io.seek(offset) {
        return None;
    }
    let points = io.read(16, 1)?;
    if points.contains(&1) {
        return None;
    }
    let grid: Vec<u32> = points.iter().map(|&point| u32::from(point)).collect();
    let precision = io.u8()?;
    io.u8()?;
    io.u8()?;
    io.u8()?;
    let (entries, params) = prepare_table(&grid, usize::from(inputs), usize::from(outputs), false)?;
    let table = match precision {
        1 => {
            if io.remaining() < entries {
                io.exhaust(1);
                return None;
            }
            io.read(entries, 1)?
                .iter()
                .map(|&byte| from_8_to_16(byte))
                .collect()
        }
        2 => io.u16_array(entries)?,
        _ => {
            signal(8, &format!("Unknown precision of '{precision}'"));
            return None;
        }
    };
    Some(Stage::table16(params, table))
}

/// `ReadEmbeddedCurve`.
fn read_embedded_curve(io: &mut Io<'_>) -> Option<ToneCurve> {
    match io.type_base() {
        CURVE => read_curve(io),
        PARAMETRIC => read_parametric(io),
        base => {
            signal(8, &format!("Unknown curve type '{}'", signature_text(base)));
            None
        }
    }
}

/// `ReadSetOfCurves`.
fn read_curve_set(io: &mut Io<'_>, offset: u32, count: u8) -> Option<Stage> {
    if usize::from(count) > MAX_CHANNELS || !io.seek(offset) {
        return None;
    }
    let mut curves = Vec::new();
    for _ in 0..count {
        curves.push(read_embedded_curve(io)?);
        if !io.alignment() {
            return None;
        }
    }
    Stage::curves(&curves)
}

/// The header of an `mAB `/`mBA `: the base offset, the channels, and
/// the offsets of B, matrix, M, CLUT and A.
fn read_lut_header(io: &mut Io<'_>, check_early: bool) -> Option<(u32, u8, u8, [u32; 5])> {
    let base = io.tell().wrapping_sub(8);
    let (inputs, outputs) = (io.u8()?, io.u8()?);
    let bad = |channels: u8| channels == 0 || usize::from(channels) >= MAX_CHANNELS;
    if check_early && (bad(inputs) || bad(outputs)) {
        return None;
    }
    io.u16()?;
    let mut offsets = [0u32; 5];
    for offset in &mut offsets {
        *offset = io.u32()?;
    }
    if bad(inputs) || bad(outputs) {
        return None;
    }
    Some((base, inputs, outputs, offsets))
}

/// `Type_LUTA2B_Read`: A, CLUT, M, matrix, B.
fn read_lut_a_to_b(io: &mut Io<'_>) -> Option<Pipeline> {
    let (base, inputs, outputs, [b, matrix, m, clut, a]) = read_lut_header(io, false)?;
    let mut lut = Pipeline::new(usize::from(inputs), usize::from(outputs))?;
    let at = |offset: u32| base.wrapping_add(offset);
    if a != 0 && !lut.append(read_curve_set(io, at(a), inputs)) {
        return None;
    }
    if clut != 0 && !lut.append(read_clut(io, at(clut), inputs, outputs)) {
        return None;
    }
    if m != 0 && !lut.append(read_curve_set(io, at(m), outputs)) {
        return None;
    }
    if matrix != 0 && !lut.append(read_offset_matrix(io, at(matrix))) {
        return None;
    }
    if b != 0 && !lut.append(read_curve_set(io, at(b), outputs)) {
        return None;
    }
    Some(lut)
}

/// `Type_LUTB2A_Read`: B, matrix, M, CLUT, A.
fn read_lut_b_to_a(io: &mut Io<'_>) -> Option<Pipeline> {
    let (base, inputs, outputs, [b, matrix, m, clut, a]) = read_lut_header(io, true)?;
    let mut lut = Pipeline::new(usize::from(inputs), usize::from(outputs))?;
    let at = |offset: u32| base.wrapping_add(offset);
    if b != 0 && !lut.append(read_curve_set(io, at(b), inputs)) {
        return None;
    }
    if matrix != 0 && !lut.append(read_offset_matrix(io, at(matrix))) {
        return None;
    }
    if m != 0 && !lut.append(read_curve_set(io, at(m), inputs)) {
        return None;
    }
    if clut != 0 && !lut.append(read_clut(io, at(clut), inputs, outputs)) {
        return None;
    }
    if a != 0 && !lut.append(read_curve_set(io, at(a), outputs)) {
        return None;
    }
    Some(lut)
}

/// `Type_ColorantTable_Read`: what can fail of it.
fn read_colorants(io: &mut Io<'_>) -> Option<()> {
    let count = io.u32()?;
    if count > MAX_CHANNELS as u32 {
        signal(2, &format!("Too many colorants '{}'", count as i32));
        return None;
    }
    for _ in 0..count {
        io.read(32, 1)?;
        io.u16_array(3)?;
    }
    Some(())
}

/// A curve set as a type, a matrix or a CLUT stage's type, or something
/// else.
fn kinds(lut: &Pipeline) -> Vec<u32> {
    lut.stages.iter().map(|stage| stage.kind).collect()
}

/// `DecideType` of the tags this port cooks; `None` takes the first
/// supported type.
pub(super) fn decide(tag: u32, version: f64, value: &Value) -> Option<u32> {
    const A2B: [u32; 3] = [0x4132_4230, 0x4132_4231, 0x4132_4232];
    const B2A: [u32; 3] = [0x4232_4130, 0x4232_4131, 0x4232_4132];
    const CURVE_TAGS: [u32; 4] = [0x7254_5243, 0x6754_5243, 0x6254_5243, 0x6B54_5243];
    match value {
        Value::Pipeline(_) if A2B.contains(&tag) => {
            Some(if version < 4.0 { LUT16 } else { LUT_A_TO_B })
        }
        Value::Pipeline(_) if B2A.contains(&tag) => {
            Some(if version < 4.0 { LUT16 } else { LUT_B_TO_A })
        }
        Value::Curve(curve) if CURVE_TAGS.contains(&tag) => Some(
            if version < 4.0
                || curve.segments.len() != 1
                || !(0..=5).contains(&curve.segments[0].kind)
            {
                CURVE
            } else {
                PARAMETRIC
            },
        ),
        _ => None,
    }
}

/// Whether the writer for `kind` takes the cooked value, signalling what
/// the writer signals when it does not.
pub(super) fn writable(kind: u32, value: &Value) -> bool {
    match (kind, value) {
        (PARAMETRIC, Value::Curve(curve)) => writable_parametric(curve),
        (LUT16, Value::Pipeline(lut)) => writable_lut16(lut),
        (LUT_A_TO_B, Value::Pipeline(lut)) => writable_a_to_b(lut),
        (LUT_B_TO_A, Value::Pipeline(lut)) => writable_b_to_a(lut),
        (MULTI_PROCESS, Value::Pipeline(lut)) => {
            !lut.stages.is_empty()
                && lut.stages.iter().all(|stage| match &stage.data {
                    Data::TableFloat(..) => stage.inputs <= MAX_INPUT_DIMENSIONS,
                    Data::Table16(..) => false,
                    _ => matches!(stage.kind, CURVES | MATRIX),
                })
        }
        _ => true,
    }
}

/// `Type_ParametricCurve_Write`'s refusals.
fn writable_parametric(curve: &ToneCurve) -> bool {
    let kind = curve.segments[0].kind;
    if curve.segments.len() > 1 || kind < 1 {
        signal(
            8,
            "Multisegment or Inverted parametric curves cannot be written",
        );
        return false;
    }
    if kind > 5 {
        signal(8, "Unsupported parametric curve");
        return false;
    }
    true
}

/// `Type_LUT16_Write`'s refusals.
fn writable_lut16(lut: &Pipeline) -> bool {
    let mut stages = lut.stages.iter().peekable();
    if let Some(stage) = stages.next_if(|stage| stage.kind == MATRIX)
        && (stage.inputs != 3 || stage.outputs != 3)
    {
        return false;
    }
    stages.next_if(|stage| stage.kind == CURVES);
    let clut = stages.next_if(|stage| stage.kind == CLUT);
    stages.next_if(|stage| stage.kind == CURVES);
    if stages.next().is_some() {
        signal(8, "LUT is not suitable to be saved as LUT16");
        return false;
    }
    let points = match clut.map(|stage| &stage.data) {
        Some(Data::Table16(_, params) | Data::TableFloat(_, params)) => {
            let points = params.samples[0];
            if (1..lut.inputs)
                .any(|index| params.samples.get(index).copied().unwrap_or(0) != points)
            {
                signal(
                    8,
                    "LUT with different samples per dimension not suitable to be saved as LUT16",
                );
                return false;
            }
            points
        }
        _ => 0,
    };
    uipow(lut.outputs as u32, points, lut.inputs as u32).is_some()
}

/// `WriteSetOfCurves(.., cmsSigParametricCurveType, ..)`'s refusals.
fn writable_curve_set(stage: &Stage) -> bool {
    stage.tone_curves().iter().all(|curve| {
        let tabulated = curve.segments.is_empty()
            || (curve.segments.len() == 3 && curve.segments[1].kind == 0)
            || curve.segments[0].kind < 0;
        tabulated || writable_parametric(curve)
    })
}

/// `WriteCLUT`'s refusal of a `float` table.
fn writable_clut(stage: &Stage) -> bool {
    if matches!(stage.data, Data::TableFloat(..)) {
        signal(
            13,
            "Cannot save floating point data, CLUT are 8 or 16 bit only",
        );
        return false;
    }
    true
}

/// `Type_LUTA2B_Write`'s refusals: B, M-matrix-B, A-CLUT-B or
/// A-CLUT-M-matrix-B.
fn writable_a_to_b(lut: &Pipeline) -> bool {
    let shape = kinds(lut);
    let fits = lut.stages.is_empty()
        || [
            &[CURVES][..],
            &[CURVES, MATRIX, CURVES],
            &[CURVES, CLUT, CURVES],
            &[CURVES, CLUT, CURVES, MATRIX, CURVES],
        ]
        .contains(&shape.as_slice());
    if !fits {
        signal(13, "LUT is not suitable to be saved as LutAToB");
        return false;
    }
    write_stages(lut)
}

/// `Type_LUTB2A_Write`'s refusals: B, B-matrix-M, B-CLUT-A or
/// B-matrix-M-CLUT-A.
fn writable_b_to_a(lut: &Pipeline) -> bool {
    let shape = kinds(lut);
    let fits = [
        &[CURVES][..],
        &[CURVES, MATRIX, CURVES],
        &[CURVES, CLUT, CURVES],
        &[CURVES, MATRIX, CURVES, CLUT, CURVES],
    ]
    .contains(&shape.as_slice());
    if !fits {
        signal(13, "LUT is not suitable to be saved as LutBToA");
        return false;
    }
    write_stages(lut)
}

/// What the `mAB `/`mBA ` writers refuse of the stages they write: a
/// curve `para` cannot hold, a `float` CLUT. (Neither occurs in the
/// pipelines the `lut8`, `lut16`, `mAB ` and `mBA ` readers build.)
fn write_stages(lut: &Pipeline) -> bool {
    lut.stages.iter().all(|stage| match stage.kind {
        CURVES => writable_curve_set(stage),
        CLUT => writable_clut(stage),
        _ => true,
    })
}
