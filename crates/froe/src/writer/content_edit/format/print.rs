//! Printing the edit model as JSON, the exact inverse of decoding.

use std::fmt;

mod access_control;
mod registration;
mod users;
mod version;

use super::decode::encode_base64;
use crate::content::property::double_to_text;
use crate::writer::content_edit::model::{
    BinarySource, Condition, ContentPath, NodeSpec, Operation, TypedProperty, TypedValue,
};

// Counting and printing use the same escaping and value representation.
// In particular, counting must never allocate the escaped text.
trait JsonBuffer: fmt::Write {
    fn push(&mut self, character: char);
    fn push_str(&mut self, text: &str);
}

impl JsonBuffer for String {
    fn push(&mut self, character: char) {
        self.push(character);
    }

    fn push_str(&mut self, text: &str) {
        self.push_str(text);
    }
}

#[derive(Default)]
struct EncodedLength(usize);

impl JsonBuffer for EncodedLength {
    fn push(&mut self, character: char) {
        self.0 = self.0.saturating_add(character.len_utf8());
    }

    fn push_str(&mut self, text: &str) {
        self.0 = self.0.saturating_add(text.len());
    }
}

impl fmt::Write for EncodedLength {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.push_str(text);
        Ok(())
    }
}

fn is_bidi_format_char(character: char) -> bool {
    matches!(
        character,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

fn push_string(buffer: &mut impl JsonBuffer, text: &str) {
    buffer.push('"');
    for character in text.chars() {
        match character {
            '"' => buffer.push_str("\\\""),
            '\\' => buffer.push_str("\\\\"),
            '\n' => buffer.push_str("\\n"),
            '\r' => buffer.push_str("\\r"),
            '\t' => buffer.push_str("\\t"),
            control if control.is_control() || is_bidi_format_char(control) => {
                let _ = write!(buffer, "\\u{:04x}", u32::from(control));
            }
            other => buffer.push(other),
        }
    }
    buffer.push('"');
}

fn push_key(buffer: &mut impl JsonBuffer, key: &str) {
    push_string(buffer, key);
    buffer.push(':');
}

fn push_value(buffer: &mut impl JsonBuffer, value: &TypedValue) {
    match value {
        TypedValue::String(text)
        | TypedValue::Date(text)
        | TypedValue::Name(text)
        | TypedValue::Path(text)
        | TypedValue::Reference(text)
        | TypedValue::WeakReference(text)
        | TypedValue::Uri(text)
        | TypedValue::Decimal(text) => push_string(buffer, text),
        TypedValue::Long(number) => buffer.push_str(&number.to_string()),
        TypedValue::Double(number) if number.is_finite() => {
            buffer.push_str(&double_to_text(*number));
        }
        TypedValue::Double(number) => push_string(buffer, &double_to_text(*number)),
        TypedValue::Boolean(truth) => buffer.push_str(if *truth { "true" } else { "false" }),
        TypedValue::Binary(source) => push_binary(buffer, source),
    }
}

fn push_binary(buffer: &mut impl JsonBuffer, source: &BinarySource) {
    buffer.push('{');
    match source {
        BinarySource::File(path) => {
            push_key(buffer, "file");
            push_string(buffer, &path.to_string_lossy());
        }
        BinarySource::Inline(bytes) => {
            push_key(buffer, "base64");
            push_string(buffer, &encode_base64(bytes));
        }
        BinarySource::Preserved { record, length } => {
            push_key(buffer, "record");
            push_string(buffer, &record.to_string());
            buffer.push(',');
            push_key(buffer, "length");
            buffer.push_str(&length.to_string());
        }
        BinarySource::External { identifier } => {
            push_key(buffer, "external");
            push_string(buffer, identifier);
        }
    }
    buffer.push('}');
}

fn push_property(buffer: &mut impl JsonBuffer, property: &TypedProperty) {
    buffer.push('{');
    push_key(buffer, "type");
    push_string(buffer, property.property_type().jcr_name());
    buffer.push(',');
    if property.is_multiple() {
        push_key(buffer, "values");
        buffer.push('[');
        for (index, value) in property.values().iter().enumerate() {
            if index > 0 {
                buffer.push(',');
            }
            push_value(buffer, value);
        }
        buffer.push(']');
    } else {
        push_key(buffer, "value");
        push_value(buffer, &property.values()[0]);
    }
    buffer.push('}');
}

fn push_names(buffer: &mut impl JsonBuffer, names: &[String]) {
    buffer.push('[');
    for (index, name) in names.iter().enumerate() {
        if index > 0 {
            buffer.push(',');
        }
        push_string(buffer, name);
    }
    buffer.push(']');
}

pub(in crate::writer::content_edit) fn encoded_string_bytes(text: &str) -> usize {
    let mut length = EncodedLength::default();
    push_string(&mut length, text);
    length.0
}

pub(in crate::writer::content_edit) fn encoded_key_bytes(key: &str) -> usize {
    let mut length = EncodedLength::default();
    push_key(&mut length, key);
    length.0
}

pub(in crate::writer::content_edit) fn encoded_names_bytes(names: &[String]) -> usize {
    let mut length = EncodedLength::default();
    push_names(&mut length, names);
    length.0
}

pub(in crate::writer::content_edit) fn encoded_property_bytes(property: &TypedProperty) -> usize {
    let mut length = EncodedLength::default();
    push_property(&mut length, property);
    length.0
}

/// Appends a node's fields (without braces), each preceded by a comma
/// when `leading_comma` is set or a field was already written.
fn push_node_fields(buffer: &mut String, node: &NodeSpec, mut separated: bool) {
    let mut separate = |buffer: &mut String| {
        if separated {
            buffer.push(',');
        }
        separated = true;
    };
    if let Some(primary_type) = &node.primary_type {
        separate(buffer);
        push_key(buffer, "primaryType");
        push_string(buffer, primary_type);
    }
    if !node.mixins.is_empty() {
        separate(buffer);
        push_key(buffer, "mixins");
        push_names(buffer, &node.mixins);
    }
    if !node.properties.is_empty() {
        separate(buffer);
        push_key(buffer, "properties");
        buffer.push('{');
        for (index, (name, property)) in node.properties.iter().enumerate() {
            if index > 0 {
                buffer.push(',');
            }
            push_key(buffer, name);
            push_property(buffer, property);
        }
        buffer.push('}');
    }
    if !node.children.is_empty() {
        separate(buffer);
        push_key(buffer, "children");
        buffer.push('{');
        for (index, (name, child)) in node.children.iter().enumerate() {
            if index > 0 {
                buffer.push(',');
            }
            push_key(buffer, name);
            buffer.push('{');
            push_node_fields(buffer, child, false);
            buffer.push('}');
        }
        buffer.push('}');
    }
}

/// Prints a typed property as one JSON object.
#[must_use]
pub fn print_property(property: &TypedProperty) -> String {
    let mut buffer = String::new();
    push_property(&mut buffer, property);
    buffer
}

/// Prints a node specification as one JSON object.
#[must_use]
pub fn print_node_spec(node: &NodeSpec) -> String {
    let mut buffer = String::from("{");
    push_node_fields(&mut buffer, node, false);
    buffer.push('}');
    buffer
}

fn push_path_field(buffer: &mut String, key: &str, path: &ContentPath) {
    buffer.push(',');
    push_key(buffer, key);
    push_string(buffer, path.as_str());
}

fn push_name_field(buffer: &mut String, key: &str, name: &str) {
    buffer.push(',');
    push_key(buffer, key);
    push_string(buffer, name);
}

fn push_condition(buffer: &mut String, condition: &Condition) {
    match condition {
        Condition::Exists(exists) => {
            buffer.push(',');
            push_key(buffer, "exists");
            buffer.push_str(if *exists { "true" } else { "false" });
        }
        Condition::PropertyEquals { name, property } => {
            push_name_field(buffer, "property", name);
            buffer.push(',');
            push_key(buffer, "equals");
            push_property(buffer, property);
        }
        Condition::PropertyAbsent { name } => {
            push_name_field(buffer, "property", name);
            buffer.push_str(",\"absent\":true");
        }
    }
}

/// Prints an operation as one line of JSON (without the newline).
#[must_use]
pub fn print_operation(operation: &Operation) -> String {
    let mut buffer = String::from("{\"op\":");
    match operation {
        Operation::Test { path, condition } => {
            push_string(&mut buffer, "test");
            push_path_field(&mut buffer, "path", path);
            push_condition(&mut buffer, condition);
        }
        Operation::TestHead { head } => {
            push_string(&mut buffer, "test");
            push_name_field(&mut buffer, "head", &head.to_string());
        }
        Operation::Set {
            path,
            name,
            property,
        } => {
            push_string(&mut buffer, "set");
            push_path_field(&mut buffer, "path", path);
            push_name_field(&mut buffer, "property", name);
            buffer.push(',');
            push_key(&mut buffer, "value");
            push_property(&mut buffer, property);
        }
        Operation::RemoveProperty { path, name } => {
            push_string(&mut buffer, "remove-property");
            push_path_field(&mut buffer, "path", path);
            push_name_field(&mut buffer, "property", name);
        }
        Operation::AddNode { path, node } => {
            push_string(&mut buffer, "add-node");
            push_path_field(&mut buffer, "path", path);
            push_node_fields(&mut buffer, node, true);
        }
        Operation::RemoveNode { path } => {
            push_string(&mut buffer, "remove-node");
            push_path_field(&mut buffer, "path", path);
        }
        Operation::Move { from, to } | Operation::Copy { from, to } => {
            let name = if matches!(operation, Operation::Move { .. }) {
                "move"
            } else {
                "copy"
            };
            push_string(&mut buffer, name);
            push_path_field(&mut buffer, "from", from);
            push_path_field(&mut buffer, "to", to);
        }
        Operation::Rename { path, name } => {
            push_string(&mut buffer, "rename");
            push_path_field(&mut buffer, "path", path);
            push_name_field(&mut buffer, "name", name);
        }
        Operation::OrderBefore { path, before } => {
            push_string(&mut buffer, "order-before");
            push_path_field(&mut buffer, "path", path);
            buffer.push(',');
            push_key(&mut buffer, "before");
            match before {
                Some(name) => push_string(&mut buffer, name),
                None => buffer.push_str("null"),
            }
        }
        Operation::SetMixins { path, mixins } => {
            push_string(&mut buffer, "set-mixins");
            push_path_field(&mut buffer, "path", path);
            buffer.push(',');
            push_key(&mut buffer, "mixins");
            push_names(&mut buffer, mixins);
        }
        Operation::SetPrimaryType { path, primary_type } => {
            push_string(&mut buffer, "set-primary-type");
            push_path_field(&mut buffer, "path", path);
            push_name_field(&mut buffer, "primaryType", primary_type);
        }
        Operation::Lock { path, deep } => {
            push_string(&mut buffer, "lock");
            push_path_field(&mut buffer, "path", path);
            buffer.push(',');
            push_key(&mut buffer, "deep");
            buffer.push_str(if *deep { "true" } else { "false" });
        }
        Operation::Unlock { path } => {
            push_string(&mut buffer, "unlock");
            push_path_field(&mut buffer, "path", path);
        }
        Operation::Version { path, action } => version::push_version(&mut buffer, path, action),
        Operation::AccessControl { path, action } => {
            access_control::push_policy(&mut buffer, path.as_ref(), action);
        }
        Operation::PrincipalPolicy { principal, action } => {
            access_control::push_principal_policy(&mut buffer, principal, action);
        }
        Operation::UserManagement { id, action } => users::push(&mut buffer, id, action),
        registration => {
            let printed = registration::push_registration(&mut buffer, registration);
            debug_assert!(printed, "every other operation is printed above");
        }
    }
    buffer.push('}');
    buffer
}

#[cfg(test)]
mod tests {
    use super::push_string;
    use crate::writer::content_edit::format::json::{Json, parse_json};

    #[test]
    fn escapes_del_c1_controls_and_bidi_chars_and_round_trips_through_json() {
        let input = concat!(
            "plain\u{0000}\u{001f}\n\r\t",
            "\u{007f}\u{0080}\u{0085}\u{009f}",
            "\u{061c}\u{200e}\u{200f}",
            "\u{202a}\u{202b}\u{202c}\u{202d}\u{202e}",
            "\u{2066}\u{2067}\u{2068}\u{2069}",
            "é😀"
        );
        let mut encoded = String::new();
        push_string(&mut encoded, input);

        assert_eq!(
            encoded,
            concat!(
                "\"plain\\u0000\\u001f\\n\\r\\t",
                "\\u007f\\u0080\\u0085\\u009f",
                "\\u061c\\u200e\\u200f",
                "\\u202a\\u202b\\u202c\\u202d\\u202e",
                "\\u2066\\u2067\\u2068\\u2069",
                "é😀\""
            )
        );
        for forbidden in [
            '\u{007f}', '\u{0080}', '\u{009f}', '\u{061c}', '\u{200e}', '\u{200f}', '\u{202e}',
            '\u{2066}', '\u{2069}',
        ] {
            assert!(!encoded.contains(forbidden));
        }

        let decoded = parse_json(&encoded).expect("valid JSON");
        match decoded {
            Json::String(text) => assert_eq!(text, input),
            other => panic!("expected Json::String, got {other:?}"),
        }
    }
}
