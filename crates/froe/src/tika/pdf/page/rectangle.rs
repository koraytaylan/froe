//! `PDRectangle`, and Java's `Math.min`/`Math.max` for `float`.

use crate::tika::pdf::cos::{Object, Objects, PdfResult};

/// `PDRectangle`: lower-left and upper-right corners, each a `COSFloat`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Rectangle {
    /// `getLowerLeftX`.
    pub(crate) lower_left_x: f32,
    /// `getLowerLeftY`.
    pub(crate) lower_left_y: f32,
    /// `getUpperRightX`.
    pub(crate) upper_right_x: f32,
    /// `getUpperRightY`.
    pub(crate) upper_right_y: f32,
}

impl Rectangle {
    /// `PDRectangle.LETTER`: 8.5 by 11 inches, 72 points each.
    pub(crate) const LETTER: Self = Self {
        lower_left_x: 0.0,
        lower_left_y: 0.0,
        upper_right_x: 612.0,
        upper_right_y: 792.0,
    };

    /// `new PDRectangle(COSArray)`: `toFloatArray` (each element resolved,
    /// a non-number read as 0) padded to four with zeros, each value
    /// clamped to ±`Integer.MAX_VALUE`, then normalised with `Math.min`
    /// and `Math.max`.
    pub(crate) fn from_array(array: &[Object], objects: &Objects) -> PdfResult<Self> {
        let mut values = [0.0_f32; 4];
        for (index, element) in array.iter().enumerate() {
            let value = objects.resolve(element)?.as_f32().unwrap_or(0.0);
            if index < 4 {
                values[index] = value;
            }
        }
        // `Math.abs(value) > Integer.MAX_VALUE` compares as floats.
        #[expect(
            clippy::cast_precision_loss,
            reason = "Java widens Integer.MAX_VALUE to float here"
        )]
        let limit = i32::MAX as f32;
        for value in &mut values {
            if value.abs() > limit {
                *value = if *value > 0.0 { limit } else { -limit };
            }
        }
        Ok(Self {
            lower_left_x: java_min(values[0], values[2]),
            lower_left_y: java_min(values[1], values[3]),
            upper_right_x: java_max(values[0], values[2]),
            upper_right_y: java_max(values[1], values[3]),
        })
    }

    /// `getWidth`.
    pub(crate) fn width(&self) -> f32 {
        self.upper_right_x - self.lower_left_x
    }

    /// `getHeight`.
    pub(crate) fn height(&self) -> f32 {
        self.upper_right_y - self.lower_left_y
    }

    /// `contains(x, y)`: inclusive on every edge.
    pub(crate) fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.lower_left_x
            && x <= self.upper_right_x
            && y >= self.lower_left_y
            && y <= self.upper_right_y
    }
}

/// Java's `Math.min(float, float)`: `NaN` wins, and `-0.0` is below `0.0`.
pub(crate) fn java_min(first: f32, second: f32) -> f32 {
    if first.is_nan() {
        first
    } else if first == 0.0 && second == 0.0 && second.is_sign_negative() {
        second
    } else if first <= second {
        first
    } else {
        second
    }
}

/// Java's `Math.max(float, float)`: `NaN` wins, and `0.0` is above `-0.0`.
pub(crate) fn java_max(first: f32, second: f32) -> f32 {
    if first.is_nan() {
        first
    } else if first == 0.0 && second == 0.0 && first.is_sign_negative() {
        second
    } else if first >= second {
        first
    } else {
        second
    }
}
