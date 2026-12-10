//! `Integer.parseInt(text, 0, text.length(), 10)`, the `CharSequence`
//! overload `java.net.URL` parses a port with, and its
//! `NumberFormatException` messages.
//!
//! Spec: `docs/clean-room/spec-java-net-uri-url.md` §3; reference: the
//! Javadoc of `Integer.parseInt(CharSequence, int, int, int)`. Probe
//! corpus: `tests/fixtures/clean-room/wp12-java-net/parse-int.tsv.gz`.
//! Written clean-room; no JDK or prior-port source consulted.

use crate::java_number::decimal_digit;

/// The `NumberFormatException` a failed parse throws.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct IntegerError {
    /// Its message.
    pub(crate) message: Vec<u16>,
}

fn error_at(index: usize, text: &[u16]) -> IntegerError {
    let mut message: Vec<u16> = format!("Error at index {index} in: \"")
        .encode_utf16()
        .collect();
    message.extend_from_slice(text);
    message.push(u16::from(b'"'));
    IntegerError { message }
}

/// Parses `text` as a decimal `int`: an optional `+` or `-`, then one or
/// more Unicode decimal digits. A failure names the index of the unit that
/// failed (the first non-digit, the digit that overflows, or the end after
/// a lone sign); the empty text is `For input string: ""`.
pub(crate) fn parse_int(text: &[u16]) -> Result<i32, IntegerError> {
    if text.is_empty() {
        return Err(IntegerError {
            message: "For input string: \"\"".encode_utf16().collect(),
        });
    }
    let negative = text[0] == u16::from(b'-');
    let signed = negative || text[0] == u16::from(b'+');
    let start = usize::from(signed);
    if start == text.len() {
        return Err(error_at(start, text));
    }
    let limit: i64 = if negative {
        i64::from(i32::MAX) + 1
    } else {
        i64::from(i32::MAX)
    };
    let mut value: i64 = 0;
    for (index, &unit) in text.iter().enumerate().skip(start) {
        let digit = decimal_digit(unit).ok_or_else(|| error_at(index, text))?;
        value = value * 10 + i64::from(digit);
        if value > limit {
            return Err(error_at(index, text));
        }
    }
    let value = if negative { -value } else { value };
    i32::try_from(value).map_err(|_| error_at(text.len(), text))
}
