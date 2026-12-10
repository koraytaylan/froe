//! The `exp`, `log`, `pow` and `log10` that `LittleCMS` calls, with the
//! results the image's C library (glibc 2.39, Ubuntu 2.39-0ubuntu8.7,
//! `x86_64`) gives. The JDK's `liblcms.so` binds the `GLIBC_2.2.5` wrappers,
//! which only add `errno` handling and return the same values.
//!
//! That library's `exp`, `log` and `pow` are Arm's optimized-routines
//! functions built in the configuration upstream uses on `x86_64`: 128-entry
//! tables, `EXP_POLY_ORDER` 5, `LOG_POLY1_ORDER` 12, `POW_LOG_POLY_ORDER` 8,
//! no `TOINT_INTRINSICS`, and `HAVE_FAST_FMA` exactly when the build defines
//! `__FP_FAST_FMA`. The library picks a build per CPU: the SSE2 and AVX
//! builds round every operation; the FMA (`-mfma -mavx2`) and FMA4 builds
//! define `__FP_FAST_FMA`, which changes the algorithm in `log` and `pow`,
//! and the compiler fuses some multiply-adds. The fused operations here are
//! the ones observed in the image's `libm.so.6` binary (the FMA builds of
//! `exp` at 0x79b60, `log` at 0x79d50 and `pow` at 0x7a1e0; the FMA4 builds
//! fuse the same operations). `log10` is built once, without FMA, and calls
//! the selected `log`.
//!
//! [`with_variant`] evaluates under one of the two; the caller compares.
//!
//! # Provenance and notices
//!
//! `exp`, `log` and `pow` (and the `EXP`, `LOG` and `POW_LOG` tables) are a
//! translation of Arm's optimized-routines (`math/exp.c`, `log.c`, `pow.c`
//! and their `*_data.c` tables; the constants checked against tag `v24.01`):
//! Copyright (c) 1999-2022, Arm Limited.
//! `SPDX-License-Identifier: MIT OR Apache-2.0 WITH LLVM-exception`; the
//! full text is in the repository's `LICENSES/arm-optimized-routines.txt`.
//!
//! `log10` follows `fdlibm`'s `e_log10.c` (with the sign word read as one
//! 64-bit integer, which changes no result), whose notice reads:
//!
//! ```text
//! Copyright (C) 1993 by Sun Microsystems, Inc. All rights reserved.
//!
//! Developed at SunPro, a Sun Microsystems, Inc. business.
//! Permission to use, copy, modify, and distribute this
//! software is freely granted, provided that this notice
//! is preserved.
//! ```

#![expect(
    clippy::many_single_char_names,
    clippy::similar_names,
    reason = "optimized-routines' own names (`x`, `y`, `r`, `k`, `topx`/`topy`), for reading the two side by side"
)]

mod tables;

use std::cell::Cell;

use tables::{EXP, LOG, POW_LOG};

thread_local! {
    /// Whether the fused (FMA) builds are evaluated.
    static FUSED: Cell<bool> = const { Cell::new(true) };
    /// Whether any function here ran since [`with_variant`] began.
    static USED: Cell<bool> = const { Cell::new(false) };
}

/// Runs `body` with the fused builds (`true`) or the rounded ones, and
/// tells whether it called any function here.
pub(in super::super) fn with_variant<T>(fused: bool, body: impl FnOnce() -> T) -> (T, bool) {
    let previous = (FUSED.with(Cell::get), USED.with(Cell::get));
    FUSED.with(|cell| cell.set(fused));
    USED.with(|cell| cell.set(false));
    let value = body();
    let used = USED.with(Cell::get);
    FUSED.with(|cell| cell.set(previous.0));
    USED.with(|cell| cell.set(previous.1 || used));
    (value, used)
}

/// The variant to evaluate, noting the call.
fn fused() -> bool {
    USED.with(|cell| cell.set(true));
    FUSED.with(Cell::get)
}

/// `a * b + c`, fused or with the product rounded.
fn mad(fused: bool, a: f64, b: f64, c: f64) -> f64 {
    if fused { a.mul_add(b, c) } else { a * b + c }
}

fn bits(x: f64) -> u64 {
    x.to_bits()
}

fn double(bits: u64) -> f64 {
    f64::from_bits(bits)
}

fn table(values: &[u64], index: usize) -> f64 {
    double(values[index])
}

/// `top12`.
fn top12(x: f64) -> u32 {
    (bits(x) >> 52) as u32
}

/// 2^769, 2^-767, 2^1009, 2^-1022, 2^27, 2^52 and 2^-54.
const P769: f64 = f64::from_bits(0x7000_0000_0000_0000);
const PM767: f64 = f64::from_bits(0x1000_0000_0000_0000);
const P1009: f64 = f64::from_bits(0x7F00_0000_0000_0000);
const PM1022: f64 = f64::from_bits(0x0010_0000_0000_0000);
const P27: f64 = f64::from_bits(0x41A0_0000_0000_0000);
const P52: f64 = f64::from_bits(0x4330_0000_0000_0000);
const PM54: f64 = f64::from_bits(0x3C90_0000_0000_0000);

/// x86's default NaN, what `0.0 / 0.0` gives.
const DEFAULT_NAN: u64 = 0xFFF8_0000_0000_0000;

/// `__math_invalid`: `(x - x) / (x - x)` on x86.
fn invalid(x: f64) -> f64 {
    if x.is_nan() {
        double(bits(x) | 0x0008_0000_0000_0000)
    } else {
        double(DEFAULT_NAN)
    }
}

/// `__math_oflow`.
fn overflow(negative: bool) -> f64 {
    let value = if negative { -P769 } else { P769 };
    value * P769
}

/// `__math_uflow`.
fn underflow(negative: bool) -> f64 {
    let value = if negative { -PM767 } else { PM767 };
    value * PM767
}

/// `__math_divzero`.
fn divide_by_zero(negative: bool) -> f64 {
    (if negative { -1.0 } else { 1.0 }) / 0.0
}

/// `__exp_data`'s fields.
mod exp_data {
    pub(super) const INV_LN2_N: usize = 0;
    pub(super) const SHIFT: usize = 1;
    pub(super) const NEG_LN2_HI_N: usize = 2;
    pub(super) const NEG_LN2_LO_N: usize = 3;
    pub(super) const C2: usize = 4;
    pub(super) const C3: usize = 5;
    pub(super) const C4: usize = 6;
    pub(super) const C5: usize = 7;
    pub(super) const TAB: usize = 22;
}

/// The reduction and polynomial `exp` and `exp_inline` share: `(tmp,
/// sbits, ki)`, with `xtail` added to `r` for `pow`.
fn exp_reduce(fused: bool, x: f64, xtail: Option<f64>, sign_bias: u64) -> (f64, u64, u64) {
    use exp_data::{C2, C3, C4, C5, INV_LN2_N, NEG_LN2_HI_N, NEG_LN2_LO_N, SHIFT, TAB};
    let shift = table(&EXP, SHIFT);
    let kd = mad(fused, x, table(&EXP, INV_LN2_N), shift);
    let ki = bits(kd);
    let kd = kd - shift;
    let r = if fused {
        kd.mul_add(
            table(&EXP, NEG_LN2_LO_N),
            kd.mul_add(table(&EXP, NEG_LN2_HI_N), x),
        )
    } else {
        x + kd * table(&EXP, NEG_LN2_HI_N) + kd * table(&EXP, NEG_LN2_LO_N)
    };
    let r = xtail.map_or(r, |xtail| r + xtail);
    let index = 2 * (ki % 128) as usize;
    let top = ki.wrapping_add(sign_bias) << 45;
    let tail = table(&EXP, TAB + index);
    let sbits = EXP[TAB + index + 1].wrapping_add(top);
    let r2 = r * r;
    let (c2, c3, c4, c5) = (
        table(&EXP, C2),
        table(&EXP, C3),
        table(&EXP, C4),
        table(&EXP, C5),
    );
    let tmp = if fused {
        let low = r.mul_add(c3, c2).mul_add(r2, tail + r);
        (r2 * r2).mul_add(r.mul_add(c5, c4), low)
    } else {
        tail + r + r2 * (c2 + r * c3) + r2 * r2 * (c4 + r * c5)
    };
    (tmp, sbits, ki)
}

/// `scale + scale * tmp`.
fn scaled(fused: bool, scale: f64, tmp: f64) -> f64 {
    mad(fused, scale, tmp, scale)
}

/// `specialcase` of `exp.c`.
fn exp_special(fused: bool, tmp: f64, sbits: u64, ki: u64) -> f64 {
    if ki & 0x8000_0000 == 0 {
        let scale = double(sbits.wrapping_sub(1009 << 52));
        return P1009 * scaled(fused, scale, tmp);
    }
    let scale = double(sbits.wrapping_add(1022 << 52));
    let product = scale * tmp;
    let mut y = scale + product;
    if y < 1.0 {
        let lo = scale - y + product;
        let hi = 1.0 + y;
        let lo = 1.0 - hi + y + lo;
        y = (hi + lo) - 1.0;
        if y == 0.0 {
            y = 0.0;
        }
    }
    PM1022 * y
}

/// `exp` (`exp.c`).
pub(super) fn exp(x: f64) -> f64 {
    let fused = fused();
    let mut abstop = top12(x) & 0x7ff;
    let tiny = top12(PM54);
    if abstop.wrapping_sub(tiny) >= top12(512.0) - tiny {
        if abstop.wrapping_sub(tiny) >= 0x8000_0000 {
            return 1.0 + x;
        }
        if abstop >= top12(1024.0) {
            if bits(x) == bits(f64::NEG_INFINITY) {
                return 0.0;
            }
            if abstop >= top12(f64::INFINITY) {
                return 1.0 + x;
            }
            return if bits(x) >> 63 != 0 {
                underflow(false)
            } else {
                overflow(false)
            };
        }
        abstop = 0;
    }
    let (tmp, sbits, ki) = exp_reduce(fused, x, None, 0);
    if abstop == 0 {
        return exp_special(fused, tmp, sbits, ki);
    }
    scaled(fused, double(sbits), tmp)
}

/// `__log_data`'s fields.
mod log_data {
    pub(super) const LN2_HI: usize = 0;
    pub(super) const LN2_LO: usize = 1;
    pub(super) const A: usize = 2;
    pub(super) const B: usize = 7;
    pub(super) const TAB: usize = 18;
    pub(super) const TAB2: usize = 274;
}

/// `log` for `x` near 1 (`1 - 0x1p-4 <= x < 1 + 0x1.09p-4`).
fn log_near_one(fused: bool, x: f64) -> f64 {
    let b = |index: usize| table(&LOG, log_data::B + index);
    let r = x - 1.0;
    let r2 = r * r;
    let r3 = r * r2;
    if fused {
        let p1 = r2.mul_add(b(3), r.mul_add(b(2), b(1)));
        let p2 = r2.mul_add(b(6), r.mul_add(b(5), b(4)));
        let p3 = r3.mul_add(b(10), r2.mul_add(b(9), r.mul_add(b(8), b(7))));
        let poly = p3.mul_add(r3, p2).mul_add(r3, p1);
        let rhi = (-P27).mul_add(r, r.mul_add(P27, r));
        let rlo = r - rhi;
        let rhi2 = rhi * rhi;
        let hi = rhi2.mul_add(b(0), r);
        let lo = rhi2.mul_add(b(0), r - hi);
        let lo = (b(0) * rlo).mul_add(rhi + r, lo);
        let y = poly.mul_add(r3, lo);
        return hi + y;
    }
    let mut y = r3
        * (b(1)
            + r * b(2)
            + r2 * b(3)
            + r3 * (b(4) + r * b(5) + r2 * b(6) + r3 * (b(7) + r * b(8) + r2 * b(9) + r3 * b(10))));
    let w = r * P27;
    let rhi = r + w - w;
    let rlo = r - rhi;
    let w = rhi * rhi * b(0);
    let hi = r + w;
    let mut lo = r - hi + w;
    lo += b(0) * rlo * (rhi + r);
    y += lo;
    y += hi;
    y
}

/// `log` (`log.c`).
pub(super) fn log(x: f64) -> f64 {
    use log_data::{A, LN2_HI, LN2_LO, TAB, TAB2};
    let fused = fused();
    let mut ix = bits(x);
    let top = (ix >> 48) as u32;
    let low = bits(0.9375);
    let high = bits(1.064_697_265_625);
    if ix.wrapping_sub(low) < high - low {
        if ix == bits(1.0) {
            return 0.0;
        }
        return log_near_one(fused, x);
    }
    if top.wrapping_sub(0x0010) >= 0x7ff0 - 0x0010 {
        if ix.wrapping_mul(2) == 0 {
            return divide_by_zero(true);
        }
        if ix == bits(f64::INFINITY) {
            return x;
        }
        if top & 0x8000 != 0 || top & 0x7ff0 == 0x7ff0 {
            return invalid(x);
        }
        ix = bits(x * P52).wrapping_sub(52 << 52);
    }
    let tmp = ix.wrapping_sub(0x3fe6_0000_0000_0000);
    let i = ((tmp >> 45) % 128) as usize;
    let k = ((tmp as i64) >> 52) as i32;
    let iz = ix.wrapping_sub(tmp & (0xfff << 52));
    let invc = table(&LOG, TAB + 2 * i);
    let logc = table(&LOG, TAB + 2 * i + 1);
    let z = double(iz);
    let r = if fused {
        z.mul_add(invc, -1.0)
    } else {
        (z - table(&LOG, TAB2 + 2 * i) - table(&LOG, TAB2 + 2 * i + 1)) * invc
    };
    let kd = f64::from(k);
    let a = |index: usize| table(&LOG, A + index);
    let w = mad(fused, kd, table(&LOG, LN2_HI), logc);
    let hi = w + r;
    let lo = mad(fused, kd, table(&LOG, LN2_LO), w - hi + r);
    let r2 = r * r;
    if fused {
        let inner = r.mul_add(a(4), a(3)).mul_add(r2, r.mul_add(a(2), a(1)));
        return (r * r2).mul_add(inner, r2.mul_add(a(0), lo)) + hi;
    }
    lo + r2 * a(0) + r * r2 * (a(1) + r * a(2) + r2 * (a(3) + r * a(4))) + hi
}

/// `__ieee754_log10` (`e_log10.c`, built without FMA) over the selected
/// [`log`].
pub(super) fn log10(x: f64) -> f64 {
    const TWO54: f64 = 1.801_439_850_948_198_4e16;
    let ivln10 = double(0x3FDB_CB7B_1526_E50E);
    let log10_2hi = double(0x3FD3_4413_509F_6000);
    let log10_2lo = double(0x3D59_FEF3_11F1_2B36);
    let mut hx = bits(x) as i64;
    let mut x = x;
    let mut k: i32 = 0;
    if hx < 0x0010_0000_0000_0000 {
        if x == 0.0 {
            return -TWO54 / x.abs();
        }
        if hx < 0 {
            return invalid(x);
        }
        k -= 54;
        x *= TWO54;
        hx = bits(x) as i64;
    }
    if hx >= 0x7ff0_0000_0000_0000 {
        return x + x;
    }
    k = k.wrapping_add((hx >> 52) as i32 - 1023);
    let i = i64::from(((k as u32) & 0x8000_0000) >> 31);
    let hx = (hx & 0x000f_ffff_ffff_ffff) | ((0x3ff - i) << 52);
    let y = f64::from(k.wrapping_add(i as i32));
    let z = y * log10_2lo + ivln10 * log(double(hx as u64));
    z + y * log10_2hi
}

/// `__pow_log_data`'s fields.
mod pow_data {
    pub(super) const LN2_HI: usize = 0;
    pub(super) const LN2_LO: usize = 1;
    pub(super) const A: usize = 2;
    pub(super) const TAB: usize = 9;
}

/// `log_inline` of `pow.c`: `log(x)` as `(hi, tail)`.
fn pow_log(fused: bool, ix: u64) -> (f64, f64) {
    use pow_data::{A, LN2_HI, LN2_LO, TAB};
    let tmp = ix.wrapping_sub(0x3fe6_9555_0000_0000);
    let i = ((tmp >> 45) % 128) as usize;
    let k = ((tmp as i64) >> 52) as i32;
    let iz = ix.wrapping_sub(tmp & (0xfff << 52));
    let z = double(iz);
    let kd = f64::from(k);
    let invc = table(&POW_LOG, TAB + 4 * i);
    let logc = table(&POW_LOG, TAB + 4 * i + 2);
    let logctail = table(&POW_LOG, TAB + 4 * i + 3);
    let a = |index: usize| table(&POW_LOG, A + index);
    let (ln2hi, ln2lo) = (table(&POW_LOG, LN2_HI), table(&POW_LOG, LN2_LO));
    if fused {
        let t1 = kd.mul_add(ln2hi, logc);
        let lo1 = kd.mul_add(ln2lo, logctail);
        let r = z.mul_add(invc, -1.0);
        let ar = r * a(0);
        let t2 = r + t1;
        let lo2 = t1 - t2 + r;
        let ar2 = r * ar;
        let ar3 = r * ar2;
        let lo3 = ar.mul_add(r, -ar2);
        let hi = t2 + ar2;
        let lo4 = t2 - hi + ar2;
        let inner = r.mul_add(a(6), a(5)).mul_add(ar2, r.mul_add(a(4), a(3)));
        let poly = ar2.mul_add(inner, r.mul_add(a(2), a(1)));
        let lo = ar3.mul_add(poly, lo1 + lo2 + lo3 + lo4);
        let y = hi + lo;
        return (y, hi - y + lo);
    }
    let zhi = double(iz.wrapping_add(1 << 31) & (u64::MAX << 32));
    let zlo = z - zhi;
    let rhi = zhi * invc - 1.0;
    let rlo = zlo * invc;
    let r = rhi + rlo;
    let t1 = kd * ln2hi + logc;
    let t2 = t1 + r;
    let lo1 = kd * ln2lo + logctail;
    let lo2 = t1 - t2 + r;
    let ar = a(0) * r;
    let ar2 = r * ar;
    let ar3 = r * ar2;
    let arhi = a(0) * rhi;
    let arhi2 = rhi * arhi;
    let hi = t2 + arhi2;
    let lo3 = rlo * (ar + arhi);
    let lo4 = t2 - hi + arhi2;
    let p = ar3 * (a(1) + r * a(2) + ar2 * (a(3) + r * a(4) + ar2 * (a(5) + r * a(6))));
    let lo = lo1 + lo2 + lo3 + lo4 + p;
    let y = hi + lo;
    (y, hi - y + lo)
}

/// `specialcase` of `pow.c`.
fn pow_special(fused: bool, tmp: f64, sbits: u64, ki: u64) -> f64 {
    if ki & 0x8000_0000 == 0 {
        let scale = double(sbits.wrapping_sub(1009 << 52));
        return P1009 * scaled(fused, scale, tmp);
    }
    let sbits = sbits.wrapping_add(1022 << 52);
    let scale = double(sbits);
    let product = scale * tmp;
    let mut y = scale + product;
    if y.abs() < 1.0 {
        let one = if y < 0.0 { -1.0 } else { 1.0 };
        let lo = scale - y + product;
        let hi = one + y;
        let lo = one - hi + y + lo;
        y = (hi + lo) - one;
        if y == 0.0 {
            y = double(sbits & 0x8000_0000_0000_0000);
        }
    }
    PM1022 * y
}

/// `SIGN_BIAS`.
const SIGN_BIAS: u64 = 0x800 << 7;

/// `exp_inline` of `pow.c`.
fn pow_exp(fused: bool, x: f64, xtail: f64, sign_bias: u64) -> f64 {
    let mut abstop = top12(x) & 0x7ff;
    let tiny = top12(PM54);
    if abstop.wrapping_sub(tiny) >= top12(512.0) - tiny {
        if abstop.wrapping_sub(tiny) >= 0x8000_0000 {
            let one = 1.0 + x;
            return if sign_bias != 0 { -one } else { one };
        }
        if abstop >= top12(1024.0) {
            return if bits(x) >> 63 != 0 {
                underflow(sign_bias != 0)
            } else {
                overflow(sign_bias != 0)
            };
        }
        abstop = 0;
    }
    let (tmp, sbits, ki) = exp_reduce(fused, x, Some(xtail), sign_bias);
    if abstop == 0 {
        return pow_special(fused, tmp, sbits, ki);
    }
    scaled(fused, double(sbits), tmp)
}

/// `checkint`: 0 for a non-integer, 1 for odd, 2 for even.
fn checkint(iy: u64) -> u32 {
    let e = (iy >> 52 & 0x7ff) as i32;
    if e < 0x3ff {
        return 0;
    }
    if e > 0x3ff + 52 {
        return 2;
    }
    let shift = 0x3ff + 52 - e;
    if iy & ((1 << shift) - 1) != 0 {
        return 0;
    }
    if iy & (1 << shift) != 0 {
        return 1;
    }
    2
}

/// `zeroinfnan`.
fn zeroinfnan(i: u64) -> bool {
    i.wrapping_mul(2).wrapping_sub(1) >= bits(f64::INFINITY).wrapping_mul(2) - 1
}

/// `issignaling_inline`.
fn signaling(x: f64) -> bool {
    let ix = bits(x);
    (ix ^ 0x0008_0000_0000_0000).wrapping_mul(2) > 0x7ff8_0000_0000_0000_u64.wrapping_mul(2)
}

/// `pow` (`pow.c`).
pub(super) fn pow(x: f64, y: f64) -> f64 {
    let fused = fused();
    let mut sign_bias = 0;
    let mut ix = bits(x);
    let iy = bits(y);
    let mut topx = top12(x);
    let topy = top12(y);
    if topx.wrapping_sub(0x001) >= 0x7ff - 0x001
        || (topy & 0x7ff).wrapping_sub(0x3be) >= 0x43e - 0x3be
    {
        if zeroinfnan(iy) {
            if iy.wrapping_mul(2) == 0 {
                return if signaling(x) { x + y } else { 1.0 };
            }
            if ix == bits(1.0) {
                return if signaling(y) { x + y } else { 1.0 };
            }
            let infinity = bits(f64::INFINITY).wrapping_mul(2);
            if ix.wrapping_mul(2) > infinity || iy.wrapping_mul(2) > infinity {
                return x + y;
            }
            if ix.wrapping_mul(2) == bits(1.0).wrapping_mul(2) {
                return 1.0;
            }
            if (ix.wrapping_mul(2) < bits(1.0).wrapping_mul(2)) == (iy >> 63 == 0) {
                return 0.0;
            }
            return y * y;
        }
        if zeroinfnan(ix) {
            let mut x2 = x * x;
            let mut negative = false;
            if ix >> 63 != 0 && checkint(iy) == 1 {
                x2 = -x2;
                negative = true;
            }
            if ix.wrapping_mul(2) == 0 && iy >> 63 != 0 {
                return divide_by_zero(negative);
            }
            return if iy >> 63 != 0 { 1.0 / x2 } else { x2 };
        }
        if ix >> 63 != 0 {
            let yint = checkint(iy);
            if yint == 0 {
                return invalid(x);
            }
            if yint == 1 {
                sign_bias = SIGN_BIAS;
            }
            ix &= 0x7fff_ffff_ffff_ffff;
            topx &= 0x7ff;
        }
        if (topy & 0x7ff).wrapping_sub(0x3be) >= 0x43e - 0x3be {
            if ix == bits(1.0) {
                return 1.0;
            }
            if topy & 0x7ff < 0x3be {
                return if ix > bits(1.0) { 1.0 + y } else { 1.0 - y };
            }
            return if (ix > bits(1.0)) == (topy < 0x800) {
                overflow(false)
            } else {
                underflow(false)
            };
        }
        if topx == 0 {
            ix = bits(x * P52) & 0x7fff_ffff_ffff_ffff;
            ix = ix.wrapping_sub(52 << 52);
        }
    }
    let (hi, lo) = pow_log(fused, ix);
    let (ehi, elo) = if fused {
        let ehi = y * hi;
        (ehi, y.mul_add(lo, y.mul_add(hi, -ehi)))
    } else {
        let yhi = double(iy & (u64::MAX << 27));
        let ylo = y - yhi;
        let lhi = double(bits(hi) & (u64::MAX << 27));
        let llo = hi - lhi + lo;
        (yhi * lhi, ylo * lhi + y * llo)
    };
    pow_exp(fused, ehi, elo, sign_bias)
}

#[cfg(test)]
mod tests;
