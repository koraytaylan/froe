//! `cmsmtrx.c` and the parts of `cmspcs.c` the transforms use: 3×3
//! matrices in `double`, `XYZ` ⇄ `Lab` against D50, and the device end
//! points.

use super::number::{D50, MATRIX_DET_TOLERANCE, space};

/// `cmsVEC3`.
pub(super) type Vector = [f64; 3];
/// `cmsMAT3`: rows of columns.
pub(super) type Matrix = [[f64; 3]; 3];

/// `_cmsMAT3identity`.
pub(super) const IDENTITY: Matrix = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// `_cmsMAT3isIdentity`: every entry within 1/65535 of the identity's.
pub(super) fn is_identity(matrix: &Matrix) -> bool {
    (0..3).all(|row| {
        (0..3).all(|column| (IDENTITY[row][column] - matrix[row][column]).abs() < 1.0 / 65535.0)
    })
}

/// `_cmsMAT3per(r, a, b)`: `a · b`.
pub(super) fn multiply(a: &Matrix, b: &Matrix) -> Matrix {
    let mut result = [[0.0; 3]; 3];
    for (row, out) in result.iter_mut().enumerate() {
        for (column, value) in out.iter_mut().enumerate() {
            *value = a[row][0] * b[0][column] + a[row][1] * b[1][column] + a[row][2] * b[2][column];
        }
    }
    result
}

/// `_cmsMAT3inverse`: none for a determinant under
/// [`MATRIX_DET_TOLERANCE`].
pub(super) fn inverse(a: &Matrix) -> Option<Matrix> {
    let c0 = a[1][1] * a[2][2] - a[1][2] * a[2][1];
    let c1 = -a[1][0] * a[2][2] + a[1][2] * a[2][0];
    let c2 = a[1][0] * a[2][1] - a[1][1] * a[2][0];
    let determinant = a[0][0] * c0 + a[0][1] * c1 + a[0][2] * c2;
    if determinant.abs() < MATRIX_DET_TOLERANCE {
        return None;
    }
    Some([
        [
            c0 / determinant,
            (a[0][2] * a[2][1] - a[0][1] * a[2][2]) / determinant,
            (a[0][1] * a[1][2] - a[0][2] * a[1][1]) / determinant,
        ],
        [
            c1 / determinant,
            (a[0][0] * a[2][2] - a[0][2] * a[2][0]) / determinant,
            (a[0][2] * a[1][0] - a[0][0] * a[1][2]) / determinant,
        ],
        [
            c2 / determinant,
            (a[0][1] * a[2][0] - a[0][0] * a[2][1]) / determinant,
            (a[0][0] * a[1][1] - a[0][1] * a[1][0]) / determinant,
        ],
    ])
}

/// The matrix as the nine `double`s C lays it out in.
pub(super) fn flatten(matrix: &Matrix) -> [f64; 9] {
    let mut values = [0.0; 9];
    for (index, value) in values.iter_mut().enumerate() {
        *value = matrix[index / 3][index % 3];
    }
    values
}

/// The first nine `double`s as a matrix.
pub(super) fn unflatten(values: &[f64]) -> Matrix {
    let mut matrix = [[0.0; 3]; 3];
    for (index, value) in values.iter().take(9).enumerate() {
        matrix[index / 3][index % 3] = *value;
    }
    matrix
}

/// `f` of `cmsXYZ2Lab`.
fn lab_f(t: f64) -> f64 {
    let limit = (24.0 / 116.0) * (24.0 / 116.0) * (24.0 / 116.0);
    if t <= limit {
        (841.0 / 108.0) * t + (16.0 / 116.0)
    } else {
        super::libm::pow(t, 1.0 / 3.0)
    }
}

/// `f_1` of `cmsLab2XYZ`.
fn lab_f_inverse(t: f64) -> f64 {
    let limit = 24.0 / 116.0;
    if t <= limit {
        return (108.0 / 841.0) * (t - (16.0 / 116.0));
    }
    t * t * t
}

/// `cmsXYZ2Lab(NULL, ..)`.
pub(super) fn xyz_to_lab(xyz: &Vector) -> Vector {
    let fx = lab_f(xyz[0] / D50[0]);
    let fy = lab_f(xyz[1] / D50[1]);
    let fz = lab_f(xyz[2] / D50[2]);
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// `cmsLab2XYZ(NULL, ..)`.
pub(super) fn lab_to_xyz(lab: &Vector) -> Vector {
    let y = (lab[0] + 16.0) / 116.0;
    let x = y + 0.002 * lab[1];
    let z = y - 0.005 * lab[2];
    [
        lab_f_inverse(x) * D50[0],
        lab_f_inverse(y) * D50[1],
        lab_f_inverse(z) * D50[2],
    ]
}

/// `_cmsEndPointsBySpace`: the black and the channel count.
pub(super) fn black_point_by_space(signature: u32) -> Option<(&'static [u16], usize)> {
    const CMY: u32 = 0x434D_5920;
    match signature {
        space::GRAY => Some((&[0], 1)),
        space::RGB => Some((&[0, 0, 0], 3)),
        space::LAB => Some((&[0, 0x8080, 0x8080], 3)),
        space::CMYK => Some((&[0xffff; 4], 4)),
        CMY => Some((&[0xffff; 3], 3)),
        _ => None,
    }
}
