//! `java.awt.geom.AffineTransform` as the fonts use it for a width:
//! `getFontMatrix().createAffineTransform()`, `scale(1000, 1000)`, then
//! `transform(new Point2D.Float(width, 0), …)`. The JDK picks the
//! arithmetic by the transform's state (which terms are present), so the
//! port follows the state rather than one general formula: the terms it
//! leaves out can change a zero's sign or a NaN.

/// `APPLY_TRANSLATE`.
const TRANSLATE: u8 = 1;
/// `APPLY_SCALE`.
const SCALE: u8 = 2;
/// `APPLY_SHEAR`.
const SHEAR: u8 = 4;

/// An `AffineTransform`'s fields.
#[derive(Clone, Copy, Debug)]
struct Transform {
    /// `m00`.
    m00: f64,
    /// `m10`.
    m10: f64,
    /// `m01`.
    m01: f64,
    /// `m11`.
    m11: f64,
    /// `m02`.
    m02: f64,
    /// `m12`.
    m12: f64,
    /// `state`.
    state: u8,
}

/// `left == right` on two `double`s, as Java compares them.
#[expect(clippy::float_cmp, reason = "Java compares the doubles exactly")]
fn equals(left: f64, right: f64) -> bool {
    left == right
}

/// `x == 0.0` in Java (false for NaN, true for -0).
fn is_zero(value: f64) -> bool {
    equals(value, 0.0)
}

/// `x == 1.0` in Java.
fn is_one(value: f64) -> bool {
    equals(value, 1.0)
}

impl Transform {
    /// `new AffineTransform(m00, m10, m01, m11, m02, m12)`, which runs
    /// `updateState`.
    fn new(matrix: &[f32; 6]) -> Self {
        let mut transform = Self {
            m00: f64::from(matrix[0]),
            m10: f64::from(matrix[1]),
            m01: f64::from(matrix[2]),
            m11: f64::from(matrix[3]),
            m02: f64::from(matrix[4]),
            m12: f64::from(matrix[5]),
            state: 0,
        };
        let translate = if is_zero(transform.m02) && is_zero(transform.m12) {
            0
        } else {
            TRANSLATE
        };
        transform.state = if is_zero(transform.m01) && is_zero(transform.m10) {
            if is_one(transform.m00) && is_one(transform.m11) {
                translate
            } else {
                SCALE | translate
            }
        } else if is_zero(transform.m00) && is_zero(transform.m11) {
            SHEAR | translate
        } else {
            SHEAR | SCALE | translate
        };
        transform
    }

    /// `scale(factor, factor)`.
    fn scale(&mut self, factor: f64) {
        if self.state & SHEAR != 0 {
            if self.state & SCALE != 0 {
                self.m00 *= factor;
                self.m11 *= factor;
            }
            self.m01 *= factor;
            self.m10 *= factor;
            if is_zero(self.m01) && is_zero(self.m10) {
                self.state &= TRANSLATE;
                if !(is_one(self.m00) && is_one(self.m11)) {
                    self.state |= SCALE;
                }
            }
        } else if self.state & SCALE != 0 {
            self.m00 *= factor;
            self.m11 *= factor;
            if is_one(self.m00) && is_one(self.m11) {
                self.state &= TRANSLATE;
            }
        } else {
            self.m00 = factor;
            self.m11 = factor;
            if !is_one(factor) {
                self.state |= SCALE;
            }
        }
    }

    /// The x of `transform(new Point2D.Float(x, 0))`.
    fn transform_x(&self, x: f64) -> f64 {
        let y = 0.0;
        match self.state {
            7 => x * self.m00 + y * self.m01 + self.m02,
            6 => x * self.m00 + y * self.m01,
            5 => y * self.m01 + self.m02,
            4 => y * self.m01,
            3 => x * self.m00 + self.m02,
            2 => x * self.m00,
            1 => x + self.m02,
            _ => x,
        }
    }
}

/// A width in glyph units through `fontMatrixTransform` (the font matrix
/// scaled by 1000): `(float) p.getX()`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "Point2D.Float.setLocation narrows the double the same way"
)]
pub(crate) fn transformed_width(width: f32, matrix: &[f32; 6]) -> f32 {
    let mut transform = Transform::new(matrix);
    transform.scale(1000.0);
    transform.transform_x(f64::from(width)) as f32
}

#[cfg(test)]
mod tests {
    use super::transformed_width;

    #[test]
    fn states_pick_the_terms() {
        assert_eq!(
            transformed_width(500.0, &[0.001, 0.0, 0.0, 0.001, 0.0, 0.0]).to_bits(),
            ((500.0_f64 * (f64::from(0.001_f32) * 1000.0)) as f32).to_bits()
        );
        let bits = |matrix: [f32; 6]| transformed_width(2.0, &matrix).to_bits();
        assert_eq!(bits([1.0, 0.0, 0.0, 1.0, 5.0, 0.0]), 2005.0_f32.to_bits());
        assert_eq!(bits([0.0, 1.0, 1.0, 0.0, 0.0, 0.0]), 0.0_f32.to_bits());
        assert_eq!(bits([0.002, 0.0, 0.5, 0.001, 0.0, 0.0]), 4.0_f32.to_bits());
        assert!(transformed_width(2.0, &[f32::NAN, 0.0, 0.0, 0.001, 0.0, 0.0]).is_nan());
    }
}
