//! The JSON-lines edit format: parsing into the model and printing back.
//!
//! One operation per line; blank lines are skipped. Every property value
//! names its JCR type: `{"type":"Long","value":3}` for a single value,
//! `{"type":"String","values":["a","b"]}` for a multi-valued property.
//! LONG values are JSON integers, DOUBLE values JSON numbers or the strings
//! `"NaN"`, `"Infinity"` and `"-Infinity"`, BOOLEAN values JSON booleans,
//! BINARY values objects (`{"file":…}`, `{"base64":…}`,
//! `{"record":…,"length":…}` or `{"external":…}`), and every other type a
//! JSON string. Unknown fields, duplicate keys and values of the wrong
//! shape are refused rather than ignored: a misspelled field must not
//! silently drop a constraint.
//!
//! The reader is hand-written for the reason `definitions_json_reader`
//! gives — the grammar is small and a dependency would have to pull its
//! weight — and bounded the same way: a line's length and nesting depth
//! are checked before anything proportional to them is allocated.

use std::fmt;

use super::model::ValueProblem;

mod decode;
mod json;
mod print;

pub use decode::{parse_batch, parse_generated, parse_node_spec, parse_operation, parse_property};
pub(super) use print::{
    encoded_key_bytes, encoded_names_bytes, encoded_property_bytes, encoded_string_bytes,
};
pub use print::{print_node_spec, print_operation, print_property};

/// The longest line the parser reads: room for an inline base64 binary of
/// a few tens of mebibytes; larger content belongs in a `file` source.
pub const MAXIMUM_LINE_BYTES: usize = 64 * 1024 * 1024;

/// How deeply a line's JSON may nest. Each level of an `add-node`'s
/// children costs two levels of JSON.
pub const MAXIMUM_NESTING_DEPTH: usize = 256;

/// What was wrong with an edit.
#[derive(Clone, PartialEq, Debug)]
pub enum FormatProblem {
    /// The line is not JSON.
    MalformedJson {
        /// The byte offset within the line.
        offset: usize,
        /// What the parser expected.
        details: &'static str,
    },
    /// The line exceeds [`MAXIMUM_LINE_BYTES`].
    LineTooLong,
    /// The line nests deeper than [`MAXIMUM_NESTING_DEPTH`].
    TooDeep,
    /// The line is not valid UTF-8.
    NotUtf8,
    /// The input could not be read.
    Unreadable {
        /// The input/output error's description.
        details: String,
    },
    /// A JSON object repeats a key.
    DuplicateKey(String),
    /// A required field is missing.
    MissingField,
    /// A field this operation does not take.
    UnknownField,
    /// A field holds the wrong kind of JSON value.
    WrongShape {
        /// What the field must hold.
        expected: &'static str,
    },
    /// The `op` names no operation.
    UnknownOperation(String),
    /// The `type` names no JCR property type.
    UnknownType(String),
    /// A path was refused.
    InvalidPath(super::model::PathProblem),
    /// A name was refused.
    InvalidName {
        /// The name.
        name: String,
        /// Why.
        reason: &'static str,
    },
    /// A value was refused.
    InvalidValue(ValueProblem),
    /// `jcr:primaryType` or `jcr:mixinTypes` among `properties`.
    ReservedProperty(String),
    /// A `test` carries no condition or more than one.
    AmbiguousCondition,
}

impl fmt::Display for FormatProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MalformedJson { offset, details } => {
                write!(formatter, "malformed JSON at byte {offset}: {details}")
            }
            Self::LineTooLong => write!(formatter, "longer than {MAXIMUM_LINE_BYTES} bytes"),
            Self::TooDeep => write!(formatter, "nested deeper than {MAXIMUM_NESTING_DEPTH}"),
            Self::NotUtf8 => formatter.write_str("not valid UTF-8"),
            Self::Unreadable { details } => {
                write!(formatter, "the input could not be read: {details}")
            }
            Self::DuplicateKey(key) => write!(formatter, "the key {key:?} appears twice"),
            Self::MissingField => formatter.write_str("required but missing"),
            Self::UnknownField => formatter.write_str("not a field this operation takes"),
            Self::WrongShape { expected } => write!(formatter, "must be {expected}"),
            Self::UnknownOperation(name) => write!(formatter, "{name:?} is not an operation"),
            Self::UnknownType(name) => write!(formatter, "{name:?} is not a JCR property type"),
            Self::InvalidPath(problem) => write!(formatter, "invalid path: {problem}"),
            Self::InvalidName { name, reason } => write!(formatter, "the name {name:?} {reason}"),
            Self::InvalidValue(problem) => problem.fmt(formatter),
            Self::ReservedProperty(name) => write!(
                formatter,
                "{name} is carried by its own field (primaryType, mixins), not as a property"
            ),
            Self::AmbiguousCondition => formatter
                .write_str("a test takes exactly one of exists, equals, absent (with property)"),
        }
    }
}

/// An edit the format refused: where, and why.
#[derive(Clone, PartialEq, Debug)]
pub struct EditFormatError {
    /// The 1-based line number, or 0 when parsing a lone value.
    pub line: usize,
    /// The dotted path of the offending field, empty for the whole line.
    pub field: String,
    /// What was wrong.
    pub problem: FormatProblem,
}

impl fmt::Display for EditFormatError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line > 0 {
            write!(formatter, "line {}: ", self.line)?;
        }
        if !self.field.is_empty() {
            write!(formatter, "{}: ", self.field)?;
        }
        self.problem.fmt(formatter)
    }
}

impl std::error::Error for EditFormatError {}

/// A problem located by field, before the line number is known.
#[derive(Debug)]
struct Located {
    field: String,
    problem: FormatProblem,
}

impl Located {
    fn at(field: &str, problem: FormatProblem) -> Self {
        Self {
            field: field.to_owned(),
            problem,
        }
    }

    fn on_line(self, line: usize) -> EditFormatError {
        EditFormatError {
            line,
            field: self.field,
            problem: self.problem,
        }
    }
}

type Decoded<Value> = Result<Value, Located>;

#[cfg(test)]
mod tests;
