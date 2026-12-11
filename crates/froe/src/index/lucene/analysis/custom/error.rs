//! What a custom analyzer raises: Java's exception, as a value.
//!
//! Oak builds every child of a definition's `analyzers` node when it reads
//! the definition, and runs the `default` one on every indexed value. Both
//! steps can throw, and what they throw decides whether Oak's commit goes
//! through, so a failure here is not a froe diagnostic but a faithful
//! account of the exception the image's classes raise: its class, its
//! message and its cause chain, as `Throwable.toString()` prints them.

use std::fmt;

/// Java's `NullPointerException` carries a "helpful" message computed from
/// the failing bytecode since JDK 14. The port reproduces the class, never
/// that text, and says so with this marker instead of a message.
pub(crate) const HELPFUL_NULL_POINTER_MESSAGE: &str = "<helpful NullPointerException message>";

/// The class name under which a factory constructor, whose signature
/// carries only Java exceptions, hands a refusal to the registry, which
/// turns it back into [`AnalysisError::Unsupported`].
const REFUSAL_CLASS: &str = "froe.Unsupported";

/// One Java exception, with the chain of causes under it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JavaException {
    /// The fully qualified class name, such as
    /// `java.lang.IllegalArgumentException`.
    pub class_name: String,
    /// `getMessage()`, which Java leaves `null` for many exceptions. A
    /// message holding an unpaired surrogate is here with U+FFFD in its
    /// place, and exactly in `exact_message`.
    pub message: Option<String>,
    /// `getMessage()` as UTF-16 units, when it is not well-formed UTF-16
    /// (it quotes an unpaired surrogate); `None` otherwise.
    pub exact_message: Option<Box<[u16]>>,
    /// `getCause()`.
    pub cause: Option<Box<JavaException>>,
}

impl JavaException {
    /// An exception of `class_name` with `message` and no cause.
    pub(crate) fn new(class_name: &str, message: impl Into<String>) -> Self {
        Self {
            class_name: class_name.to_owned(),
            message: Some(message.into()),
            exact_message: None,
            cause: None,
        }
    }

    /// An exception of `class_name` whose message is UTF-16 units, which
    /// may hold unpaired surrogates as a Java string can.
    pub(crate) fn with_units(class_name: &str, message: &[u16]) -> Self {
        let exact = String::from_utf16(message)
            .is_err()
            .then(|| Box::<[u16]>::from(message));
        Self {
            class_name: class_name.to_owned(),
            message: Some(String::from_utf16_lossy(message)),
            exact_message: exact,
            cause: None,
        }
    }

    /// `getMessage()` as UTF-16 units, exactly.
    #[must_use]
    pub fn message_units(&self) -> Option<Vec<u16>> {
        self.exact_message
            .as_deref()
            .map(<[u16]>::to_vec)
            .or_else(|| {
                self.message
                    .as_ref()
                    .map(|text| text.encode_utf16().collect())
            })
    }

    /// `toString()` of this link alone, as UTF-16 units: the class name, and
    /// `": "` and the message when there is one.
    #[must_use]
    pub fn link_units(&self) -> Vec<u16> {
        let mut units: Vec<u16> = self.class_name.encode_utf16().collect();
        if let Some(message) = self.message_units() {
            units.extend(": ".encode_utf16());
            units.extend(message);
        }
        units
    }

    /// The chain as [`Display`](fmt::Display) prints it, as exact UTF-16
    /// units.
    #[must_use]
    pub fn to_units(&self) -> Vec<u16> {
        let mut units = Vec::new();
        let mut link = Some(self);
        while let Some(exception) = link {
            if !units.is_empty() {
                units.extend(" | ".encode_utf16());
            }
            units.extend(exception.link_units());
            link = exception.cause.as_deref();
        }
        units
    }

    /// A refusal carried through a constructor's Java-exception channel;
    /// see [`JavaException::into_refusal`].
    pub(crate) fn refusal(reason: String) -> Self {
        Self::new(REFUSAL_CLASS, reason)
    }

    /// The refusal this exception carries, or the exception itself.
    pub(crate) fn into_refusal(self) -> Result<AnalysisError, Self> {
        if self.class_name == REFUSAL_CLASS {
            Ok(AnalysisError::Unsupported(self.message.unwrap_or_default()))
        } else {
            Err(self)
        }
    }

    /// An exception of `class_name` without a message.
    pub(crate) fn without_message(class_name: &str) -> Self {
        Self {
            class_name: class_name.to_owned(),
            message: None,
            exact_message: None,
            cause: None,
        }
    }

    /// The same exception with `cause` under it.
    #[must_use]
    pub(crate) fn caused_by(mut self, cause: Self) -> Self {
        self.cause = Some(Box::new(cause));
        self
    }

    /// `IllegalArgumentException(message)`.
    pub(crate) fn illegal_argument(message: impl Into<String>) -> Self {
        Self::new("java.lang.IllegalArgumentException", message)
    }

    /// `IllegalStateException(message)`.
    pub(crate) fn illegal_state(message: impl Into<String>) -> Self {
        Self::new("java.lang.IllegalStateException", message)
    }

    /// `IOException(message)`.
    pub(crate) fn io(message: impl Into<String>) -> Self {
        Self::new("java.io.IOException", message)
    }

    /// `RuntimeException(message)`.
    pub(crate) fn runtime(message: impl Into<String>) -> Self {
        Self::new("java.lang.RuntimeException", message)
    }

    /// `UnsupportedOperationException(message)`.
    pub(crate) fn unsupported_operation(message: impl Into<String>) -> Self {
        Self::new("java.lang.UnsupportedOperationException", message)
    }

    /// `NumberFormatException(message)`.
    pub(crate) fn number_format(message: impl Into<String>) -> Self {
        Self::new("java.lang.NumberFormatException", message)
    }

    /// `ArrayIndexOutOfBoundsException(message)`.
    pub(crate) fn array_index_out_of_bounds(message: impl Into<String>) -> Self {
        Self::new("java.lang.ArrayIndexOutOfBoundsException", message)
    }

    /// `StringIndexOutOfBoundsException(message)`.
    pub(crate) fn string_index_out_of_bounds(message: impl Into<String>) -> Self {
        Self::new("java.lang.StringIndexOutOfBoundsException", message)
    }

    /// `NullPointerException` with the JVM's helpful message, which the port
    /// marks rather than reproduces.
    pub(crate) fn null_pointer() -> Self {
        Self::new(
            "java.lang.NullPointerException",
            HELPFUL_NULL_POINTER_MESSAGE,
        )
    }

    /// Whether the class is `java.io.IOException` or one of the subclasses
    /// the ported code can raise — what a `catch (IOException e)` catches.
    #[must_use]
    pub fn is_io_exception(&self) -> bool {
        matches!(
            self.class_name.as_str(),
            "java.io.IOException"
                | "java.io.FileNotFoundException"
                | "java.net.MalformedURLException"
                | "com.sun.org.apache.xerces.internal.util.URI$MalformedURIException"
                | "java.io.UnsupportedEncodingException"
                | "java.nio.charset.CharacterCodingException"
                | "java.nio.charset.MalformedInputException"
                | "java.nio.charset.UnmappableCharacterException"
        )
    }

    /// Whether `catch (Exception e)` would catch it, which every exception
    /// the port raises satisfies except `Error`s.
    #[must_use]
    pub fn is_checked_or_runtime(&self) -> bool {
        !self.class_name.ends_with("Error")
    }
}

impl fmt::Display for JavaException {
    /// `Throwable.toString()` for each link of the chain, joined by ` | `.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut link = Some(self);
        let mut first = true;
        while let Some(exception) = link {
            if !first {
                formatter.write_str(" | ")?;
            }
            first = false;
            formatter.write_str(&exception.class_name)?;
            if let Some(message) = &exception.message {
                write!(formatter, ": {message}")?;
            }
            link = exception.cause.as_deref();
        }
        Ok(())
    }
}

impl std::error::Error for JavaException {}

/// Why a custom analyzer could not be built or run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnalysisError {
    /// What Oak's Java code throws, which a caller treats exactly as Oak
    /// treats that exception.
    Java(JavaException),
    /// A configuration whose outcome in the image depends on the consumer
    /// JVM or deployment rather than on the definition and the content —
    /// the heap, the thread stack, the deployment's files, the JVM's
    /// history. The caller refuses it by name (`R-analysis-undecidable`,
    /// or `R-hyphenation-xml` for a hyphenation grammar's XML).
    Unsupported(String),
    /// The same, with the decided cause named by the type the Tika
    /// parsers use (`crate::tika::Undecidable`); the text is the refusal's
    /// whole description, shown as [`AnalysisError::Unsupported`]'s is.
    Undecidable(crate::tika::Undecidable, String),
}

impl From<JavaException> for AnalysisError {
    fn from(exception: JavaException) -> Self {
        Self::Java(exception)
    }
}

impl fmt::Display for AnalysisError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Java(exception) => write!(formatter, "{exception}"),
            Self::Unsupported(what) | Self::Undecidable(_, what) => {
                write!(
                    formatter,
                    "decided by the consumer JVM or deployment: {what}"
                )
            }
        }
    }
}

impl std::error::Error for AnalysisError {}

/// A result whose failure is an [`AnalysisError`].
pub(crate) type AnalysisResult<Value> = Result<Value, AnalysisError>;
