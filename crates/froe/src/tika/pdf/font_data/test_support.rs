//! Reading the vectors in `tests/fixtures/tika/pdf-font-data/`.

use super::super::cos::PdfError;

/// A string field: `-` is Java's `null`; `=` starts the UTF-16 units,
/// printable ASCII as itself and anything else as `\uXXXX`.
pub(super) fn units(field: &str) -> Option<Vec<u16>> {
    let text = field.strip_prefix('=')?;
    let mut units = Vec::new();
    let mut rest = text;
    while let Some(character) = rest.chars().next() {
        if let Some(escaped) = rest.strip_prefix("\\u") {
            units.push(u16::from_str_radix(&escaped[..4], 16).unwrap());
            rest = &escaped[4..];
        } else {
            units.push(character as u16);
            rest = &rest[1..];
        }
    }
    Some(units)
}

/// A string field as Rust text (the vectors never hold lone surrogates
/// where this is used).
pub(super) fn text(field: &str) -> Option<String> {
    units(field).map(|units| String::from_utf16(&units).unwrap())
}

/// A hex field (`-` for empty).
pub(super) fn bytes(field: &str) -> Vec<u8> {
    if field == "-" {
        return Vec::new();
    }
    (0..field.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&field[index..index + 2], 16).unwrap())
        .collect()
}

/// Checks a port error against an `error <Io|Runtime> <detail>` line: an
/// `IOException`'s message (unless it shows a Java map, whose order the
/// port does not reproduce) or a runtime exception's class.
pub(super) fn check_error(error: &PdfError, line: &str, context: &str) {
    let fields: Vec<&str> = line.split(' ').collect();
    match (fields[1], error) {
        ("Io", PdfError::Io(message)) => {
            let expected = text(fields[2]).unwrap();
            if !expected.contains('{') {
                assert_eq!(message, &expected, "{context}");
            }
        }
        ("Runtime", PdfError::Runtime(message)) => {
            assert!(
                message.starts_with(fields[2]),
                "{context}: {message} is not {}",
                fields[2]
            );
        }
        _ => panic!("{context}: {error:?} is not {line}"),
    }
}
