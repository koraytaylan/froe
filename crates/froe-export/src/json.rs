//! JSON encoding of property values, without a serialization dependency.
//!
//! The values are simple enough that direct encoding is both smaller and
//! faster than a generic serializer. These helpers are public because
//! consumers rendering property values outside a full export — the
//! command line's node and tree displays, for example — must emit the
//! exact same JSON forms.

use std::fmt::{self, Display, Formatter, Write};

use froe::content::value::BinaryValue;
use froe::content::{PropertyValue, PropertyValues};

/// Appends `text` to `buffer` as a JSON string literal with escaping.
/// C1 controls, DEL, and Unicode bidirectional format characters are
/// escaped too — JSON permits them literally, but terminals interpret
/// C1 bytes as control sequences and bidi overrides can visually
/// reorder surrounding text.
pub fn append_json_string(buffer: &mut String, text: &str) {
    let _ = write!(buffer, "{}", JsonString(text));
}

/// Writes borrowed runs of unescaped text without copying or allocating
/// for the escaped representation, even when the caller is an I/O writer.
pub(crate) struct JsonString<'a>(pub(crate) &'a str);

impl Display for JsonString<'_> {
    fn fmt(&self, output: &mut Formatter<'_>) -> fmt::Result {
        output.write_char('"')?;
        let mut start = 0;
        for (index, character) in self.0.char_indices() {
            let escape = match character {
                '"' => "\\\"",
                '\\' => "\\\\",
                '\n' => "\\n",
                '\r' => "\\r",
                '\t' => "\\t",
                control if control.is_control() || is_bidi_format_char(control) => {
                    output.write_str(&self.0[start..index])?;
                    write!(output, "\\u{:04x}", control as u32)?;
                    start = index + character.len_utf8();
                    continue;
                }
                _ => continue,
            };
            output.write_str(&self.0[start..index])?;
            output.write_str(escape)?;
            start = index + character.len_utf8();
        }
        output.write_str(&self.0[start..])?;
        output.write_char('"')
    }
}

fn is_bidi_format_char(character: char) -> bool {
    matches!(
        character,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// Appends one property value as JSON: strings as strings, longs and
/// finite doubles as numbers, booleans as booleans, binaries as objects
/// describing their length or external identifier.
pub fn append_json_value(buffer: &mut String, value: &PropertyValue) {
    let _ = write!(buffer, "{}", JsonValue(value));
}

struct JsonValue<'a>(&'a PropertyValue);

impl Display for JsonValue<'_> {
    fn fmt(&self, output: &mut Formatter<'_>) -> fmt::Result {
        match self.0 {
            PropertyValue::String(text)
            | PropertyValue::Date(text)
            | PropertyValue::Name(text)
            | PropertyValue::Path(text)
            | PropertyValue::Reference(text)
            | PropertyValue::WeakReference(text)
            | PropertyValue::Uri(text)
            | PropertyValue::Decimal(text) => JsonString(text).fmt(output),
            PropertyValue::Long(number) => write!(output, "{number}"),
            PropertyValue::Double(number) if number.is_finite() => write!(output, "{number}"),
            // JSON has no NaN or infinity. Use the Java spellings as strings.
            PropertyValue::Double(number) => JsonString(if number.is_nan() {
                "NaN"
            } else if number.is_sign_positive() {
                "Infinity"
            } else {
                "-Infinity"
            })
            .fmt(output),
            PropertyValue::Boolean(truth) => write!(output, "{truth}"),
            PropertyValue::Binary(BinaryValue::Inline { length, .. }) => {
                write!(output, "{{\"binary_length\":{length}}}")
            }
            PropertyValue::Binary(BinaryValue::External { blob_identifier }) => {
                write!(
                    output,
                    "{{\"binary_reference\":{}}}",
                    JsonString(blob_identifier)
                )
            }
        }
    }
}

/// Appends a property's value or value array.
pub fn append_json_values(buffer: &mut String, values: &PropertyValues) {
    let _ = write!(buffer, "{}", JsonValues(values));
}

pub(crate) struct JsonValues<'a>(pub(crate) &'a PropertyValues);

impl Display for JsonValues<'_> {
    fn fmt(&self, output: &mut Formatter<'_>) -> fmt::Result {
        match self.0 {
            PropertyValues::Single(value) => JsonValue(value).fmt(output),
            PropertyValues::Multiple(values) => {
                output.write_char('[')?;
                for (position, value) in values.iter().enumerate() {
                    if position > 0 {
                        output.write_char(',')?;
                    }
                    JsonValue(value).fmt(output)?;
                }
                output.write_char(']')
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{append_json_string, append_json_value};
    use froe::content::PropertyValue;

    #[test]
    fn escapes_json_strings() {
        let mut buffer = String::new();
        append_json_string(&mut buffer, "say \"hi\"\n\tback\\slash\u{1}");
        assert_eq!(buffer, "\"say \\\"hi\\\"\\n\\tback\\\\slash\\u0001\"");
    }

    #[test]
    fn escapes_unicode_bidi_format_characters() {
        let mut buffer = String::new();
        append_json_string(
            &mut buffer,
            "a\u{061C}\u{200E}\u{200F}\u{202A}\u{202B}\u{202C}\u{202D}\u{202E}\u{2066}\u{2067}\u{2068}\u{2069}b",
        );
        assert_eq!(
            buffer,
            r#""a\u061c\u200e\u200f\u202a\u202b\u202c\u202d\u202e\u2066\u2067\u2068\u2069b""#
        );
    }

    #[test]
    fn spells_non_finite_doubles_like_java() {
        let mut buffer = String::new();
        append_json_value(&mut buffer, &PropertyValue::Double(f64::NAN));
        buffer.push(' ');
        append_json_value(&mut buffer, &PropertyValue::Double(f64::INFINITY));
        buffer.push(' ');
        append_json_value(&mut buffer, &PropertyValue::Double(f64::NEG_INFINITY));
        assert_eq!(buffer, "\"NaN\" \"Infinity\" \"-Infinity\"");
    }
}
