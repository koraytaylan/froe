//! `PDType3Font` and `PDType3CharProc`: widths from `Widths`, the
//! descriptor or the glyph procedure's `d0` / `d1`, the font matrix, and
//! the bounding box (`FontBBox`, or the union of the procedures' `d1`
//! boxes when that is all zero).

use std::collections::HashMap;
use std::rc::Rc;

use super::java::{float_max, float_min};
use super::simple::{Simple, SimpleEncoding};
use super::truetype::is_zero_box;
use super::values::{cos_float, get_array, get_dictionary, get_int, lookup, rectangle};
use super::{Base, DEFAULT_FONT_MATRIX, Font, Kind, is_io};
use crate::tika::pdf::cos::{Dictionary, Object, Objects, PdfError, PdfResult};
use crate::tika::pdf::filter::{MAXIMUM_DECODED, decode_stream};
use crate::tika::pdf::font_data::encoding::DictionaryEncoding;
use crate::tika::pdf::parser::{ContentParser, ContentToken};

/// A glyph procedure (`PDType3CharProc`) with what its methods read.
#[derive(Debug)]
pub(crate) struct CharProc {
    /// `getContentStream().getLength()` (`/Length`, default 0).
    length: PdfResult<i32>,
    /// `getContents()`, decoded.
    contents: PdfResult<Vec<u8>>,
}

/// The `CharProcs` entries in key order, each with its `getCOSStream`.
type CharProcs = Vec<(String, PdfResult<Option<CharProc>>)>;

/// A `PDType3Font`.
#[derive(Debug)]
pub(crate) struct Type3 {
    /// `PDSimpleFont`'s part (the Adobe glyph list).
    pub(crate) simple: Simple,
    /// `getFontMatrix()`.
    font_matrix: PdfResult<[f32; 6]>,
    /// `getFontBBox()`.
    font_bbox: PdfResult<Option<[f32; 4]>>,
    /// `getCharProcs()`: each key with its `getCOSStream`, in key order.
    char_procs: PdfResult<Option<CharProcs>>,
    /// `getWidthFromFont` by code (it only depends on the code).
    width_cache: HashMap<i32, PdfResult<f32>>,
}

/// `new PDType3Font(fontDictionary, resourceCache)`.
pub(super) fn load(dictionary: &Dictionary, objects: &Objects) -> PdfResult<Font> {
    let name = super::values::name_as_string(objects, dictionary, "Name")?;
    let base = Base::new(dictionary, objects, name)?;
    let encoding = match lookup(objects, dictionary, "Encoding")? {
        Some(Object::Name(name)) => SimpleEncoding::instance(&name),
        Some(object) => match object.as_dictionary() {
            Some(encoding) => Some(SimpleEncoding::Dictionary(DictionaryEncoding::for_type3(
                encoding, objects,
            )?)),
            None => None,
        },
        None => None,
    };
    let simple = Simple {
        encoding,
        zapf_dingbats_list: false,
        symbolic: Some(false),
    };
    let procs = char_procs(dictionary, objects);
    if let Err(error @ PdfError::Undecidable(..)) = &procs {
        return Err(error.clone());
    }
    let font = Type3 {
        simple,
        font_matrix: font_matrix(dictionary, objects),
        font_bbox: get_array_object(dictionary, objects, "FontBBox")
            .and_then(|array| array.map(|array| rectangle(objects, &array)).transpose()),
        char_procs: procs,
        width_cache: HashMap::new(),
    };
    Ok(Font {
        base,
        kind: Kind::Type3(font),
    })
}

/// `getDictionaryObject(key)` when it is an array.
fn get_array_object(
    dictionary: &Dictionary,
    objects: &Objects,
    key: &str,
) -> PdfResult<Option<Rc<Vec<Object>>>> {
    get_array(objects, dictionary, key)
}

/// `getFontMatrix()`: six direct numbers, else the default.
fn font_matrix(dictionary: &Dictionary, objects: &Objects) -> PdfResult<[f32; 6]> {
    let Some(array) = get_array(objects, dictionary, "FontMatrix")? else {
        return Ok(DEFAULT_FONT_MATRIX);
    };
    if array.len() != 6
        || !array
            .iter()
            .all(|item| matches!(item, Object::Integer(_) | Object::Real(_)))
    {
        return Ok(DEFAULT_FONT_MATRIX);
    }
    let mut matrix = [0.0_f32; 6];
    for (slot, item) in matrix.iter_mut().zip(array.iter()) {
        *slot = item.as_f32().unwrap_or(0.0);
    }
    Ok(matrix)
}

/// `getCharProcs()` with every entry's `getCOSStream`.
fn char_procs(dictionary: &Dictionary, objects: &Objects) -> PdfResult<Option<CharProcs>> {
    let Some(procedures) = get_dictionary(objects, dictionary, "CharProcs")? else {
        return Ok(None);
    };
    let mut total_bytes = 0_usize;
    let mut entries = Vec::new();
    for (key, _) in procedures.entries() {
        let procedure = match lookup(objects, &procedures, key) {
            Ok(Some(Object::Stream(stream))) => {
                let length = get_int(objects, &stream.dictionary, "Length", 0);
                let contents = decode_stream(&stream, objects);
                match &contents {
                    Ok(decoded) => {
                        total_bytes = total_bytes
                            .checked_add(decoded.len())
                            .filter(|&total| total <= MAXIMUM_DECODED)
                            .ok_or_else(|| {
                                PdfError::Undecidable(
                                    crate::tika::Undecidable::Heap,
                                    format!(
                                        "decoded Type 3 CharProcs beyond {MAXIMUM_DECODED} bytes"
                                    ),
                                )
                            })?;
                    }
                    Err(error @ PdfError::Undecidable(..)) => return Err(error.clone()),
                    Err(_) => {}
                }
                Ok(Some(CharProc { length, contents }))
            }
            Ok(_) => Ok(None),
            Err(error) => Err(error),
        };
        entries.push((key.to_owned(), procedure));
    }
    Ok(Some(entries))
}

/// The class name `getClass().getName()` gives an operand.
fn class_name(object: &Object) -> &'static str {
    match object {
        Object::Null => "org.apache.pdfbox.cos.COSNull",
        Object::Boolean(_) => "org.apache.pdfbox.cos.COSBoolean",
        Object::Integer(_) => "org.apache.pdfbox.cos.COSInteger",
        Object::Real(_) => "org.apache.pdfbox.cos.COSFloat",
        Object::Name(_) => "org.apache.pdfbox.cos.COSName",
        Object::String(_) => "org.apache.pdfbox.cos.COSString",
        Object::Array(_) => "org.apache.pdfbox.cos.COSArray",
        Object::Dictionary(_) => "org.apache.pdfbox.cos.COSDictionary",
        Object::Stream(_) => "org.apache.pdfbox.cos.COSStream",
        Object::Reference(_) => "org.apache.pdfbox.cos.COSObject",
    }
}

impl CharProc {
    /// The operands before the first operator and that operator's name:
    /// `PDFStreamParser` reads lazily, so a failure past them is not seen.
    fn first_operator(&self) -> PdfResult<Option<(Vec<Object>, String)>> {
        let contents = self.contents.clone()?;
        let mut parser = ContentParser::new(vec![&contents]);
        let mut operands = Vec::new();
        while let Some(token) = parser.next_token()? {
            match token {
                ContentToken::Operand(object) => operands.push(object),
                ContentToken::Operator(name) => return Ok(Some((operands, name))),
                ContentToken::InlineImage { .. } => return Ok(Some((operands, "BI".to_owned()))),
            }
        }
        Ok(None)
    }

    /// `getWidth()`.
    fn width(&self) -> PdfResult<f32> {
        let Some((operands, name)) = self.first_operator()? else {
            return Err(PdfError::Io("Unexpected end of stream".to_owned()));
        };
        if name != "d0" && name != "d1" {
            return Err(PdfError::Io("First operator must be d0 or d1".to_owned()));
        }
        let Some(first) = operands.first() else {
            return Err(PdfError::Runtime(
                "IndexOutOfBoundsException: Index 0 out of bounds for length 0".to_owned(),
            ));
        };
        first
            .as_f32()
            .ok_or_else(|| PdfError::Io(format!("Unexpected argument type: {}", class_name(first))))
    }

    /// `getGlyphBBox()`: a first operator `d1` with six numbers.
    fn glyph_bbox(&self) -> PdfResult<Option<[f32; 4]>> {
        let Some((operands, name)) = self.first_operator()? else {
            return Ok(None);
        };
        if name != "d1" || operands.len() != 6 {
            return Ok(None);
        }
        let numbers: Option<Vec<f32>> = operands.iter().map(Object::as_f32).collect();
        let Some(numbers) = numbers else {
            return Ok(None);
        };
        let (x, y) = (numbers[2], numbers[3]);
        Ok(Some([
            cos_float(x)?,
            cos_float(y)?,
            cos_float(x + (numbers[4] - x))?,
            cos_float(y + (numbers[5] - y))?,
        ]))
    }
}

impl Type3 {
    /// `getFontMatrix()`.
    pub(crate) fn font_matrix(&self) -> PdfResult<[f32; 6]> {
        self.font_matrix.clone()
    }

    /// `getFontBBox()`.
    pub(crate) fn font_bbox(&self) -> PdfResult<Option<[f32; 4]>> {
        self.font_bbox.clone()
    }

    /// `getCharProc(code)`.
    pub(crate) fn char_proc(&self, code: i32) -> PdfResult<Option<&CharProc>> {
        let Some(encoding) = &self.simple.encoding else {
            return Ok(None);
        };
        let Some(procedures) = self.char_procs.as_ref().map_err(Clone::clone)? else {
            return Ok(None);
        };
        let name = encoding.encoding().name(code);
        match procedures.iter().find(|(key, _)| key == name) {
            Some((_, procedure)) => procedure.as_ref().map(Option::as_ref).map_err(Clone::clone),
            None => Ok(None),
        }
    }

    /// `PDType3Font.getWidth(code)`.
    pub(crate) fn width(&mut self, base: &Base, code: i32) -> PdfResult<f32> {
        let first = base.first_char.clone()?;
        let last = base.last_char.clone()?;
        let widths = base.widths.clone()?;
        if !widths.is_empty() && code >= first && code <= last {
            let index = code.wrapping_sub(first);
            let size = i32::try_from(widths.len()).unwrap_or(i32::MAX);
            if index >= size {
                return Ok(0.0);
            }
            return usize::try_from(index)
                .ok()
                .and_then(|index| widths.get(index))
                .map(|width| width.unwrap_or(0.0))
                .ok_or_else(|| {
                    PdfError::Runtime(format!(
                        "IndexOutOfBoundsException: Index {index} out of bounds"
                    ))
                });
        }
        match &base.descriptor {
            Some(descriptor) => descriptor.missing_width(),
            None => self.width_from_font(code),
        }
    }

    /// `getWidthFromFont(code)`.
    pub(crate) fn width_from_font(&mut self, code: i32) -> PdfResult<f32> {
        if let Some(width) = self.width_cache.get(&code) {
            return width.clone();
        }
        let width = match self.char_proc(code) {
            Ok(None) => Ok(0.0),
            Ok(Some(procedure)) => match procedure.length.clone() {
                Ok(0) => Ok(0.0),
                Ok(_) => procedure.width(),
                Err(error) => Err(error),
            },
            Err(error) => Err(error),
        };
        self.width_cache.insert(code, width.clone());
        width
    }

    /// `getBoundingBox()`.
    pub(crate) fn bounding_box(&self) -> PdfResult<[f32; 4]> {
        let Some(mut rectangle) = self.font_bbox()? else {
            return Ok([0.0; 4]);
        };
        if is_zero_box(&rectangle)
            && let Some(procedures) = self.char_procs.as_ref().map_err(Clone::clone)?
        {
            for (_, procedure) in procedures {
                let Some(procedure) = procedure.as_ref().map_err(Clone::clone)? else {
                    continue;
                };
                let glyph = match procedure.glyph_bbox() {
                    Ok(Some(glyph)) => glyph,
                    Ok(None) => continue,
                    Err(error) if is_io(&error) => continue,
                    Err(error) => return Err(error),
                };
                rectangle = [
                    float_min(rectangle[0], glyph[0]),
                    float_min(rectangle[1], glyph[1]),
                    float_max(rectangle[2], glyph[2]),
                    float_max(rectangle[3], glyph[3]),
                ];
                for value in &mut rectangle {
                    *value = cos_float(*value)?;
                }
            }
        }
        Ok(rectangle)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::rc::Rc;

    use super::char_procs;
    use crate::tika::pdf::cos::{Dictionary, Object, ObjectKey, Objects, PdfError, Stream};

    #[test]
    fn repeated_indirect_char_procs_hit_heap_limit() {
        let payload = vec![b' '; 4 * 1024 * 1024];
        let mut stream_dict = Dictionary::new();
        stream_dict.set(
            "Length",
            Object::Integer(i64::try_from(payload.len()).unwrap()),
        );
        let stream = Stream {
            dictionary: stream_dict,
            data: Rc::from(payload),
        };
        let stream_key = ObjectKey {
            number: 10,
            generation: 0,
        };
        let mut table = HashMap::new();
        table.insert(stream_key, Ok(Object::Stream(Rc::new(stream))));
        let objects = Objects { table };

        let mut procs = Dictionary::new();
        for i in 0..65 {
            procs.set(&format!("g{i}"), Object::Reference(stream_key));
        }
        let mut font_dict = Dictionary::new();
        font_dict.set("CharProcs", Object::Dictionary(Rc::new(procs)));
        assert!(matches!(
            char_procs(&font_dict, &objects),
            Err(PdfError::Undecidable(crate::tika::Undecidable::Heap, _))
        ));
    }
}
