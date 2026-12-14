//! The two pieces of `java.awt.geom` the font code reproduces: a glyph
//! width mapped through the font matrix (`AffineTransform`), and the
//! segment bookkeeping of a `GeneralPath` that `seac` appends to.
//!
//! Spec: `docs/clean-room/spec-java-awt-geom.md`. Public references: the
//! Java SE 21 Javadoc of `AffineTransform` (matrix layout, `scale`,
//! `transform`, `getType`), `Path2D`/`GeneralPath` (`moveTo`, `closePath`,
//! `append`, `getCurrentPoint`) and `Point2D.Float`; JLS §15.17.2, §15.18.2
//! and §5.1.3; IEEE 754-2019. Probe corpus:
//! `tests/fixtures/clean-room/wp16-awt-geom/`.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use crate::tika::Undecidable;
use crate::tika::pdf::cos::{PdfError, PdfResult};

/// Cap on `GeneralPath` segments before refusing an exponential `seac` DAG.
const MAX_SHAPE_SEGMENTS: usize = 1 << 27;

/// `PDType1Font`/`PDType1CFont.getWidthFromFont`'s last step: the x of
/// the point `(width, 0)` through the font matrix scaled by 1000, narrowed
/// to `float`.
///
/// The transform drops the terms its matrix entries make exactly zero or
/// one (spec §2.1), which shows for signed zeros, NaN and infinities: a
/// matrix with no shear multiplies the width by the scale and never adds
/// the `y·c` term; a matrix with shear but zero scale ignores the width; the
/// translation is added only when one of `e`, `f` is non-zero. (A matrix
/// that is, or that scales to, exactly the identity maps `w` to `w`, which
/// `w · 1` equals bit for bit, so it needs no branch of its own.)
pub(crate) fn transformed_width(width: f32, matrix: &[f32; 6]) -> f32 {
    // PDF's a, b, c, d, e, f are Java's m00, m10, m01, m11, m02, m12.
    let [scale_x, shear_y, shear_x, scale_y, translate_x, translate_y] = matrix.map(f64::from);
    let x = f64::from(width);
    let y = 0.0_f64;
    let scaled = if shear_y == 0.0 && shear_x == 0.0 {
        x * (scale_x * 1000.0)
    } else if scale_x == 0.0 && scale_y == 0.0 {
        y * (shear_x * 1000.0)
    } else {
        x * (scale_x * 1000.0) + y * (shear_x * 1000.0)
    };
    let mapped = if translate_x == 0.0 && translate_y == 0.0 {
        scaled
    } else {
        scaled + translate_x
    };
    #[expect(
        clippy::cast_possible_truncation,
        reason = "Java's (float) narrowing rounds to nearest even, as Rust's does"
    )]
    let narrowed = mapped as f32;
    narrowed
}

/// The kind of a path segment, as far as appending tells them apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// A `moveTo`.
    Move,
    /// A `lineTo` or `curveTo`.
    Draw,
    /// A `closePath`.
    Close,
}

/// A `GeneralPath` reduced to what the text path reads from it: how many
/// segments its iterator yields and the kind of the last one (spec §2.2).
/// Coordinates are never needed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Shape {
    /// The iterator's segment count.
    segments: usize,
    /// The last segment's kind; `None` for an empty path.
    last: Option<Kind>,
}

impl Shape {
    fn push(&mut self, kind: Kind) {
        self.segments += 1;
        self.last = Some(kind);
    }

    /// `moveTo`: a move right after a move replaces it.
    pub(crate) fn move_to(&mut self) {
        if self.last != Some(Kind::Move) {
            self.push(Kind::Move);
        }
    }

    /// `lineTo` or `curveTo` on a path with a current point.
    pub(crate) fn draw(&mut self) {
        debug_assert!(self.has_current_point(), "a draw needs a current point");
        self.push(Kind::Draw);
    }

    /// `FontBox`'s line and curve handling: a draw when the path has a
    /// current point, else a move.
    pub(crate) fn draw_or_move(&mut self) {
        if self.has_current_point() {
            self.draw();
        } else {
            self.move_to();
        }
    }

    /// `closePath`: nothing on an empty path or right after a close.
    pub(crate) fn close(&mut self) {
        if self.last.is_some_and(|kind| kind != Kind::Close) {
            self.push(Kind::Close);
        }
    }

    /// `getCurrentPoint() != null`: the path has a segment.
    pub(crate) fn has_current_point(&self) -> bool {
        self.segments > 0
    }

    /// `append(other.getPathIterator(null), false)` of another path: its
    /// segments replayed, so its leading move replaces a trailing move here.
    pub(crate) fn append(&mut self, other: Self) -> PdfResult<()> {
        let Some(last) = other.last else {
            return Ok(());
        };
        let merged = usize::from(self.last == Some(Kind::Move));
        let added = other.segments - merged;
        let Some(total) = self
            .segments
            .checked_add(added)
            .filter(|&segments| segments <= MAX_SHAPE_SEGMENTS)
        else {
            return Err(PdfError::Undecidable(
                Undecidable::Heap,
                "seac path segment count exceeds GeneralPath capacity".to_owned(),
            ));
        };
        self.segments = total;
        self.last = Some(last);
        Ok(())
    }

    /// `append(getPathIterator(null), false)` of the path to itself: a path
    /// of at most one segment is unchanged; a longer one grows under its
    /// own iterator until the iterator reads past its copy of the data.
    pub(crate) fn append_itself(&self) -> PdfResult<()> {
        if self.segments <= 1 {
            Ok(())
        } else {
            Err(PdfError::Runtime(
                "java.lang.ArrayIndexOutOfBoundsException: a path appended to itself".to_owned(),
            ))
        }
    }
}

#[cfg(test)]
mod tests;
