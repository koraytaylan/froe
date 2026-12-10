//! Reading a log of generated values back as pins (`--generated`): JSON
//! lines, each either one `{"path","property","kind","value"}` entry or a
//! whole `--output json` outcome, whose `generated` array is taken in
//! order and whose other members are ignored.

use std::io::BufRead;

use super::super::json::Json;
use super::super::{Decoded, EditFormatError, FormatProblem, Located};
use super::{Fields, read_lines, wrong_shape};
use crate::writer::content_edit::model::is_random_node_name;
use crate::writer::content_edit::session::values::{GeneratedKind, GeneratedValue, parse_now};

/// Reads the generated values of `input`, in order, refusing it at the
/// first invalid line. Each value is checked against what froe can
/// generate for its kind, so a replay never writes what Oak could not
/// have drawn.
pub fn parse_generated(input: impl BufRead) -> Result<Vec<GeneratedValue>, EditFormatError> {
    let mut values = Vec::new();
    read_lines(input, |json| {
        let Json::Object(entries) = &json else {
            return Err(wrong_shape("", "an object", &json));
        };
        if !entries.iter().any(|(key, _)| key == "generated") {
            values.push(decode_entry(json, "")?);
            return Ok(());
        }
        let mut outcome = Fields::of(json, "")?;
        let Some(Json::Array(items)) = outcome.take("generated") else {
            return Err(Located::at(
                "generated",
                FormatProblem::WrongShape {
                    expected: "an array",
                },
            ));
        };
        for (index, item) in items.into_iter().enumerate() {
            values.push(decode_entry(item, &format!("generated[{index}]"))?);
        }
        Ok(())
    })?;
    Ok(values)
}

/// One `{"path","property","kind","value"}` entry.
fn decode_entry(json: Json, prefix: &str) -> Decoded<GeneratedValue> {
    let mut fields = Fields::of(json, prefix)?;
    let path = fields.path("path")?;
    let property = fields.string("property")?;
    let kind_field = fields.field("kind");
    let kind_name = fields.string("kind")?;
    let kind = GeneratedKind::from_name(&kind_name).ok_or_else(|| {
        Located::at(
            &kind_field,
            FormatProblem::WrongShape {
                expected: "one of identifier, time, user, counter, seed, node-name, salt, \
                           counter-seed, unique-key",
            },
        )
    })?;
    let value_field = fields.field("value");
    let value = fields.string("value")?;
    fields.finish()?;
    if let Some(expected) = misfit(kind, &value) {
        return Err(Located::at(
            &value_field,
            FormatProblem::WrongShape { expected },
        ));
    }
    Ok(GeneratedValue {
        path,
        property,
        kind,
        value,
    })
}

/// What a value of `kind` must be, when `value` is not one.
fn misfit(kind: GeneratedKind, value: &str) -> Option<&'static str> {
    let fits = match kind {
        GeneratedKind::Identifier => is_uuid(value),
        GeneratedKind::Time => parse_now(value).is_some() || value.parse::<i64>().is_ok(),
        GeneratedKind::User => true,
        GeneratedKind::Counter | GeneratedKind::Seed | GeneratedKind::CounterSeed => {
            value.parse::<i64>().is_ok()
        }
        GeneratedKind::NodeName => is_random_node_name(value),
        GeneratedKind::Salt => value.len() == 16 && is_lower_hex(value),
        GeneratedKind::UniqueKey => value.len() == 32 && is_lower_hex(value),
    };
    (!fits).then_some(match kind {
        GeneratedKind::Identifier => "a UUID in lower-case hex (8-4-4-4-12)",
        GeneratedKind::Time => "a JCR date as Oak writes it, or epoch milliseconds",
        GeneratedKind::User => "a string",
        GeneratedKind::Counter | GeneratedKind::Seed | GeneratedKind::CounterSeed => {
            "a 64-bit whole number in decimal"
        }
        GeneratedKind::NodeName => "21 characters of [A-Za-z0-9_-]",
        GeneratedKind::Salt => "16 lower-case hex digits",
        GeneratedKind::UniqueKey => "32 lower-case hex digits",
    })
}

/// Whether `text` is lower-case hex digits only.
fn is_lower_hex(text: &str) -> bool {
    text.bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Whether `text` is a UUID as `UUID.toString` writes one.
fn is_uuid(text: &str) -> bool {
    text.len() == 36
        && text.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte),
        })
}
