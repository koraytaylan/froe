//! Java's numeric conversions and comparisons, where the port must do
//! exactly what the JVM does.

/// `(float) intValue`: rounds to the nearest `float`.
#[expect(
    clippy::cast_precision_loss,
    reason = "Java's (float) int rounds the same way"
)]
pub(crate) fn int_to_float(value: i32) -> f32 {
    value as f32
}

/// `a == b` on two `float`s (false for NaN, true for 0 and -0).
#[expect(clippy::float_cmp, reason = "Java compares the floats exactly")]
pub(crate) fn float_equals(left: f32, right: f32) -> bool {
    left == right
}

/// `Float.compare(a, b) == 0`: bitwise equality after NaN canonicalisation
/// (so 0 and -0 differ, NaN equals NaN).
pub(crate) fn float_compare_equals(left: f32, right: f32) -> bool {
    if left.is_nan() || right.is_nan() {
        return left.is_nan() && right.is_nan();
    }
    left.to_bits() == right.to_bits()
}

/// `Math.min(float, float)`: NaN if either is, -0 below 0.
pub(crate) fn float_min(left: f32, right: f32) -> f32 {
    if left.is_nan() {
        return left;
    }
    if right.is_nan() {
        return right;
    }
    if float_equals(left, 0.0) && float_equals(right, 0.0) {
        return if left.is_sign_negative() { left } else { right };
    }
    if left <= right { left } else { right }
}

/// `Math.max(float, float)`: NaN if either is, 0 above -0.
pub(crate) fn float_max(left: f32, right: f32) -> f32 {
    if left.is_nan() {
        return left;
    }
    if right.is_nan() {
        return right;
    }
    if float_equals(left, 0.0) && float_equals(right, 0.0) {
        return if left.is_sign_negative() { right } else { left };
    }
    if left >= right { left } else { right }
}
