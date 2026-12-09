//! `FontBox`'s `Type1Font` (with `Type1Parser`, `Type1Lexer` and
//! `PfbParser`) as `PDType1Font` reads an embedded program on the text
//! path: the built-in encoding, the glyph names, the advance widths (by
//! rendering a glyph's charstring), the font matrix and the bounding box.
//!
//! The parser reads every entry `FontBox` reads, because each can throw;
//! it keeps only those the text path uses (`FontInfo`, the `Private`
//! hints and the other values are parsed and dropped). Outlines are not
//! computed: see [`charstring`](super::charstring).

mod char_string;
mod lexer;
mod parser;
mod pfb;

use std::collections::HashMap;

use super::charstring::{self, Glyphs, Number, Reader};
use super::java::int_to_float;
use super::java_hash::{JavaHashOrder, integer_hash};
use crate::tika::pdf::cos::{PdfError, PdfResult};
use crate::tika::pdf::font_data::encoding::{Encoding, standard_encoding};
pub(crate) use char_string::Subrs;

/// A Type 1 font's `encoding`.
#[derive(Debug)]
pub(crate) enum ProgramEncoding {
    /// `StandardEncoding.INSTANCE`.
    Standard,
    /// A `BuiltInEncoding`: code and name, in the order its `codeToName`
    /// iterates.
    BuiltIn(Vec<(i32, String)>),
}

/// A parsed `Type1Font`.
#[derive(Debug)]
pub(crate) struct Type1Program {
    /// `encoding` (`null` without an `/Encoding` entry).
    encoding: Option<ProgramEncoding>,
    /// `fontMatrix`.
    font_matrix: Vec<Number>,
    /// `fontBBox`.
    font_bounding_box: Vec<Number>,
    /// `subrs`.
    subrs: Subrs,
    /// `charstrings` (decrypted).
    char_strings: HashMap<String, Vec<u8>>,
    /// `charStringCache`.
    glyphs: Glyphs<String>,
}

impl Type1Program {
    /// An empty font, as `new Type1Font(segment1, segment2)` starts.
    fn empty() -> Self {
        Self {
            encoding: None,
            font_matrix: Vec::new(),
            font_bounding_box: Vec::new(),
            subrs: Subrs::default(),
            char_strings: HashMap::new(),
            glyphs: Glyphs::new(),
        }
    }

    /// `Type1Font.createWithPFB(bytes)`.
    pub(crate) fn from_pfb(bytes: &[u8]) -> PdfResult<Self> {
        let (first, second) = pfb::segments(bytes)?;
        Self::from_segments(first, &second)
    }

    /// `Type1Font.createWithSegments(segment1, segment2)`.
    pub(crate) fn from_segments(first: Vec<u8>, second: &[u8]) -> PdfResult<Self> {
        parser::parse(first, second)
    }

    /// `Type1Encoding.fromFontBox(getEncoding())`: the encoding's names
    /// added in the order its map iterates; no encoding is a
    /// `NullPointerException`.
    pub(crate) fn encoding(&self) -> PdfResult<Encoding> {
        let mut encoding = Encoding::new("built-in (Type 1)");
        match &self.encoding {
            None => {
                return Err(PdfError::Runtime(
                    "NullPointerException: the Type 1 font has no encoding".to_owned(),
                ));
            }
            Some(ProgramEncoding::Standard) => {
                let mut codes: Vec<_> = standard_encoding().code_to_name_map().iter().collect();
                codes.sort_unstable_by_key(|(code, _)| **code);
                for (code, name) in codes {
                    encoding.add(*code, name);
                }
            }
            Some(ProgramEncoding::BuiltIn(names)) => {
                for (code, name) in names {
                    encoding.add(*code, name);
                }
            }
        }
        Ok(encoding)
    }

    /// `hasGlyph(name)`.
    pub(crate) fn has_glyph(&self, name: &str) -> bool {
        self.char_strings.contains_key(name)
    }

    /// `getWidth(name)`: the rendered charstring's width.
    pub(crate) fn width(&self, name: &str) -> PdfResult<f32> {
        let key = self.char_string(name)?;
        Ok(int_to_float(charstring::width(self, &key)?))
    }

    /// `getFontMatrix()` as `PDType1Font` takes it: six numbers, else
    /// `None` (the default matrix).
    pub(crate) fn font_matrix(&self) -> Option<[f32; 6]> {
        let numbers: [Number; 6] = self.font_matrix.clone().try_into().ok()?;
        Some(numbers.map(Number::float_value))
    }

    /// `getFontBBox()`: `new BoundingBox(fontBBox)`, which reads four
    /// numbers.
    pub(crate) fn font_bounding_box(&self) -> PdfResult<[f32; 4]> {
        match self.font_bounding_box.get(..4) {
            Some(numbers) => Ok([
                numbers[0].float_value(),
                numbers[1].float_value(),
                numbers[2].float_value(),
                numbers[3].float_value(),
            ]),
            None => Err(PdfError::Runtime(format!(
                "IndexOutOfBoundsException: Index {} out of bounds for length {}",
                self.font_bounding_box.len(),
                self.font_bounding_box.len()
            ))),
        }
    }
}

impl Reader for Type1Program {
    type Key = String;

    fn glyphs(&self) -> &Glyphs<String> {
        &self.glyphs
    }

    /// `getType1CharString(name)`: the cached charstring, else the name's
    /// (or `.notdef`'s) bytes parsed and cached under the name.
    fn char_string(&self, name: &str) -> PdfResult<String> {
        let key = name.to_owned();
        if self.glyphs.contains(&key) {
            return Ok(key);
        }
        let Some(bytes) = self
            .char_strings
            .get(name)
            .or_else(|| self.char_strings.get(".notdef"))
        else {
            return Err(PdfError::Io(".notdef is not defined".to_owned()));
        };
        let sequence = char_string::parse(bytes, &self.subrs)?;
        self.glyphs.insert(key.clone(), sequence);
        Ok(key)
    }
}

/// The order a `BuiltInEncoding` built from the parser's
/// `HashMap<Integer, String>` iterates its own `HashMap(250)` in.
fn built_in_order(
    names: &HashMap<i32, String>,
    parsed_order: &[i32],
) -> PdfResult<ProgramEncoding> {
    let mut first = JavaHashOrder::new();
    for code in parsed_order {
        first.put(*code, integer_hash(*code))?;
    }
    let mut second = JavaHashOrder::with_capacity(250);
    for code in first.keys() {
        second.put(*code, integer_hash(*code))?;
    }
    Ok(ProgramEncoding::BuiltIn(
        second
            .keys()
            .filter_map(|code| names.get(code).map(|name| (*code, name.clone())))
            .collect(),
    ))
}
