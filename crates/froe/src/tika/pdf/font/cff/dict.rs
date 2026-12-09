//! `CFFParser`'s DICT reading (`readDictData`, `readEntry`, the integer
//! and real operands) and `CFFOperator`'s names, with `INDEX` reading.

use std::collections::HashMap;

use super::input::Input;
use crate::tika::pdf::cos::{PdfError, PdfResult};
use crate::tika::pdf::font::charstring::Number;

/// `CFFOperator.getOperator(key)`'s name (Top DICT and Private DICT
/// operators share one table).
fn operator_name(first: i32, second: Option<i32>) -> Option<&'static str> {
    Some(match (first, second) {
        (0, None) => "version",
        (1, None) => "Notice",
        (2, None) => "FullName",
        (3, None) => "FamilyName",
        (4, None) => "Weight",
        (5, None) => "FontBBox",
        (6, None) => "BlueValues",
        (7, None) => "OtherBlues",
        (8, None) => "FamilyBlues",
        (9, None) => "FamilyOtherBlues",
        (10, None) => "StdHW",
        (11, None) => "StdVW",
        (13, None) => "UniqueID",
        (14, None) => "XUID",
        (15, None) => "charset",
        (16, None) => "Encoding",
        (17, None) => "CharStrings",
        (18, None) => "Private",
        (19, None) => "Subrs",
        (20, None) => "defaultWidthX",
        (21, None) => "nominalWidthX",
        (12, Some(second)) => return escaped_operator_name(second),
        _ => return None,
    })
}

/// The name of an escaped (`12 x`) operator.
fn escaped_operator_name(second: i32) -> Option<&'static str> {
    Some(match second {
        0 => "Copyright",
        1 => "isFixedPitch",
        2 => "ItalicAngle",
        3 => "UnderlinePosition",
        4 => "UnderlineThickness",
        5 => "PaintType",
        6 => "CharstringType",
        7 => "FontMatrix",
        8 => "StrokeWidth",
        9 => "BlueScale",
        10 => "BlueShift",
        11 => "BlueFuzz",
        12 => "StemSnapH",
        13 => "StemSnapV",
        14 => "ForceBold",
        15 => "LanguageGroup",
        16 => "ExpansionFactor",
        17 => "initialRandomSeed",
        20 => "SyntheticBase",
        21 => "PostScript",
        22 => "BaseFontName",
        23 => "BaseFontBlend",
        30 => "ROS",
        31 => "CIDFontVersion",
        32 => "CIDFontRevision",
        33 => "CIDFontType",
        34 => "CIDCount",
        35 => "UIDBase",
        36 => "FDArray",
        37 => "FDSelect",
        38 => "FontName",
        _ => return None,
    })
}

/// A `DictData`: the last entry of each known operator.
#[derive(Debug, Default)]
pub(super) struct Dict {
    /// `entries`: operator name → operands.
    entries: HashMap<&'static str, Vec<Number>>,
}

impl Dict {
    /// `getEntry(name)`'s operands.
    pub(super) fn entry(&self, name: &str) -> Option<&[Number]> {
        self.entries.get(name).map(Vec::as_slice)
    }

    /// `getNumber(name, null)`: the first operand of a non-empty entry.
    pub(super) fn number(&self, name: &str) -> Option<Number> {
        self.entry(name)
            .and_then(|operands| operands.first().copied())
    }

    /// `getArray(name, null)`: a non-empty entry's operands.
    pub(super) fn array(&self, name: &str) -> Option<Vec<Number>> {
        self.entry(name)
            .filter(|operands| !operands.is_empty())
            .map(<[Number]>::to_vec)
    }

    /// The first operand's `intValue()` of an entry with operands.
    pub(super) fn first_int(&self, name: &str) -> Option<i32> {
        self.number(name).map(Number::int_value)
    }
}

/// `readDictData(input)`: entries until the end of the input.
pub(super) fn read_dict(input: &mut Input<'_>) -> PdfResult<Dict> {
    let mut dict = Dict::default();
    while input.has_remaining() {
        read_entry(input, &mut dict)?;
    }
    Ok(dict)
}

/// `readDictData(input, dictSize)`: entries until the position passes
/// `dictSize` bytes on.
pub(super) fn read_dict_sized(input: &mut Input<'_>, size: i32) -> PdfResult<Dict> {
    let mut dict = Dict::default();
    let end = input.position().wrapping_add(size);
    while input.position() < end {
        read_entry(input, &mut dict)?;
    }
    Ok(dict)
}

/// `readEntry` and `DictData.add`: operands up to an operator; an
/// unknown operator's entry is dropped.
fn read_entry(input: &mut Input<'_>, dict: &mut Dict) -> PdfResult<()> {
    let mut operands = Vec::new();
    loop {
        let first = input.read_unsigned_byte()?;
        match first {
            0..=21 => {
                let second = if first == 12 {
                    Some(input.read_unsigned_byte()?)
                } else {
                    None
                };
                if let Some(name) = operator_name(first, second) {
                    dict.entries.insert(name, operands);
                }
                return Ok(());
            }
            28 | 29 | 32..=254 => operands.push(Number::Integer(read_integer(input, first)?)),
            30 => operands.push(Number::Double(read_real(input)?)),
            _ => {
                return Err(PdfError::Io(format!("invalid DICT data b0 byte: {first}")));
            }
        }
    }
}

/// `readIntegerNumber(input, b0)`.
fn read_integer(input: &mut Input<'_>, first: i32) -> PdfResult<i32> {
    Ok(match first {
        28 => i32::from(input.read_short()?),
        29 => input.read_int()?,
        32..=246 => first - 139,
        247..=250 => (first - 247) * 256 + input.read_unsigned_byte()? + 108,
        _ => -(first - 251) * 256 - input.read_unsigned_byte()? - 108,
    })
}

/// `readRealNumber(input)`: nibbles up to (and including the rest of the
/// byte of) the `f` nibble, parsed by `Double.valueOf`.
fn read_real(input: &mut Input<'_>) -> PdfResult<f64> {
    let mut text = String::new();
    let mut done = false;
    let mut exponent_missing = false;
    let mut has_exponent = false;
    while !done {
        let byte = input.read_unsigned_byte()?;
        for nibble in [byte / 16, byte % 16] {
            match nibble {
                0..=9 => {
                    text.push(char::from(b'0' + nibble as u8));
                    exponent_missing = false;
                }
                0xa => text.push('.'),
                0xb | 0xc if !has_exponent => {
                    text.push_str(if nibble == 0xb { "E" } else { "E-" });
                    exponent_missing = true;
                    has_exponent = true;
                }
                0xe => text.push('-'),
                0xf => done = true,
                _ => {}
            }
        }
    }
    if exponent_missing {
        text.push('0');
    }
    if text.is_empty() {
        return Ok(0.0);
    }
    parse_java_double(&text).ok_or_else(|| {
        PdfError::Io(format!(
            "NumberFormatException: For input string: \"{text}\""
        ))
    })
}

/// `Double.valueOf` over the characters a real operand can hold (digits,
/// `.`, `E`, `-`): Java's grammar wants digits before an exponent and at
/// most one sign at the start of the mantissa and of the exponent.
fn parse_java_double(text: &str) -> Option<f64> {
    let (mantissa, exponent) = match text.split_once('E') {
        Some((mantissa, exponent)) => (mantissa, Some(exponent)),
        None => (text, None),
    };
    let digits = mantissa.strip_prefix('-').unwrap_or(mantissa);
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    let decimal = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
    if !decimal(whole) || !decimal(fraction) || (whole.is_empty() && fraction.is_empty()) {
        return None;
    }
    if let Some(exponent) = exponent {
        let exponent_digits = exponent.strip_prefix('-').unwrap_or(exponent);
        if exponent_digits.is_empty() || !decimal(exponent_digits) {
            return None;
        }
    }
    text.parse().ok()
}

/// `readIndexDataOffsets`: `None` for an empty `INDEX`.
fn read_offsets(input: &mut Input<'_>) -> PdfResult<Option<Vec<i32>>> {
    let count = input.read_unsigned_short()?;
    if count == 0 {
        return Ok(None);
    }
    let size = input.read_offset_size()?;
    let mut offsets = Vec::new();
    for _ in 0..=count {
        let offset = input.read_offset(size)?;
        if offset > input.length() {
            return Err(PdfError::Io(format!(
                "illegal offset value {offset} in CFF font"
            )));
        }
        offsets.push(offset);
    }
    Ok(Some(offsets))
}

/// `readIndexData`: the `INDEX`'s items (`None` when empty).
pub(super) fn read_index(input: &mut Input<'_>) -> PdfResult<Option<Vec<Vec<u8>>>> {
    let Some(offsets) = read_offsets(input)? else {
        return Ok(None);
    };
    let mut items = Vec::new();
    for pair in offsets.windows(2) {
        items.push(input.read_bytes(pair[1].wrapping_sub(pair[0]))?.to_vec());
    }
    Ok(Some(items))
}

/// `readStringIndexData`: the items as ISO-8859-1 strings (a negative
/// length is an `IOException` of its own).
pub(super) fn read_string_index(input: &mut Input<'_>) -> PdfResult<Option<Vec<String>>> {
    let Some(offsets) = read_offsets(input)? else {
        return Ok(None);
    };
    let mut items = Vec::new();
    for pair in offsets.windows(2) {
        let length = pair[1].wrapping_sub(pair[0]);
        if length < 0 {
            return Err(PdfError::Io(format!(
                "Negative index data length + {length}"
            )));
        }
        items.push(latin1(input.read_bytes(length)?));
    }
    Ok(Some(items))
}

/// `new String(bytes, ISO_8859_1)`.
pub(super) fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&byte| char::from(byte)).collect()
}

#[cfg(test)]
mod tests {
    use super::{parse_java_double, read_real};
    use crate::tika::pdf::font::cff::input::Input;

    #[test]
    fn reals_follow_double_value_of() {
        assert_eq!(parse_java_double("1."), Some(1.0));
        assert_eq!(parse_java_double(".5E-3"), Some(0.0005));
        assert_eq!(parse_java_double("-.5"), Some(-0.5));
        assert_eq!(parse_java_double("E5"), None);
        assert_eq!(parse_java_double("1-2"), None);
        assert_eq!(parse_java_double("."), None);
        assert_eq!(parse_java_double("1E-"), None);
        // 0xa2 0x5f: "." "2" "5" then the end, -2.25 as e2 a2 5f.
        let mut input = Input::new(&[0xe2, 0xa2, 0x5f]);
        assert_eq!(
            read_real(&mut input).unwrap().to_bits(),
            (-2.25_f64).to_bits()
        );
        // The nibble after `f` still counts.
        let mut input = Input::new(&[0x1f, 0x00]);
        assert!(read_real(&mut input).is_ok());
        let mut input = Input::new(&[0xf3]);
        assert_eq!(read_real(&mut input).unwrap().to_bits(), 3.0_f64.to_bits());
    }
}
