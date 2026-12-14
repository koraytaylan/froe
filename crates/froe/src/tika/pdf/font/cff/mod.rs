//! `FontBox` 2.0.35's CFF fonts (`org.apache.fontbox.cff`) as `PDFBox`'s
//! text path reads them: `CFFParser` (all of it runs when a program is
//! read, so its exceptions decide whether a font is damaged), and of the
//! parsed `CFFType1Font` / `CFFCIDFont` the built-in encoding, glyph names
//! (`nameToGID`, `hasGlyph`), CID → GID, the font matrix and bounding
//! box, and glyph widths. A width comes from rendering the glyph's
//! `Type2CharString` (its Type 1 conversion) with the shared
//! [`charstring`](super::charstring) renderer; the outline itself is
//! never read on the text path.

mod charset;
mod dict;
mod input;
mod parser;
mod tables;
mod type2;

use std::rc::Rc;

use charset::{CffEncoding, Charset, FdSelect};

use super::charstring::{self, Glyphs, Number, Reader};
use super::java::int_to_float;
use crate::tika::pdf::cos::{PdfError, PdfResult};
use crate::tika::pdf::font_data::encoding::Encoding;

/// The values of a Private DICT the text path reads.
#[derive(Debug)]
struct Private {
    /// `defaultWidthX` (0 when absent).
    default_width: Number,
    /// `nominalWidthX` (0 when absent).
    nominal_width: Number,
    /// `Subrs`: the local subroutines.
    subrs: Option<Vec<Vec<u8>>>,
}

/// The kind of a CFF font.
#[derive(Debug)]
enum FontKind {
    /// `CFFType1Font`.
    Type1 {
        /// `encoding`.
        encoding: CffEncoding,
        /// `privateDict`.
        private: Rc<Private>,
    },
    /// `CFFCIDFont`.
    Cid {
        /// `fdSelect`.
        fd_select: FdSelect,
        /// `privateDictionaries` (`None`: an FD without `Private`).
        privates: Vec<Option<Rc<Private>>>,
    },
}

/// A parsed `CFFFont`.
#[derive(Debug)]
pub(crate) struct CffFont {
    /// `fontName`, for messages.
    name: String,
    /// `topDict.get("FontMatrix")`.
    font_matrix: Vec<Number>,
    /// `topDict.get("FontBBox")`.
    font_bounding_box: Vec<Number>,
    /// `charStrings`.
    char_strings: Rc<Vec<Vec<u8>>>,
    /// `globalSubrIndex`.
    global_subrs: Option<Rc<Vec<Vec<u8>>>>,
    /// `charset`.
    charset: Charset,
    /// The subclass's part.
    kind: FontKind,
    /// `charStringCache`: by GID (`CFFType1Font`) or CID (`CFFCIDFont`).
    glyphs: Glyphs<i32>,
}

/// `charStrings[index]`, which throws past either end.
fn char_string_at(char_strings: &[Vec<u8>], index: i32) -> PdfResult<&[u8]> {
    usize::try_from(index)
        .ok()
        .and_then(|index| char_strings.get(index))
        .map(Vec::as_slice)
        .ok_or_else(|| {
            PdfError::Runtime(format!(
                "ArrayIndexOutOfBoundsException: Index {index} out of bounds for length {}",
                char_strings.len()
            ))
        })
}

impl CffFont {
    /// `new CFFParser().parse(bytes, source).get(0)`.
    pub(crate) fn parse(bytes: &[u8]) -> PdfResult<Self> {
        parser::parse(bytes)
    }

    /// A parsed font.
    fn new(
        name: &str,
        font_matrix: Vec<Number>,
        font_bounding_box: Vec<Number>,
        char_strings: Rc<Vec<Vec<u8>>>,
        global_subrs: Option<Rc<Vec<Vec<u8>>>>,
        charset: Charset,
        kind: FontKind,
    ) -> Self {
        Self {
            name: name.to_owned(),
            font_matrix,
            font_bounding_box,
            char_strings,
            global_subrs,
            charset,
            kind,
            glyphs: Glyphs::new(),
        }
    }

    /// `instanceof CFFCIDFont`.
    pub(crate) fn is_cid(&self) -> bool {
        matches!(self.kind, FontKind::Cid { .. })
    }

    /// `getName()`.
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// `getFontMatrix()`.
    pub(crate) fn font_matrix(&self) -> &[Number] {
        &self.font_matrix
    }

    /// `getFontBBox()`: `new BoundingBox(numbers)`, which throws for fewer
    /// than four numbers.
    pub(crate) fn font_bounding_box(&self) -> PdfResult<[f32; 4]> {
        let numbers = &self.font_bounding_box;
        if numbers.len() < 4 {
            return Err(PdfError::Runtime(format!(
                "IndexOutOfBoundsException: Index {} out of bounds for length {}",
                numbers.len(),
                numbers.len()
            )));
        }
        Ok([0, 1, 2, 3].map(|index| numbers[index].float_value()))
    }

    /// A `CFFType1Font`'s encoding as `Type1Encoding.fromFontBox` copies
    /// it (`None` for a `CFFCIDFont`).
    pub(crate) fn type1_encoding(&self) -> Option<Encoding> {
        match &self.kind {
            FontKind::Type1 { encoding, .. } => Some(encoding.to_type1_encoding()),
            FontKind::Cid { .. } => None,
        }
    }

    /// `CFFType1Font.hasGlyph(name)`: `nameToGID(name) != 0`.
    pub(crate) fn has_glyph(&self, name: &str) -> bool {
        self.charset.name_to_gid(name) != 0
    }

    /// `CFFType1Font.getType1CharString(name).getWidth()`.
    pub(crate) fn width_of_name(&self, name: &str) -> PdfResult<f32> {
        let key = self.char_string(name)?;
        Ok(int_to_float(charstring::width(self, &key)?))
    }

    /// `CFFType1Font.getType2CharString(gid).getWidth()` or
    /// `CFFCIDFont.getType2CharString(cid).getWidth()`.
    pub(crate) fn width_of_glyph(&self, gid_or_cid: i32) -> PdfResult<f32> {
        let key = self.type2_char_string(gid_or_cid)?;
        Ok(int_to_float(charstring::width(self, &key)?))
    }

    /// `getType2CharString(gidOrCid)`: parses and converts the
    /// charstring into the cache.
    fn type2_char_string(&self, key: i32) -> PdfResult<i32> {
        if self.glyphs.contains(&key) {
            return Ok(key);
        }
        let global = self.global_subrs.as_deref().map(Vec::as_slice);
        let sequence = match &self.kind {
            FontKind::Type1 { private, .. } => {
                let count = i32::try_from(self.char_strings.len()).unwrap_or(i32::MAX);
                let bytes = if key < count {
                    char_string_at(&self.char_strings, key)?
                } else {
                    char_string_at(&self.char_strings, 0)?
                };
                let sequence = type2::parse(bytes, global, private.subrs.as_deref())?;
                type2::convert(
                    &sequence,
                    private.default_width.int_value(),
                    private.nominal_width.int_value(),
                )?
            }
            FontKind::Cid {
                fd_select,
                privates,
            } => {
                let gid = self.charset.gid_for_cid(key);
                let bytes = char_string_at(&self.char_strings, gid)?;
                let private = Self::private_of(fd_select, privates, gid)?;
                let local = private.and_then(|private| private.subrs.as_deref());
                let sequence = type2::parse(bytes, global, local)?;
                let (default_width, nominal_width) = private.map_or((1000, 0), |private| {
                    (
                        private.default_width.int_value(),
                        private.nominal_width.int_value(),
                    )
                });
                type2::convert(&sequence, default_width, nominal_width)?
            }
        };
        self.glyphs.insert(key, sequence)?;
        Ok(key)
    }

    /// The Private DICT of a GID's FD (`None` for -1, an FD past the array,
    /// or an FD without one).
    fn private_of<'a>(
        fd_select: &FdSelect,
        privates: &'a [Option<Rc<Private>>],
        gid: i32,
    ) -> PdfResult<Option<&'a Private>> {
        let index = fd_select.fd_index(gid)?;
        Ok(usize::try_from(index)
            .ok()
            .and_then(|index| privates.get(index))
            .and_then(Option::as_deref))
    }
}

impl Reader for CffFont {
    type Key = i32;

    fn glyphs(&self) -> &Glyphs<i32> {
        &self.glyphs
    }

    /// `CFFType1Font.getType1CharString(name)` (by `nameToGID`);
    /// `CFFCIDFont`'s reader always answers CID 0.
    fn char_string(&self, name: &str) -> PdfResult<i32> {
        match &self.kind {
            FontKind::Type1 { .. } => self.type2_char_string(self.charset.name_to_gid(name)),
            FontKind::Cid { .. } => self.type2_char_string(0),
        }
    }
}
