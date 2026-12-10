//! The `NumberFormatException` a refused conversion throws.

use std::fmt;

/// A `java.lang.NumberFormatException`, as a value: what `getMessage()`
/// returns, as UTF-16 units (it quotes the refused text, which may hold
/// unpaired surrogates), or `None` where Java leaves the message `null`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NumberFormatError {
    message: Option<Vec<u16>>,
}

impl NumberFormatError {
    /// The fully qualified class name Java throws.
    pub const CLASS_NAME: &'static str = "java.lang.NumberFormatException";

    /// An exception whose message is `text`.
    pub(crate) fn new(text: &str) -> Self {
        Self {
            message: Some(text.encode_utf16().collect()),
        }
    }

    /// An exception whose message is `units`.
    pub(crate) fn from_units(units: Vec<u16>) -> Self {
        Self {
            message: Some(units),
        }
    }

    /// An exception with a `null` message.
    pub(crate) fn without_message() -> Self {
        Self { message: None }
    }

    /// `For input string: "<text>"`, then ` under radix <radix>` unless the
    /// radix is 10: the message of the integer and floating parsers.
    pub(crate) fn for_input(text: &[u16], radix: Option<i32>) -> Self {
        let mut message: Vec<u16> = "For input string: \"".encode_utf16().collect();
        message.extend_from_slice(text);
        message.push(u16::from(b'"'));
        if let Some(radix) = radix.filter(|&radix| radix != 10) {
            message.extend(format!(" under radix {radix}").encode_utf16());
        }
        Self::from_units(message)
    }

    /// `getMessage()` as UTF-16 units, exactly; `None` for a `null` message.
    #[must_use]
    pub fn message_units(&self) -> Option<&[u16]> {
        self.message.as_deref()
    }

    /// `getMessage()` as Rust text, an unpaired surrogate becoming U+FFFD;
    /// `None` for a `null` message.
    #[must_use]
    pub fn message(&self) -> Option<String> {
        self.message.as_deref().map(String::from_utf16_lossy)
    }
}

impl fmt::Display for NumberFormatError {
    /// `Throwable.toString()`: the class name, then `": "` and the message
    /// when there is one.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(Self::CLASS_NAME)?;
        match self.message() {
            Some(message) => write!(formatter, ": {message}"),
            None => Ok(()),
        }
    }
}

impl std::error::Error for NumberFormatError {}
