//! Decoding parsed JSON into the edit model.

use std::io::BufRead;
use std::path::PathBuf;

mod access_control;
mod generated;
mod registration;
mod users;
mod version;

pub use generated::parse_generated;

use super::json::{Json, parse_json};
use super::{Decoded, EditFormatError, FormatProblem, Located, MAXIMUM_LINE_BYTES};
use crate::content::property::PropertyType;
use crate::journal::parse_record_identifier_text;
use crate::writer::content_edit::model::{
    BinarySource, Condition, ContentPath, NodeSpec, Operation, TypedProperty, TypedValue,
    ValueProblem, validate_item_name,
};

fn join(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_owned()
    } else {
        format!("{prefix}.{name}")
    }
}

/// An object's fields, consumed one by one so that whatever is left over
/// is an unknown field.
struct Fields {
    prefix: String,
    entries: Vec<(String, Json)>,
}

impl Fields {
    fn of(value: Json, prefix: &str) -> Decoded<Self> {
        match value {
            Json::Object(entries) => Ok(Self {
                prefix: prefix.to_owned(),
                entries,
            }),
            other => Err(wrong_shape(prefix, "an object", &other)),
        }
    }

    fn field(&self, name: &str) -> String {
        join(&self.prefix, name)
    }

    fn take(&mut self, name: &str) -> Option<Json> {
        let position = self.entries.iter().position(|(key, _)| key == name)?;
        Some(self.entries.remove(position).1)
    }

    fn require(&mut self, name: &str) -> Decoded<Json> {
        self.take(name)
            .ok_or_else(|| Located::at(&self.field(name), FormatProblem::MissingField))
    }

    fn string(&mut self, name: &str) -> Decoded<String> {
        let field = self.field(name);
        match self.require(name)? {
            Json::String(text) => Ok(text),
            other => Err(wrong_shape(&field, "a string", &other)),
        }
    }

    fn path(&mut self, name: &str) -> Decoded<ContentPath> {
        let field = self.field(name);
        let text = self.string(name)?;
        ContentPath::parse(&text)
            .map_err(|problem| Located::at(&field, FormatProblem::InvalidPath(problem)))
    }

    fn item_name(&mut self, name: &str) -> Decoded<String> {
        let field = self.field(name);
        let text = self.string(name)?;
        checked_name(&field, text)
    }

    fn finish(self) -> Decoded<()> {
        match self.entries.first() {
            Some((key, _)) => Err(Located::at(
                &join(&self.prefix, key),
                FormatProblem::UnknownField,
            )),
            None => Ok(()),
        }
    }
}

fn wrong_shape(field: &str, expected: &'static str, _found: &Json) -> Located {
    Located::at(field, FormatProblem::WrongShape { expected })
}

fn checked_name(field: &str, name: String) -> Decoded<String> {
    match validate_item_name(&name) {
        Ok(()) => Ok(name),
        Err(reason) => Err(Located::at(
            field,
            FormatProblem::InvalidName { name, reason },
        )),
    }
}

fn name_list(field: &str, value: Json) -> Decoded<Vec<String>> {
    let Json::Array(items) = value else {
        return Err(wrong_shape(field, "an array of names", &value));
    };
    let mut names = Vec::with_capacity(items.len());
    for (index, item) in items.into_iter().enumerate() {
        let item_field = format!("{field}[{index}]");
        let Json::String(name) = item else {
            return Err(wrong_shape(&item_field, "a string", &item));
        };
        names.push(checked_name(&item_field, name)?);
    }
    Ok(names)
}

fn property_type_named(field: &str, name: &str) -> Decoded<PropertyType> {
    (1..=12)
        .filter_map(PropertyType::from_tag)
        .find(|candidate| candidate.jcr_name() == name)
        .ok_or_else(|| Located::at(field, FormatProblem::UnknownType(name.to_owned())))
}

fn invalid_value(field: &str, problem: ValueProblem) -> Located {
    Located::at(field, FormatProblem::InvalidValue(problem))
}

fn unparseable(field: &str, property_type: PropertyType, details: &'static str) -> Located {
    invalid_value(
        field,
        ValueProblem::Unparseable {
            property_type,
            details,
        },
    )
}

fn decode_long(field: &str, value: &Json) -> Decoded<TypedValue> {
    match value {
        Json::Number(text) => text
            .parse::<i64>()
            .map(TypedValue::Long)
            .map_err(|_| unparseable(field, PropertyType::Long, "not an integer within 64 bits")),
        other => Err(wrong_shape(field, "an integer", other)),
    }
}

fn decode_double(field: &str, value: &Json) -> Decoded<TypedValue> {
    let number = match value {
        Json::Number(text) => text.parse::<f64>().ok().filter(|number| number.is_finite()),
        Json::String(text) => match text.as_str() {
            "NaN" => Some(f64::NAN),
            "Infinity" => Some(f64::INFINITY),
            "-Infinity" => Some(f64::NEG_INFINITY),
            _ => None,
        },
        other => {
            return Err(wrong_shape(
                field,
                "a number or NaN/Infinity/-Infinity",
                other,
            ));
        }
    };
    number
        .map(TypedValue::Double)
        .ok_or_else(|| unparseable(field, PropertyType::Double, "not a double"))
}

fn decode_binary(field: &str, value: Json) -> Decoded<TypedValue> {
    let mut fields = Fields::of(value, field)?;
    let source = if let Some(path) = fields.take("file") {
        let Json::String(path) = path else {
            return Err(wrong_shape(&fields.field("file"), "a string", &path));
        };
        if path.is_empty() {
            return Err(unparseable(
                &fields.field("file"),
                PropertyType::Binary,
                "the file path is empty",
            ));
        }
        BinarySource::File(PathBuf::from(path))
    } else if let Some(encoded) = fields.take("base64") {
        let Json::String(encoded) = encoded else {
            return Err(wrong_shape(&fields.field("base64"), "a string", &encoded));
        };
        BinarySource::Inline(decode_base64(&encoded).ok_or_else(|| {
            unparseable(
                &fields.field("base64"),
                PropertyType::Binary,
                "not standard padded base64",
            )
        })?)
    } else if let Some(record) = fields.take("record") {
        let record_field = fields.field("record");
        let Json::String(record) = record else {
            return Err(wrong_shape(&record_field, "a string", &record));
        };
        let record = parse_record_identifier_text(&record).ok_or_else(|| {
            unparseable(
                &record_field,
                PropertyType::Binary,
                "not a record identifier",
            )
        })?;
        let length_field = fields.field("length");
        let length = match fields.require("length")? {
            Json::Number(text) => text.parse::<u64>().map_err(|_| {
                unparseable(&length_field, PropertyType::Binary, "not a byte length")
            })?,
            other => return Err(wrong_shape(&length_field, "an integer", &other)),
        };
        BinarySource::Preserved { record, length }
    } else if let Some(identifier) = fields.take("external") {
        let Json::String(identifier) = identifier else {
            return Err(wrong_shape(
                &fields.field("external"),
                "a string",
                &identifier,
            ));
        };
        if identifier.is_empty() {
            return Err(unparseable(
                &fields.field("external"),
                PropertyType::Binary,
                "the blob identifier is empty",
            ));
        }
        BinarySource::External { identifier }
    } else {
        return Err(Located::at(
            field,
            FormatProblem::WrongShape {
                expected: "an object with one of file, base64, record (with length), external",
            },
        ));
    };
    fields.finish()?;
    Ok(TypedValue::Binary(source))
}

fn decode_value(field: &str, property_type: PropertyType, value: Json) -> Decoded<TypedValue> {
    match property_type {
        PropertyType::Long => decode_long(field, &value),
        PropertyType::Double => decode_double(field, &value),
        PropertyType::Boolean => match value {
            Json::Boolean(truth) => Ok(TypedValue::Boolean(truth)),
            other => Err(wrong_shape(field, "a boolean", &other)),
        },
        PropertyType::Binary => decode_binary(field, value),
        _ => match value {
            Json::String(text) => TypedValue::from_text(property_type, &text)
                .map_err(|problem| invalid_value(field, problem)),
            other => Err(wrong_shape(field, "a string", &other)),
        },
    }
}

fn decode_property(field: &str, value: Json) -> Decoded<TypedProperty> {
    let mut fields = Fields::of(value, field)?;
    let type_field = fields.field("type");
    let type_name = fields.string("type")?;
    let property_type = property_type_named(&type_field, &type_name)?;
    let property = match (fields.take("value"), fields.take("values")) {
        (Some(single), None) => {
            TypedProperty::single(decode_value(&fields.field("value"), property_type, single)?)
        }
        (None, Some(Json::Array(items))) => {
            let values_field = fields.field("values");
            let values = items
                .into_iter()
                .enumerate()
                .map(|(index, item)| {
                    decode_value(&format!("{values_field}[{index}]"), property_type, item)
                })
                .collect::<Decoded<Vec<_>>>()?;
            TypedProperty::multiple(property_type, values)
                .map_err(|problem| invalid_value(&values_field, problem))?
        }
        (None, Some(other)) => {
            return Err(wrong_shape(&fields.field("values"), "an array", &other));
        }
        (None, None) => {
            return Err(Located::at(
                field,
                FormatProblem::WrongShape {
                    expected: "an object with exactly one of value, values",
                },
            ));
        }
        (Some(_), Some(_)) => {
            return Err(Located::at(
                &fields.field("values"),
                FormatProblem::UnknownField,
            ));
        }
    };
    fields.finish()?;
    Ok(property)
}

const RESERVED_PROPERTIES: [&str; 2] = ["jcr:primaryType", "jcr:mixinTypes"];

fn decode_properties(field: &str, value: Json) -> Decoded<Vec<(String, TypedProperty)>> {
    let Json::Object(entries) = value else {
        return Err(wrong_shape(field, "an object", &value));
    };
    let mut properties = Vec::with_capacity(entries.len());
    for (name, value) in entries {
        let property_field = join(field, &name);
        if RESERVED_PROPERTIES.contains(&name.as_str()) {
            return Err(Located::at(
                &property_field,
                FormatProblem::ReservedProperty(name),
            ));
        }
        let name = checked_name(&property_field, name)?;
        properties.push((name, decode_property(&property_field, value)?));
    }
    Ok(properties)
}

/// Decodes a node specification's own fields out of `fields`, leaving any
/// others (an operation's `op` and `path`) for the caller.
fn decode_node_fields(fields: &mut Fields) -> Decoded<NodeSpec> {
    let primary_type = match fields.take("primaryType") {
        None => None,
        Some(Json::String(name)) => Some(checked_name(&fields.field("primaryType"), name)?),
        Some(other) => {
            return Err(wrong_shape(
                &fields.field("primaryType"),
                "a string",
                &other,
            ));
        }
    };
    let mixins = match fields.take("mixins") {
        None => Vec::new(),
        Some(value) => name_list(&fields.field("mixins"), value)?,
    };
    let properties = match fields.take("properties") {
        None => Vec::new(),
        Some(value) => decode_properties(&fields.field("properties"), value)?,
    };
    let children = match fields.take("children") {
        None => Vec::new(),
        Some(Json::Object(entries)) => {
            let children_field = fields.field("children");
            let mut children = Vec::with_capacity(entries.len());
            for (name, value) in entries {
                let child_field = join(&children_field, &name);
                let name = checked_name(&child_field, name)?;
                let mut child_fields = Fields::of(value, &child_field)?;
                let child = decode_node_fields(&mut child_fields)?;
                child_fields.finish()?;
                children.push((name, child));
            }
            children
        }
        Some(other) => return Err(wrong_shape(&fields.field("children"), "an object", &other)),
    };
    Ok(NodeSpec {
        primary_type,
        mixins,
        properties,
        children,
    })
}

fn decode_condition(fields: &mut Fields) -> Decoded<Condition> {
    let exists = fields.take("exists");
    let equals = fields.take("equals");
    let absent = fields.take("absent");
    let property_field = fields.field("property");
    let property = match fields.take("property") {
        None => None,
        Some(Json::String(name)) => Some(checked_name(&property_field, name)?),
        Some(other) => return Err(wrong_shape(&property_field, "a string", &other)),
    };
    match (exists, equals, absent, property) {
        (Some(Json::Boolean(exists)), None, None, None) => Ok(Condition::Exists(exists)),
        (Some(other), None, None, None) => {
            Err(wrong_shape(&fields.field("exists"), "a boolean", &other))
        }
        (None, Some(expected), None, Some(name)) => Ok(Condition::PropertyEquals {
            name,
            property: decode_property(&fields.field("equals"), expected)?,
        }),
        (None, None, Some(Json::Boolean(true)), Some(name)) => {
            Ok(Condition::PropertyAbsent { name })
        }
        (None, None, Some(other), Some(_)) => {
            Err(wrong_shape(&fields.field("absent"), "true", &other))
        }
        _ => Err(Located::at(
            &fields.prefix,
            FormatProblem::AmbiguousCondition,
        )),
    }
}

fn decode_operation(value: Json) -> Decoded<Operation> {
    let mut fields = Fields::of(value, "")?;
    let operation_name = fields.string("op")?;
    let operation = match operation_name.as_str() {
        "test" => {
            if let Some(head) = fields.take("head") {
                let Json::String(text) = head else {
                    return Err(wrong_shape("head", "a string", &head));
                };
                let head = parse_record_identifier_text(&text).ok_or_else(|| {
                    Located::at(
                        "head",
                        FormatProblem::WrongShape {
                            expected: "a record identifier",
                        },
                    )
                })?;
                Operation::TestHead { head }
            } else {
                let path = fields.path("path")?;
                Operation::Test {
                    path,
                    condition: decode_condition(&mut fields)?,
                }
            }
        }
        "set" => Operation::Set {
            path: fields.path("path")?,
            name: set_name(&mut fields)?,
            property: decode_property("value", fields.require("value")?)?,
        },
        "remove-property" => Operation::RemoveProperty {
            path: fields.path("path")?,
            name: fields.item_name("property")?,
        },
        "add-node" => {
            let path = fields.path("path")?;
            if path.is_root() {
                return Err(Located::at(
                    "path",
                    FormatProblem::WrongShape {
                        expected: "a path below the root",
                    },
                ));
            }
            Operation::AddNode {
                path,
                node: decode_node_fields(&mut fields)?,
            }
        }
        "remove-node" => Operation::RemoveNode {
            path: fields.path("path")?,
        },
        "move" => Operation::Move {
            from: fields.path("from")?,
            to: fields.path("to")?,
        },
        "copy" => Operation::Copy {
            from: fields.path("from")?,
            to: fields.path("to")?,
        },
        "rename" => Operation::Rename {
            path: fields.path("path")?,
            name: fields.item_name("name")?,
        },
        "order-before" => Operation::OrderBefore {
            path: fields.path("path")?,
            before: match fields.require("before")? {
                Json::Null => None,
                Json::String(name) => Some(checked_name("before", name)?),
                other => return Err(wrong_shape("before", "a sibling name or null", &other)),
            },
        },
        "set-mixins" => Operation::SetMixins {
            path: fields.path("path")?,
            mixins: name_list("mixins", fields.require("mixins")?)?,
        },
        "set-primary-type" => Operation::SetPrimaryType {
            path: fields.path("path")?,
            primary_type: match fields.require("primaryType")? {
                Json::String(name) => checked_name("primaryType", name)?,
                other => return Err(wrong_shape("primaryType", "a string", &other)),
            },
        },
        "lock" => Operation::Lock {
            path: fields.path("path")?,
            deep: lock_depth(&mut fields)?,
        },
        "unlock" => Operation::Unlock {
            path: fields.path("path")?,
        },
        other => decode_extension(other, &mut fields)?,
    };
    fields.finish()?;
    Ok(operation)
}

/// A registration, version, access-control or user-management operation
/// `name`, or the refusal of an unknown one.
fn decode_extension(name: &str, fields: &mut Fields) -> Decoded<Operation> {
    registration::decode_registration(name, fields)
        .or_else(|| version::decode_version(name, fields))
        .or_else(|| access_control::decode_access_control(name, fields))
        .or_else(|| users::decode_users(name, fields))
        .unwrap_or_else(|| {
            Err(Located::at(
                "op",
                FormatProblem::UnknownOperation(name.to_owned()),
            ))
        })
}

/// A `lock`'s optional `deep`, `false` when absent.
fn lock_depth(fields: &mut Fields) -> Decoded<bool> {
    match fields.take("deep") {
        None => Ok(false),
        Some(Json::Boolean(deep)) => Ok(deep),
        Some(other) => Err(wrong_shape("deep", "a boolean", &other)),
    }
}

/// The `property` of a `set`, refusing the two names with their own
/// operations.
fn set_name(fields: &mut Fields) -> Decoded<String> {
    let name = fields.item_name("property")?;
    if RESERVED_PROPERTIES.contains(&name.as_str()) {
        return Err(Located::at(
            "property",
            FormatProblem::ReservedProperty(name),
        ));
    }
    Ok(name)
}

/// Parses one operation from one line of JSON.
pub fn parse_operation(line: &str) -> Result<Operation, EditFormatError> {
    parse_json(line)
        .and_then(decode_operation)
        .map_err(|located| located.on_line(0))
}

/// Parses one typed property, `{"type":…,"value":…}` or `{"type":…,"values":[…]}`.
pub fn parse_property(text: &str) -> Result<TypedProperty, EditFormatError> {
    parse_json(text)
        .and_then(|value| decode_property("", value))
        .map_err(|located| located.on_line(0))
}

/// Parses one node specification — what [`print_node_spec`](super::print_node_spec) prints.
pub fn parse_node_spec(text: &str) -> Result<NodeSpec, EditFormatError> {
    parse_json(text)
        .and_then(|value| {
            let mut fields = Fields::of(value, "")?;
            let node = decode_node_fields(&mut fields)?;
            fields.finish()?;
            Ok(node)
        })
        .map_err(|located| located.on_line(0))
}

/// Reads a whole batch, one operation per non-blank line, refusing it at
/// the first invalid line. The read is line-bounded: no line longer than
/// [`MAXIMUM_LINE_BYTES`] is buffered whole.
pub fn parse_batch(input: impl BufRead) -> Result<Vec<Operation>, EditFormatError> {
    let mut operations = Vec::new();
    read_lines(input, |json| {
        operations.push(decode_operation(json)?);
        Ok(())
    })?;
    Ok(operations)
}

/// Hands each non-blank line of `input`, parsed, to `each`, refusing the
/// input at the first invalid line. No line longer than
/// [`MAXIMUM_LINE_BYTES`] is buffered whole.
fn read_lines(
    input: impl BufRead,
    mut each: impl FnMut(Json) -> Decoded<()>,
) -> Result<(), EditFormatError> {
    let mut input = input.take(0);
    let mut line = Vec::new();
    for number in 1.. {
        line.clear();
        input.set_limit(MAXIMUM_LINE_BYTES as u64 + 2);
        let read = input
            .read_until(b'\n', &mut line)
            .map_err(|error| EditFormatError {
                line: number,
                field: String::new(),
                problem: FormatProblem::Unreadable {
                    details: error.to_string(),
                },
            })?;
        if read == 0 {
            break;
        }
        let refuse = |problem| EditFormatError {
            line: number,
            field: String::new(),
            problem,
        };
        if line.last() != Some(&b'\n') && read as u64 == MAXIMUM_LINE_BYTES as u64 + 2 {
            return Err(refuse(FormatProblem::LineTooLong));
        }
        let text = std::str::from_utf8(&line).map_err(|_| refuse(FormatProblem::NotUtf8))?;
        let text = text.trim_end_matches(['\n', '\r']);
        if text.trim().is_empty() {
            continue;
        }
        parse_json(text)
            .and_then(&mut each)
            .map_err(|located| located.on_line(number))?;
    }
    Ok(())
}

/// Decodes standard, padded base64 (RFC 4648 §4), refusing anything else.
fn decode_base64(text: &str) -> Option<Vec<u8>> {
    fn symbol(byte: u8) -> Option<u32> {
        Some(u32::from(match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        }))
    }
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let mut decoded = Vec::with_capacity(bytes.len() / 4 * 3);
    let groups = bytes.len() / 4;
    for (index, group) in bytes.chunks(4).enumerate() {
        let padding = group.iter().rev().take_while(|byte| **byte == b'=').count();
        if padding > 2 || (padding > 0 && index + 1 != groups) {
            return None;
        }
        let mut packed = 0u32;
        for (position, byte) in group[..4 - padding].iter().enumerate() {
            packed |= symbol(*byte)? << (18 - 6 * position);
        }
        let produced = 3 - padding;
        // Non-canonical trailing bits are refused, so each input has one
        // encoding and printing is the exact inverse of parsing.
        if packed & ((1 << (8 * padding)) - 1) != 0 {
            return None;
        }
        for position in 0..produced {
            decoded.push((packed >> (16 - 8 * position)) as u8);
        }
    }
    Some(decoded)
}

pub(super) fn encode_base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut encoded = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let mut packed = 0u32;
        for (position, byte) in group.iter().enumerate() {
            packed |= u32::from(*byte) << (16 - 8 * position);
        }
        for position in 0..4 {
            if position <= group.len() {
                encoded.push(char::from(
                    ALPHABET[((packed >> (18 - 6 * position)) & 0x3F) as usize],
                ));
            } else {
                encoded.push('=');
            }
        }
    }
    encoded
}
