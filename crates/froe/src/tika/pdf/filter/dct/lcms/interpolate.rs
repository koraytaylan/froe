//! `cmsintrp.c`: the default interpolators over 16-bit and `float`
//! tables, with C's wrapping `int` arithmetic.

use super::number::{
    MAX_INPUT_DIMENSIONS, MAX_STAGE_CHANNELS, quick_floor, round_fixed_to_int, to_fixed_domain,
};
use super::{out_of_bounds, signal};

/// `CMS_LERP_FLAGS_FLOAT`.
pub(super) const FLOAT: u32 = 0x0001;
/// `CMS_LERP_FLAGS_TRILINEAR`.
pub(super) const TRILINEAR: u32 = 0x0100;

/// The routine `DefaultInterpolatorsFactory` picks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Routine {
    /// `LinLerp1D` / `LinLerp1Dfloat`.
    Linear,
    /// `Eval1Input` / `Eval1InputFloat`.
    OneInput,
    /// `BilinearInterp16` / `BilinearInterpFloat`.
    Bilinear,
    /// `TrilinearInterp16` / `TrilinearInterpFloat`.
    Trilinear,
    /// `TetrahedralInterp16` / `TetrahedralInterpFloat`.
    Tetrahedral,
    /// `Eval4Inputs` .. `Eval15Inputs` and their float twins.
    Recursive,
}

/// `cmsInterpParams` (without the table, which its owner keeps).
#[derive(Clone, Debug)]
pub(super) struct InterpParams {
    /// `dwFlags`.
    pub(super) flags: u32,
    /// `nInputs`.
    pub(super) inputs: usize,
    /// `nOutputs`.
    pub(super) outputs: usize,
    /// `nSamples`.
    pub(super) samples: [u32; MAX_INPUT_DIMENSIONS],
    /// `Domain`.
    pub(super) domain: [u32; MAX_INPUT_DIMENSIONS],
    /// `opta`: the table stride of each input, the last input first.
    pub(super) strides: [u32; MAX_INPUT_DIMENSIONS],
    /// The routine for this shape.
    routine: Routine,
}

/// `DefaultInterpolatorsFactory`.
fn factory(inputs: usize, outputs: usize, flags: u32) -> Option<Routine> {
    if inputs >= 4 && outputs >= MAX_STAGE_CHANNELS {
        return None;
    }
    Some(match inputs {
        1 if outputs == 1 => Routine::Linear,
        1 => Routine::OneInput,
        2 => Routine::Bilinear,
        3 if flags & TRILINEAR != 0 => Routine::Trilinear,
        3 => Routine::Tetrahedral,
        4..=15 => Routine::Recursive,
        _ => return None,
    })
}

impl InterpParams {
    /// `_cmsComputeInterpParamsEx`.
    pub(super) fn new(samples: &[u32], inputs: usize, outputs: usize, flags: u32) -> Option<Self> {
        if inputs > MAX_INPUT_DIMENSIONS {
            signal(
                2,
                &format!("Too many input channels ({inputs} channels, max={MAX_INPUT_DIMENSIONS})"),
            );
            return None;
        }
        let mut params = Self {
            flags,
            inputs,
            outputs,
            samples: [0; MAX_INPUT_DIMENSIONS],
            domain: [0; MAX_INPUT_DIMENSIONS],
            strides: [0; MAX_INPUT_DIMENSIONS],
            routine: Routine::Linear,
        };
        for (index, &count) in samples.iter().enumerate().take(inputs) {
            params.samples[index] = count;
            params.domain[index] = count.wrapping_sub(1);
        }
        params.strides[0] = outputs as u32;
        for index in 1..inputs {
            params.strides[index] = params.strides[index - 1].wrapping_mul(samples[inputs - index]);
        }
        let Some(routine) = factory(inputs, outputs, flags) else {
            signal(
                8,
                &format!("Unsupported interpolation ({inputs}->{outputs} channels)"),
            );
            return None;
        };
        params.routine = routine;
        Some(params)
    }

    /// `_cmsComputeInterpParams`: the same sample count on every input.
    pub(super) fn uniform(samples: u32, inputs: usize, outputs: usize, flags: u32) -> Option<Self> {
        Self::new(&[samples; MAX_INPUT_DIMENSIONS], inputs, outputs, flags)
    }

    /// `_cmsSetInterpolationRoutine` after a change of flags.
    pub(super) fn set_flags(&mut self, flags: u32) {
        self.flags = flags;
        if let Some(routine) = factory(self.inputs, self.outputs, flags) {
            self.routine = routine;
        }
    }

    /// `Interpolation.Lerp16(input, output, params)` over `table`.
    pub(super) fn lerp16(&self, table: &[u16], input: &[u16], output: &mut [u16]) {
        match self.routine {
            Routine::Linear => output[0] = linear16(table, input[0], self.domain[0]),
            Routine::OneInput => one_input16(self, table, input, output),
            Routine::Bilinear => bilinear16(self, table, input, output),
            Routine::Trilinear => trilinear16(self, table, input, output),
            Routine::Tetrahedral => tetrahedral16(
                table,
                input,
                output,
                &self.domain[..3],
                &self.strides,
                self.outputs,
            ),
            Routine::Recursive => {
                recursive16(table, input, output, self.inputs, &self.domain, self);
            }
        }
    }

    /// `Interpolation.LerpFloat(input, output, params)` over `table`.
    pub(super) fn lerp_float(&self, table: &[f32], input: &[f32], output: &mut [f32]) {
        match self.routine {
            Routine::Linear => output[0] = linear_float(table, input[0], self.domain[0]),
            Routine::OneInput => one_input_float(self, table, input, output),
            Routine::Bilinear => bilinear_float(self, table, input, output),
            Routine::Trilinear => trilinear_float(self, table, input, output),
            Routine::Tetrahedral => {
                tetrahedral_float(table, input, output, &self.domain[..3], self);
            }
            Routine::Recursive => {
                recursive_float(table, input, output, self.inputs, &self.domain, self);
            }
        }
    }
}

/// `table[index]`: C reads whatever memory is there when a corrupt
/// profile drives an index out of the table; the port flags it.
fn read<T: Copy + Default>(table: &[T], index: usize) -> T {
    table.get(index).copied().unwrap_or_else(|| {
        out_of_bounds();
        T::default()
    })
}

/// `table + start`, flagged like [`read`] when beyond the table.
fn tail<T>(table: &[T], start: usize) -> &[T] {
    table.get(start..).unwrap_or_else(|| {
        out_of_bounds();
        &[]
    })
}

/// `LinearInterp(a, l, h)` in C's `unsigned` arithmetic.
pub(super) fn linear_interp(rest: i32, low: i32, high: i32) -> u16 {
    let difference = (high.wrapping_sub(low) as u32)
        .wrapping_mul(rest as u32)
        .wrapping_add(0x8000);
    ((difference >> 16).wrapping_add(low as u32)) as u16
}

/// The 16-bit `LERP` macro: `(cmsUInt16Number) (l + ROUND_FIXED_TO_INT((h-l)*a))`.
fn lerp16_macro(rest: i32, low: i32, high: i32) -> i32 {
    i32::from(low.wrapping_add(round_fixed_to_int(
        high.wrapping_sub(low).wrapping_mul(rest),
    )) as u16)
}

/// `fclamp`.
pub(super) fn clamp_unit(value: f32) -> f32 {
    if value < 1.0e-9 || value.is_nan() {
        0.0
    } else if value > 1.0 {
        1.0
    } else {
        value
    }
}

/// `LinLerp1D`.
fn linear16(table: &[u16], value: u16, domain: u32) -> u16 {
    if value == 0xffff || domain == 0 {
        return read(table, domain as usize);
    }
    let fixed = to_fixed_domain(domain.wrapping_mul(u32::from(value)) as i32);
    let cell = (fixed >> 16) as usize;
    let rest = fixed & 0xffff;
    linear_interp(
        rest,
        i32::from(read(table, cell)),
        i32::from(read(table, cell + 1)),
    )
}

/// `LinLerp1Dfloat`.
#[expect(clippy::float_cmp, reason = "LittleCMS compares the floats exactly")]
fn linear_float(table: &[f32], value: f32, domain: u32) -> f32 {
    let value = clamp_unit(value);
    if value == 1.0 || domain == 0 {
        return read(table, domain as usize);
    }
    let scaled = value * domain as f32;
    let low = f64::from(scaled).floor() as usize;
    let high = f64::from(scaled).ceil() as usize;
    let rest = scaled - low as f32;
    read(table, low) + (read(table, high) - read(table, low)) * rest
}

/// `Eval1Input`.
fn one_input16(params: &InterpParams, table: &[u16], input: &[u16], output: &mut [u16]) {
    let stride = params.strides[0];
    if input[0] == 0xffff || params.domain[0] == 0 {
        let start = params.domain[0].wrapping_mul(stride) as usize;
        for (channel, value) in output.iter_mut().enumerate().take(params.outputs) {
            *value = read(table, start + channel);
        }
        return;
    }
    let fixed = to_fixed_domain((u32::from(input[0]).wrapping_mul(params.domain[0])) as i32);
    let cell = fixed >> 16;
    let rest = fixed & 0xffff;
    let low = stride.wrapping_mul(cell as u32) as usize;
    let high = stride.wrapping_mul((cell + 1) as u32) as usize;
    for (channel, value) in output.iter_mut().enumerate().take(params.outputs) {
        *value = linear_interp(
            rest,
            i32::from(read(table, low + channel)),
            i32::from(read(table, high + channel)),
        );
    }
}

/// `Eval1InputFloat`.
#[expect(clippy::float_cmp, reason = "LittleCMS compares the floats exactly")]
fn one_input_float(params: &InterpParams, table: &[f32], input: &[f32], output: &mut [f32]) {
    let value = clamp_unit(input[0]);
    let stride = params.strides[0] as usize;
    if value == 1.0 || params.domain[0] == 0 {
        let start = params.domain[0] as usize * stride;
        for (channel, value) in output.iter_mut().enumerate().take(params.outputs) {
            *value = read(table, start + channel);
        }
        return;
    }
    let scaled = value * params.domain[0] as f32;
    let low = f64::from(scaled).floor() as usize;
    let high = f64::from(scaled).ceil() as usize;
    let rest = scaled - low as f32;
    for (channel, value) in output.iter_mut().enumerate().take(params.outputs) {
        let (y0, y1) = (
            read(table, low * stride + channel),
            read(table, high * stride + channel),
        );
        *value = y0 + (y1 - y0) * rest;
    }
}

/// One input's cell and rest in the 16-bit routines.
fn cell16(value: u16, domain: u32) -> (i32, i32) {
    let fixed = to_fixed_domain(i32::from(value).wrapping_mul(domain as i32));
    (fixed >> 16, fixed & 0xffff)
}

/// One input's cell offsets and rest in the float routines.
fn cell_float(value: f32, domain: u32, stride: u32) -> (usize, usize, f32) {
    let scaled = clamp_unit(value) * domain as f32;
    let cell = quick_floor(f64::from(scaled));
    let rest = scaled - cell as f32;
    let low = (stride as i32).wrapping_mul(cell) as usize;
    let high = if clamp_unit(value) >= 1.0 {
        low
    } else {
        low + stride as usize
    };
    (low, high, rest)
}

/// One input's cell offsets in the 16-bit routines.
fn offsets16(value: u16, cell: i32, stride: u32) -> (usize, usize) {
    let low = (stride as i32).wrapping_mul(cell) as usize;
    let high = if value == 0xffff {
        low
    } else {
        low + stride as usize
    };
    (low, high)
}

/// `BilinearInterp16`.
fn bilinear16(params: &InterpParams, table: &[u16], input: &[u16], output: &mut [u16]) {
    let (x, rx) = cell16(input[0], params.domain[0]);
    let (y, ry) = cell16(input[1], params.domain[1]);
    let (x0, x1) = offsets16(input[0], x, params.strides[1]);
    let (y0, y1) = offsets16(input[1], y, params.strides[0]);
    for (channel, value) in output.iter_mut().enumerate().take(params.outputs) {
        let density = |a: usize, b: usize| i32::from(read(table, a + b + channel));
        let dx0 = lerp16_macro(rx, density(x0, y0), density(x1, y0));
        let dx1 = lerp16_macro(rx, density(x0, y1), density(x1, y1));
        *value = lerp16_macro(ry, dx0, dx1) as u16;
    }
}

/// `BilinearInterpFloat`.
fn bilinear_float(params: &InterpParams, table: &[f32], input: &[f32], output: &mut [f32]) {
    let (x0, x1, fx) = cell_float(input[0], params.domain[0], params.strides[1]);
    let (y0, y1, fy) = cell_float(input[1], params.domain[1], params.strides[0]);
    for (channel, value) in output.iter_mut().enumerate().take(params.outputs) {
        let density = |a: usize, b: usize| read(table, a + b + channel);
        let dx0 = density(x0, y0) + (density(x1, y0) - density(x0, y0)) * fx;
        let dx1 = density(x0, y1) + (density(x1, y1) - density(x0, y1)) * fx;
        *value = dx0 + (dx1 - dx0) * fy;
    }
}

/// `TrilinearInterp16`.
fn trilinear16(params: &InterpParams, table: &[u16], input: &[u16], output: &mut [u16]) {
    let (x, rx) = cell16(input[0], params.domain[0]);
    let (y, ry) = cell16(input[1], params.domain[1]);
    let (z, rz) = cell16(input[2], params.domain[2]);
    let (x0, x1) = offsets16(input[0], x, params.strides[2]);
    let (y0, y1) = offsets16(input[1], y, params.strides[1]);
    let (z0, z1) = offsets16(input[2], z, params.strides[0]);
    for (channel, value) in output.iter_mut().enumerate().take(params.outputs) {
        let density = |a: usize, b: usize, c: usize| i32::from(read(table, a + b + c + channel));
        let dx00 = lerp16_macro(rx, density(x0, y0, z0), density(x1, y0, z0));
        let dx01 = lerp16_macro(rx, density(x0, y0, z1), density(x1, y0, z1));
        let dx10 = lerp16_macro(rx, density(x0, y1, z0), density(x1, y1, z0));
        let dx11 = lerp16_macro(rx, density(x0, y1, z1), density(x1, y1, z1));
        let lower = lerp16_macro(ry, dx00, dx10);
        let upper = lerp16_macro(ry, dx01, dx11);
        *value = lerp16_macro(rz, lower, upper) as u16;
    }
}

/// `TrilinearInterpFloat`.
fn trilinear_float(params: &InterpParams, table: &[f32], input: &[f32], output: &mut [f32]) {
    let (x0, x1, fx) = cell_float(input[0], params.domain[0], params.strides[2]);
    let (y0, y1, fy) = cell_float(input[1], params.domain[1], params.strides[1]);
    let (z0, z1, fz) = cell_float(input[2], params.domain[2], params.strides[0]);
    let lerp = |a: f32, low: f32, high: f32| low + (high - low) * a;
    for (channel, value) in output.iter_mut().enumerate().take(params.outputs) {
        let density = |a: usize, b: usize, c: usize| read(table, a + b + c + channel);
        let dx00 = lerp(fx, density(x0, y0, z0), density(x1, y0, z0));
        let dx01 = lerp(fx, density(x0, y0, z1), density(x1, y0, z1));
        let dx10 = lerp(fx, density(x0, y1, z0), density(x1, y1, z0));
        let dx11 = lerp(fx, density(x0, y1, z1), density(x1, y1, z1));
        let lower = lerp(fy, dx00, dx10);
        let upper = lerp(fy, dx01, dx11);
        *value = lerp(fz, lower, upper);
    }
}

/// The tetrahedron of `(rx, ry, rz)`: for each of `c1`, `c2`, `c3` the two
/// corners whose difference it is, as (x, y, z) offsets with 0 = low.
type Corners = [[(bool, bool, bool); 2]; 3];

/// The six tetrahedra of the generic routines (`TetrahedralInterpFloat`,
/// `Eval4Inputs`), none for a degenerate order.
fn tetrahedron<T: PartialOrd + Copy>(rx: T, ry: T, rz: T) -> Option<Corners> {
    const L: bool = false;
    const H: bool = true;
    Some(if rx >= ry && ry >= rz {
        [
            [(H, L, L), (L, L, L)],
            [(H, H, L), (H, L, L)],
            [(H, H, H), (H, H, L)],
        ]
    } else if rx >= rz && rz >= ry {
        [
            [(H, L, L), (L, L, L)],
            [(H, H, H), (H, L, H)],
            [(H, L, H), (H, L, L)],
        ]
    } else if rz >= rx && rx >= ry {
        [
            [(H, L, H), (L, L, H)],
            [(H, H, H), (H, L, H)],
            [(L, L, H), (L, L, L)],
        ]
    } else if ry >= rx && rx >= rz {
        [
            [(H, H, L), (L, H, L)],
            [(L, H, L), (L, L, L)],
            [(H, H, H), (H, H, L)],
        ]
    } else if ry >= rz && rz >= rx {
        [
            [(H, H, H), (L, H, H)],
            [(L, H, L), (L, L, L)],
            [(L, H, H), (L, H, L)],
        ]
    } else if rz >= ry && ry >= rx {
        [
            [(H, H, H), (L, H, H)],
            [(L, H, H), (L, L, H)],
            [(L, L, H), (L, L, L)],
        ]
    } else {
        return None;
    })
}

/// `TetrahedralInterpFloat` with `domain` = the three domains in use.
fn tetrahedral_float(
    table: &[f32],
    input: &[f32],
    output: &mut [f32],
    domain: &[u32],
    params: &InterpParams,
) {
    let (x0, x1, rx) = cell_float(input[0], domain[0], params.strides[2]);
    let (y0, y1, ry) = cell_float(input[1], domain[1], params.strides[1]);
    let (z0, z1, rz) = cell_float(input[2], domain[2], params.strides[0]);
    let corners = tetrahedron(rx, ry, rz);
    for (channel, value) in output.iter_mut().enumerate().take(params.outputs) {
        let density = |(x, y, z): (bool, bool, bool)| {
            read(
                table,
                if x { x1 } else { x0 }
                    + if y { y1 } else { y0 }
                    + if z { z1 } else { z0 }
                    + channel,
            )
        };
        let c0 = read(table, x0 + y0 + z0 + channel);
        let [c1, c2, c3] = match corners {
            Some(pairs) => pairs.map(|[high, low]| density(high) - density(low)),
            None => [0.0; 3],
        };
        *value = c0 + c1 * rx + c2 * ry + c3 * rz;
    }
}

/// `TetrahedralInterp16` (its own, faster, corner order).
fn tetrahedral16(
    table: &[u16],
    input: &[u16],
    output: &mut [u16],
    domain: &[u32],
    strides: &[u32; MAX_INPUT_DIMENSIONS],
    outputs: usize,
) {
    let (x, rx) = cell16(input[0], domain[0]);
    let (y, ry) = cell16(input[1], domain[1]);
    let (z, rz) = cell16(input[2], domain[2]);
    let base = strides[2]
        .wrapping_mul(x as u32)
        .wrapping_add(strides[1].wrapping_mul(y as u32))
        .wrapping_add(strides[0].wrapping_mul(z as u32)) as usize;
    let step = |value: u16, stride: u32| if value == 0xffff { 0 } else { stride as usize };
    let (sx, sy, sz) = (
        step(input[0], strides[2]),
        step(input[1], strides[1]),
        step(input[2], strides[0]),
    );
    // The offsets of the three corners read as c1, c2, c3, and which
    // differences make the slopes along x, y, z.
    let (o1, o2, o3, order) = if rx >= ry {
        if ry >= rz {
            (sx, sx + sy, sx + sy + sz, 0)
        } else if rz >= rx {
            (sx + sz, sx + sy + sz, sz, 1)
        } else {
            (sx, sx + sy + sz, sx + sz, 2)
        }
    } else if rx >= rz {
        (sx + sy, sy, sx + sy + sz, 3)
    } else if ry >= rz {
        (sx + sy + sz, sy, sy + sz, 4)
    } else {
        (sx + sy + sz, sy + sz, sz, 5)
    };
    for (channel, value) in output.iter_mut().enumerate().take(outputs) {
        let at = base + channel;
        let (v1, v2, v3) = (
            i32::from(read(table, at + o1)),
            i32::from(read(table, at + o2)),
            i32::from(read(table, at + o3)),
        );
        let c0 = i32::from(read(table, at));
        let (c1, c2, c3) = match order {
            0 => (v1 - c0, v2 - v1, v3 - v2),
            1 => (v1 - v3, v2 - v1, v3 - c0),
            2 => (v1 - c0, v2 - v3, v3 - v1),
            3 => (v1 - v2, v2 - c0, v3 - v1),
            4 => (v1 - v3, v2 - c0, v3 - v2),
            _ => (v1 - v2, v2 - v3, v3 - c0),
        };
        let rest = c1
            .wrapping_mul(rx)
            .wrapping_add(c2.wrapping_mul(ry))
            .wrapping_add(c3.wrapping_mul(rz))
            .wrapping_add(0x8001);
        *value = c0.wrapping_add(rest.wrapping_add(rest >> 16) >> 16) as u16;
    }
}

/// One half of `Eval4Inputs`: the tetrahedron at `table`.
fn eval4_half(table: &[u16], cells: [(usize, usize, i32); 3], output: &mut [u16], outputs: usize) {
    let [(x0, x1, rx), (y0, y1, ry), (z0, z1, rz)] = cells;
    let corners = tetrahedron(rx, ry, rz);
    for (channel, value) in output.iter_mut().enumerate().take(outputs) {
        let density = |(x, y, z): (bool, bool, bool)| {
            i32::from(read(
                table,
                if x { x1 } else { x0 }
                    + if y { y1 } else { y0 }
                    + if z { z1 } else { z0 }
                    + channel,
            ))
        };
        let c0 = i32::from(read(table, x0 + y0 + z0 + channel));
        let [c1, c2, c3] = match corners {
            Some(pairs) => pairs.map(|[high, low]| density(high) - density(low)),
            None => [0; 3],
        };
        let rest = c1
            .wrapping_mul(rx)
            .wrapping_add(c2.wrapping_mul(ry))
            .wrapping_add(c3.wrapping_mul(rz));
        *value = c0.wrapping_add(round_fixed_to_int(to_fixed_domain(rest))) as u16;
    }
}

/// `Eval4Inputs` with `domain` = the four domains in use.
fn eval4_16(
    table: &[u16],
    input: &[u16],
    output: &mut [u16],
    domain: &[u32],
    params: &InterpParams,
) {
    let (k, rk) = cell16(input[0], domain[0]);
    let (k0, k1) = offsets16(input[0], k, params.strides[3]);
    let mut cells = [(0, 0, 0); 3];
    for (axis, cell) in cells.iter_mut().enumerate() {
        let (whole, rest) = cell16(input[axis + 1], domain[axis + 1]);
        let (low, high) = offsets16(input[axis + 1], whole, params.strides[2 - axis]);
        *cell = (low, high, rest);
    }
    let mut first = [0u16; MAX_STAGE_CHANNELS];
    let mut second = [0u16; MAX_STAGE_CHANNELS];
    eval4_half(tail(table, k0), cells, &mut first, params.outputs);
    eval4_half(tail(table, k1), cells, &mut second, params.outputs);
    for (channel, value) in output.iter_mut().enumerate().take(params.outputs) {
        *value = linear_interp(rk, i32::from(first[channel]), i32::from(second[channel]));
    }
}

/// `Eval{N}Inputs` for `inputs` >= 4, `domain` starting at this input.
fn recursive16(
    table: &[u16],
    input: &[u16],
    output: &mut [u16],
    inputs: usize,
    domain: &[u32],
    params: &InterpParams,
) {
    if inputs == 4 {
        eval4_16(table, input, output, domain, params);
        return;
    }
    let rest_inputs = inputs - 1;
    let (k, rk) = cell16(input[0], domain[0]);
    let stride = params.strides[rest_inputs];
    let k0 = stride.wrapping_mul(k as u32) as usize;
    let k1 = stride.wrapping_mul((k + i32::from(input[0] != 0xffff)) as u32) as usize;
    let mut first = [0u16; MAX_STAGE_CHANNELS];
    let mut second = [0u16; MAX_STAGE_CHANNELS];
    recursive16(
        tail(table, k0),
        &input[1..],
        &mut first,
        rest_inputs,
        &domain[1..],
        params,
    );
    recursive16(
        tail(table, k1),
        &input[1..],
        &mut second,
        rest_inputs,
        &domain[1..],
        params,
    );
    for (channel, value) in output.iter_mut().enumerate().take(params.outputs) {
        *value = linear_interp(rk, i32::from(first[channel]), i32::from(second[channel]));
    }
}

/// `Eval{N}InputsFloat` for `inputs` >= 4 (`Eval4InputsFloat` recurses
/// into `TetrahedralInterpFloat`).
fn recursive_float(
    table: &[f32],
    input: &[f32],
    output: &mut [f32],
    inputs: usize,
    domain: &[u32],
    params: &InterpParams,
) {
    let rest_inputs = inputs - 1;
    let (k0, k1, rest) = cell_float(input[0], domain[0], params.strides[rest_inputs]);
    let mut first = [0f32; MAX_STAGE_CHANNELS];
    let mut second = [0f32; MAX_STAGE_CHANNELS];
    if inputs == 4 {
        tetrahedral_float(
            tail(table, k0),
            &input[1..],
            &mut first,
            &domain[1..4],
            params,
        );
        tetrahedral_float(
            tail(table, k1),
            &input[1..],
            &mut second,
            &domain[1..4],
            params,
        );
    } else {
        recursive_float(
            tail(table, k0),
            &input[1..],
            &mut first,
            rest_inputs,
            &domain[1..],
            params,
        );
        recursive_float(
            tail(table, k1),
            &input[1..],
            &mut second,
            rest_inputs,
            &domain[1..],
            params,
        );
    }
    for (channel, value) in output.iter_mut().enumerate().take(params.outputs) {
        let (y0, y1) = (first[channel], second[channel]);
        *value = y0 + (y1 - y0) * rest;
    }
}
