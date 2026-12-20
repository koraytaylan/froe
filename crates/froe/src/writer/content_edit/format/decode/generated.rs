//! Reading a log of generated values back as pins (`--generated`): JSON
//! lines, each either one `{"path","property","kind","value"}` entry or a
//! whole `--output json` outcome, whose `generated` array is taken in
//! order and whose other members are ignored.

use std::collections::HashSet;
use std::io::BufRead;

mod stream;
use super::super::{MAXIMUM_LINE_BYTES, MAXIMUM_NESTING_DEPTH};
use stream::Stream;

use super::super::json::Json;
use super::super::{Decoded, EditFormatError, FormatProblem, Located};
use super::Fields;
use crate::writer::content_edit::model::is_random_node_name;
use crate::writer::content_edit::session::values::{GeneratedKind, GeneratedValue, parse_now};

/// Reads the generated values of `input`, in order, refusing it at the
/// first invalid line. Each value is checked against what froe can
/// generate for its kind, so a replay never writes what Oak could not
/// have drawn.
pub fn parse_generated(input: impl BufRead) -> Result<Vec<GeneratedValue>, EditFormatError> {
    let mut values = Vec::new();
    let mut input = Stream::new(input);
    for line in 1.. {
        let done = read_line(&mut input, &mut values).map_err(|error| error.on_line(line))?;
        if done {
            break;
        }
        input.offset = 0;
    }
    Ok(values)
}

/// Standalone entries and outcomes may be mixed in one JSONL stream. An
/// outcome is identified by its generated member, in any field order.
fn read_line<R: BufRead>(input: &mut Stream<R>, values: &mut Vec<GeneratedValue>) -> Decoded<bool> {
    input.whitespace()?;
    if !input.eat(b'{')? {
        // Blank JSONL records historically use str::trim, including Unicode
        // whitespace. A non-object line is only accepted when entirely blank.
        return input.blank_line();
    }
    let mut outcome = false;
    let mut entry = Vec::new();
    object_members(input, |input, key| {
        if key == "generated" {
            outcome = true;
            entry.clear();
            generated_array(input, values)
        } else if !outcome {
            entry.push(entry_member(input, key, 1)?);
            Ok(())
        } else {
            skip_value(input, 1)
        }
    })?;
    input.whitespace()?;
    if !outcome {
        if input.offset > MAXIMUM_LINE_BYTES {
            return Err(Located::at("", FormatProblem::LineTooLong));
        }
        values.push(decode_entry(Json::Object(entry), "")?);
    }
    if input.eat(b'\n')? {
        Ok(false)
    } else if input.peek()?.is_none() {
        Ok(true)
    } else {
        Err(input.malformed("trailing content after the value"))
    }
}

fn generated_array<R: BufRead>(
    input: &mut Stream<R>,
    values: &mut Vec<GeneratedValue>,
) -> Decoded<()> {
    if !input.eat(b'[')? {
        return Err(Located::at(
            "generated",
            FormatProblem::WrongShape {
                expected: "an array",
            },
        ));
    }
    input.whitespace()?;
    if input.eat(b']')? {
        return Ok(());
    }
    for index in 0.. {
        let prefix = format!("generated[{index}]");
        if !input.eat(b'{')? {
            return Err(Located::at(
                &prefix,
                FormatProblem::WrongShape {
                    expected: "an object",
                },
            ));
        }
        let mut entry = Vec::new();
        object_members(input, |input, key| {
            entry.push(entry_member(input, key, 3)?);
            Ok(())
        })?;
        values.push(decode_entry(Json::Object(entry), &prefix)?);
        if !input.separator(b']')? {
            break;
        }
    }
    Ok(())
}

/// Only the four entry strings are needed by `decode_entry`. A placeholder
/// retains the existing wrong-shape/unknown-field checks for other values.
fn entry_member<R: BufRead>(
    input: &mut Stream<R>,
    key: String,
    depth: usize,
) -> Decoded<(String, Json)> {
    let value = if matches!(key.as_str(), "path" | "property" | "kind" | "value")
        && input.peek()? == Some(b'"')
    {
        Json::String(input.string(true)?)
    } else {
        skip_value(input, depth)?;
        Json::Null
    };
    Ok((key, value))
}

fn object_members<R: BufRead>(
    input: &mut Stream<R>,
    mut member: impl FnMut(&mut Stream<R>, String) -> Decoded<()>,
) -> Decoded<()> {
    input.whitespace()?;
    if input.eat(b'}')? {
        return Ok(());
    }
    let parent_key_bytes = input.key_bytes;
    let mut keys = HashSet::new();
    loop {
        let key = input.string(true)?;
        // Quotes and a colon are the minimum wire overhead per name.
        // Thus every object accepted by the old line reader still fits.
        input.key_bytes += 3 + key.len();
        if input.key_bytes > MAXIMUM_LINE_BYTES {
            return Err(Located::at("", FormatProblem::LineTooLong));
        }
        if !keys.insert(key.clone()) {
            return Err(Located::at("", FormatProblem::DuplicateKey(key)));
        }
        input.whitespace()?;
        input.expect(b':', "expected ':'")?;
        input.whitespace()?;
        member(input, key)?;
        if !input.separator(b'}')? {
            input.key_bytes = parent_key_bytes;
            return Ok(());
        }
    }
}

fn skip_value<R: BufRead>(input: &mut Stream<R>, depth: usize) -> Decoded<()> {
    if depth > MAXIMUM_NESTING_DEPTH {
        return Err(Located::at("", FormatProblem::TooDeep));
    }
    match input.peek()? {
        Some(b'{') => {
            input.consume(1);
            object_members(input, |input, _| skip_value(input, depth + 1))
        }
        Some(b'[') => {
            input.consume(1);
            input.whitespace()?;
            if input.eat(b']')? {
                return Ok(());
            }
            loop {
                skip_value(input, depth + 1)?;
                if !input.separator(b']')? {
                    return Ok(());
                }
            }
        }
        Some(b'"') => input.string(false).map(|_| ()),
        _ => input.scalar(),
    }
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

#[cfg(test)]
mod tests;
