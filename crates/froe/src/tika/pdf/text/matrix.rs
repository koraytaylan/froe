//! `org.apache.pdfbox.util.Matrix`: a 3×3 `float` matrix with Java's
//! `float` arithmetic, which Rust's `f32` reproduces (no fused operations).

use crate::tika::pdf::cos::{Object, Objects, PdfError, PdfResult};

/// The largest finite `float`, `Matrix.MAX_FLOAT_VALUE`.
const MAX_FLOAT_VALUE: f32 = 3.402_823_5e38;

/// `Matrix`: `single[9]`, row-major, `[a b 0; c d 0; e f 1]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Matrix {
    /// The nine elements.
    single: [f32; 9],
}

impl Matrix {
    /// `new Matrix()`: the identity.
    pub(crate) const IDENTITY: Self = Self {
        single: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
    };

    /// `new Matrix(a, b, c, d, e, f)`.
    pub(crate) fn new(
        scale_x: f32,
        shear_y: f32,
        shear_x: f32,
        scale_y: f32,
        translate_x: f32,
        translate_y: f32,
    ) -> Self {
        Self {
            single: [
                scale_x,
                shear_y,
                0.0,
                shear_x,
                scale_y,
                0.0,
                translate_x,
                translate_y,
                1.0,
            ],
        }
    }

    /// A matrix from `[a b c d e f]` (a font matrix).
    pub(crate) fn from_values(values: [f32; 6]) -> Self {
        Self::new(
            values[0], values[1], values[2], values[3], values[4], values[5],
        )
    }

    /// `Matrix.getTranslateInstance(x, y)`.
    pub(crate) fn translation(x: f32, y: f32) -> Self {
        Self::new(1.0, 0.0, 0.0, 1.0, x, y)
    }

    /// `Matrix.createMatrix(base)`: an array of at least six numbers (each
    /// resolved), else the identity.
    pub(crate) fn from_object(base: Option<&Object>, objects: &Objects) -> PdfResult<Self> {
        let Some(Object::Array(array)) = base else {
            return Ok(Self::IDENTITY);
        };
        if array.len() < 6 {
            return Ok(Self::IDENTITY);
        }
        let mut values = [0.0_f32; 6];
        for (index, value) in values.iter_mut().enumerate() {
            match objects.resolve(&array[index])?.as_f32() {
                Some(number) => *value = number,
                None => return Ok(Self::IDENTITY),
            }
        }
        Ok(Self::from_values(values))
    }

    /// `multiply(other)`: `this × other`, refusing non-finite results with
    /// `IllegalArgumentException`.
    pub(crate) fn multiply(&self, other: &Self) -> PdfResult<Self> {
        let a = &self.single;
        let b = &other.single;
        let c = [
            a[0] * b[0] + a[1] * b[3] + a[2] * b[6],
            a[0] * b[1] + a[1] * b[4] + a[2] * b[7],
            a[0] * b[2] + a[1] * b[5] + a[2] * b[8],
            a[3] * b[0] + a[4] * b[3] + a[5] * b[6],
            a[3] * b[1] + a[4] * b[4] + a[5] * b[7],
            a[3] * b[2] + a[4] * b[5] + a[5] * b[8],
            a[6] * b[0] + a[7] * b[3] + a[8] * b[6],
            a[6] * b[1] + a[7] * b[4] + a[8] * b[7],
            a[6] * b[2] + a[7] * b[5] + a[8] * b[8],
        ];
        // `Math.abs(f) <= MAX_FLOAT_VALUE` is false for NaN and infinities.
        if c.iter()
            .any(|value| value.is_nan() || value.abs() > MAX_FLOAT_VALUE)
        {
            return Err(PdfError::Runtime(
                "java.lang.IllegalArgumentException: Multiplying two matrices produces illegal values"
                    .into(),
            ));
        }
        Ok(Self { single: c })
    }

    /// `concatenate(matrix)`: `this = matrix × this`, unchanged when the
    /// product is refused.
    pub(crate) fn concatenate(&mut self, matrix: &Self) -> PdfResult<()> {
        *self = matrix.multiply(self)?;
        Ok(())
    }

    /// `translate(tx, ty)`.
    pub(crate) fn translate(&mut self, x: f32, y: f32) -> PdfResult<()> {
        self.concatenate(&Self::translation(x, y))
    }

    /// `getScalingFactorX`: `sqrt(a² + b²)` in `double` when `b != 0`.
    pub(crate) fn scaling_factor_x(&self) -> f32 {
        if self.single[1] == 0.0 {
            self.single[0]
        } else {
            hypotenuse(self.single[0], self.single[1])
        }
    }

    /// `getScalingFactorY`: `sqrt(c² + d²)` in `double` when `c != 0`.
    pub(crate) fn scaling_factor_y(&self) -> f32 {
        if self.single[3] == 0.0 {
            self.single[4]
        } else {
            hypotenuse(self.single[3], self.single[4])
        }
    }

    /// `getScaleX`.
    pub(crate) fn scale_x(&self) -> f32 {
        self.single[0]
    }

    /// `getShearY`.
    pub(crate) fn shear_y(&self) -> f32 {
        self.single[1]
    }

    /// `getShearX`.
    pub(crate) fn shear_x(&self) -> f32 {
        self.single[3]
    }

    /// `getScaleY`.
    pub(crate) fn scale_y(&self) -> f32 {
        self.single[4]
    }

    /// `getTranslateX`.
    pub(crate) fn translate_x(&self) -> f32 {
        self.single[6]
    }

    /// `getTranslateY`.
    pub(crate) fn translate_y(&self) -> f32 {
        self.single[7]
    }

    /// `transformPoint(x, y)`.
    pub(crate) fn transform_point(&self, x: f32, y: f32) -> (f32, f32) {
        let s = &self.single;
        (x * s[0] + y * s[3] + s[6], x * s[1] + y * s[4] + s[7])
    }
}

/// `(float) Math.sqrt(Math.pow(x, 2) + Math.pow(y, 2))`: the squares are
/// exact in `double`.
fn hypotenuse(x: f32, y: f32) -> f32 {
    let x = f64::from(x);
    let y = f64::from(y);
    (x * x + y * y).sqrt() as f32
}
