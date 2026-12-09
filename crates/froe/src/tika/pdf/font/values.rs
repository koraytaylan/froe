//! The `COSDictionary`, `COSArray` and `PDRectangle` accessors the font
//! classes call, over [`cos`](crate::tika::pdf::cos): each resolves as
//! `getDictionaryObject` / `getObject` does and answers what the Java
//! accessor answers for a value of the wrong type.

use std::rc::Rc;

use super::java::{float_equals, float_max, float_min};
use crate::tika::pdf::cos::{Dictionary, Object, Objects, PdfError, PdfResult, Stream};

/// `COSNumber.intValue`: `(int)` of a `COSInteger`'s `long`; a
/// `COSFloat`'s `BigDecimal.intValue` (the low 32 bits of the decimal as
/// written, truncated).
pub(crate) fn int_value(object: &Object) -> Option<i32> {
    object.as_i32()
}

/// `getDictionaryObject(key)`.
pub(crate) fn lookup(
    objects: &Objects,
    dictionary: &Dictionary,
    key: &str,
) -> PdfResult<Option<Object>> {
    objects.lookup(dictionary, key)
}

/// `getInt(key, default)`.
pub(crate) fn get_int(
    objects: &Objects,
    dictionary: &Dictionary,
    key: &str,
    default: i32,
) -> PdfResult<i32> {
    match lookup(objects, dictionary, key)? {
        Some(object) => Ok(int_value(&object).unwrap_or(default)),
        None => Ok(default),
    }
}

/// `getFloat(key, default)`.
pub(crate) fn get_float(
    objects: &Objects,
    dictionary: &Dictionary,
    key: &str,
    default: f32,
) -> PdfResult<f32> {
    Ok(lookup(objects, dictionary, key)?
        .and_then(|object| object.as_f32())
        .unwrap_or(default))
}

/// `getCOSName(key)`.
pub(crate) fn get_name(
    objects: &Objects,
    dictionary: &Dictionary,
    key: &str,
) -> PdfResult<Option<Rc<str>>> {
    Ok(match lookup(objects, dictionary, key)? {
        Some(Object::Name(name)) => Some(name),
        _ => None,
    })
}

/// `getCOSDictionary(key)` (a stream is a dictionary too).
pub(crate) fn get_dictionary(
    objects: &Objects,
    dictionary: &Dictionary,
    key: &str,
) -> PdfResult<Option<Dictionary>> {
    Ok(lookup(objects, dictionary, key)?.and_then(|object| object.as_dictionary().cloned()))
}

/// `getCOSArray(key)`.
pub(crate) fn get_array(
    objects: &Objects,
    dictionary: &Dictionary,
    key: &str,
) -> PdfResult<Option<Rc<Vec<Object>>>> {
    Ok(match lookup(objects, dictionary, key)? {
        Some(Object::Array(array)) => Some(array),
        _ => None,
    })
}

/// `getCOSStream(key)`.
pub(crate) fn get_stream(
    objects: &Objects,
    dictionary: &Dictionary,
    key: &str,
) -> PdfResult<Option<Rc<Stream>>> {
    Ok(match lookup(objects, dictionary, key)? {
        Some(Object::Stream(stream)) => Some(stream),
        _ => None,
    })
}

/// `COSArray.getObject(index)`: the resolved element, `null` as `None`;
/// past the end, `ArrayList.get`'s `IndexOutOfBoundsException`.
pub(crate) fn element(
    objects: &Objects,
    array: &[Object],
    index: usize,
) -> PdfResult<Option<Object>> {
    let Some(item) = array.get(index) else {
        return Err(PdfError::Runtime(format!(
            "IndexOutOfBoundsException: Index {index} out of bounds for length {}",
            array.len()
        )));
    };
    Ok(match objects.resolve(item)? {
        Object::Null => None,
        object => Some(object),
    })
}

/// `COSString.getString()`: UTF-16 with a byte order mark, else
/// `PDFDocEncoding`, of which the port has the printable ASCII range.
pub(crate) fn string_value(bytes: &[u8]) -> PdfResult<String> {
    let utf16 = |big_endian: bool| -> String {
        let units: Vec<u16> = bytes[2..]
            .chunks(2)
            .map(|pair| match (pair, big_endian) {
                ([high, low], true) | ([low, high], false) => u16::from_be_bytes([*high, *low]),
                _ => 0xFFFD,
            })
            .collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xFE, 0xFF, ..] => Ok(utf16(true)),
        [0xFF, 0xFE, ..] => Ok(utf16(false)),
        _ if bytes.iter().all(|byte| (0x20..0x7F).contains(byte)) => {
            Ok(bytes.iter().map(|&byte| char::from(byte)).collect())
        }
        _ => Err(PdfError::Unsupported(
            "a PDFDocEncoding string outside ASCII".to_owned(),
        )),
    }
}

/// `getNameAsString(key)`: a name, or a string's `getString`.
pub(crate) fn name_as_string(
    objects: &Objects,
    dictionary: &Dictionary,
    key: &str,
) -> PdfResult<Option<String>> {
    match lookup(objects, dictionary, key)? {
        Some(Object::Name(name)) => Ok(Some(name.to_string())),
        Some(Object::String(bytes)) => string_value(&bytes).map(Some),
        _ => Ok(None),
    }
}

/// `COSArray.toFloatArray`: numbers as floats, anything else 0.
pub(crate) fn float_array(objects: &Objects, array: &[Object]) -> PdfResult<Vec<f32>> {
    (0..array.len())
        .map(|index| {
            Ok(element(objects, array, index)?
                .and_then(|object| object.as_f32())
                .unwrap_or(0.0))
        })
        .collect()
}

/// `new PDRectangle(COSArray)`: the first four values (missing ones 0),
/// clamped to ±`Integer.MAX_VALUE`, ordered lower-left then upper-right.
pub(crate) fn rectangle(objects: &Objects, array: &[Object]) -> PdfResult<[f32; 4]> {
    let mut values = [0.0_f32; 4];
    for (slot, value) in values.iter_mut().zip(float_array(objects, array)?) {
        *slot = value;
    }
    normalised_rectangle(values)
}

/// The values `new PDRectangle(COSArray)` stores: clamped to
/// ±`Integer.MAX_VALUE`, ordered lower-left then upper-right, each through
/// a `COSFloat`.
pub(crate) fn normalised_rectangle(mut values: [f32; 4]) -> PdfResult<[f32; 4]> {
    // `(float) Integer.MAX_VALUE`.
    let limit = 2_147_483_648_f32;
    for value in &mut values {
        if value.abs() > limit {
            *value = if *value > 0.0 { limit } else { -limit };
        }
    }
    Ok([
        cos_float(float_min(values[0], values[2]))?,
        cos_float(float_min(values[1], values[3]))?,
        cos_float(float_max(values[0], values[2]))?,
        cos_float(float_max(values[1], values[3]))?,
    ])
}

/// `new COSFloat(float).floatValue()`, through `BigDecimal(String.valueOf
/// (f))`: NaN and the infinities throw `NumberFormatException`, and -0
/// comes back as 0 (a `BigDecimal` has no sign for zero).
pub(crate) fn cos_float(value: f32) -> PdfResult<f32> {
    if !value.is_finite() {
        return Err(PdfError::Runtime(format!(
            "NumberFormatException: Character {value} is neither a decimal digit"
        )));
    }
    Ok(if float_equals(value, 0.0) { 0.0 } else { value })
}
