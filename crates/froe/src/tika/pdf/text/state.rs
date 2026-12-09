//! `PDGraphicsState` and `PDTextState`, reduced to what text extraction
//! reads. Clipping, colours, line style, blend and soft masks are tracked
//! by `PDFBox` but never read by `LegacyPDFStreamEngine` or
//! `PDFTextStripper`, so they are not kept; the operators that set them
//! still perform the lookups that can fail.

use crate::tika::pdf::page::FontHandle;

use super::matrix::Matrix;

/// `PDTextState`.
#[derive(Clone, Debug)]
pub(crate) struct TextState {
    /// `characterSpacing` (`Tc`).
    pub(crate) character_spacing: f32,
    /// `wordSpacing` (`Tw`).
    pub(crate) word_spacing: f32,
    /// `horizontalScaling` (`Tz`), in percent.
    pub(crate) horizontal_scaling: f32,
    /// `leading` (`TL`).
    pub(crate) leading: f32,
    /// `font` (`Tf`, or an `ExtGState` `/Font`).
    pub(crate) font: Option<FontHandle>,
    /// `fontSize`.
    pub(crate) font_size: f32,
    /// `rise` (`Ts`).
    pub(crate) rise: f32,
}

impl Default for TextState {
    fn default() -> Self {
        Self {
            character_spacing: 0.0,
            word_spacing: 0.0,
            horizontal_scaling: 100.0,
            leading: 0.0,
            font: None,
            font_size: 0.0,
            rise: 0.0,
        }
    }
}

/// `PDGraphicsState`: `clone()` copies the matrices and the text state
/// (the font instance shared).
#[derive(Clone, Debug)]
pub(crate) struct GraphicsState {
    /// `currentTransformationMatrix`.
    pub(crate) ctm: Matrix,
    /// `textState`.
    pub(crate) text_state: TextState,
    /// `textMatrix`: `None` outside `BT`/`ET`.
    pub(crate) text_matrix: Option<Matrix>,
    /// `textLineMatrix`.
    pub(crate) text_line_matrix: Option<Matrix>,
}

impl GraphicsState {
    /// `new PDGraphicsState(page)`: identity CTM, default text state, no
    /// text matrices.
    pub(crate) fn new() -> Self {
        Self {
            ctm: Matrix::IDENTITY,
            text_state: TextState::default(),
            text_matrix: None,
            text_line_matrix: None,
        }
    }
}
