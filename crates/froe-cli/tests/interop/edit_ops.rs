//! Batch lines in froe's edit format, for the `content_edit` cases.

/// The subtree every content edit stays inside.
pub(crate) const EDITED: &str = "/content/froe-edits";

/// A string value.
pub(crate) fn string(text: &str) -> String {
    format!(r#"{{"type":"String","value":"{text}"}}"#)
}

/// A typed single value: `kind` is the JCR type name, `json` the value as
/// it is written in JSON.
pub(crate) fn typed(kind: &str, json: &str) -> String {
    format!(r#"{{"type":"{kind}","value":{json}}}"#)
}

/// A typed multi-value: `json` is the array's content.
pub(crate) fn typed_values(kind: &str, json: &str) -> String {
    format!(r#"{{"type":"{kind}","values":[{json}]}}"#)
}

pub(crate) fn set(path: &str, property: &str, value: &str) -> String {
    format!(r#"{{"op":"set","path":"{path}","property":"{property}","value":{value}}}"#)
}

pub(crate) fn remove_property(path: &str, property: &str) -> String {
    format!(r#"{{"op":"remove-property","path":"{path}","property":"{property}"}}"#)
}

/// `add-node` with a primary type and nothing else.
pub(crate) fn add(path: &str, primary_type: &str) -> String {
    format!(r#"{{"op":"add-node","path":"{path}","primaryType":"{primary_type}"}}"#)
}

/// `add-node` with the rest of the object given as JSON members.
pub(crate) fn add_with(path: &str, members: &str) -> String {
    format!(r#"{{"op":"add-node","path":"{path}",{members}}}"#)
}

pub(crate) fn remove(path: &str) -> String {
    format!(r#"{{"op":"remove-node","path":"{path}"}}"#)
}

pub(crate) fn move_to(from: &str, to: &str) -> String {
    format!(r#"{{"op":"move","from":"{from}","to":"{to}"}}"#)
}

pub(crate) fn copy(from: &str, to: &str) -> String {
    format!(r#"{{"op":"copy","from":"{from}","to":"{to}"}}"#)
}

pub(crate) fn rename(path: &str, name: &str) -> String {
    format!(r#"{{"op":"rename","path":"{path}","name":"{name}"}}"#)
}

pub(crate) fn order_before(path: &str, before: Option<&str>) -> String {
    match before {
        Some(before) => format!(r#"{{"op":"order-before","path":"{path}","before":"{before}"}}"#),
        None => format!(r#"{{"op":"order-before","path":"{path}","before":null}}"#),
    }
}

pub(crate) fn set_mixins(path: &str, mixins: &[&str]) -> String {
    let list = mixins
        .iter()
        .map(|mixin| format!("\"{mixin}\""))
        .collect::<Vec<_>>()
        .join(",");
    format!(r#"{{"op":"set-mixins","path":"{path}","mixins":[{list}]}}"#)
}

pub(crate) fn set_primary_type(path: &str, primary_type: &str) -> String {
    format!(r#"{{"op":"set-primary-type","path":"{path}","primaryType":"{primary_type}"}}"#)
}

pub(crate) fn lock(path: &str, deep: bool) -> String {
    format!(r#"{{"op":"lock","path":"{path}","deep":{deep}}}"#)
}

pub(crate) fn unlock(path: &str) -> String {
    format!(r#"{{"op":"unlock","path":"{path}"}}"#)
}

/// A JSON string literal of `text`, for CND and other free text.
pub(crate) fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            character => out.push(character),
        }
    }
    out.push('"');
    out
}

pub(crate) fn register_cnd(cnd: &str) -> String {
    format!(r#"{{"op":"register-node-types","cnd":{}}}"#, quoted(cnd))
}

/// A JSON array of strings.
pub(crate) fn names(items: &[&str]) -> String {
    let list = items
        .iter()
        .map(|item| quoted(item))
        .collect::<Vec<_>>()
        .join(",");
    format!("[{list}]")
}

/// Java's `String.hashCode`.
pub(crate) fn java_hash(text: &str) -> i32 {
    text.encode_utf16().fold(0i32, |hash, unit| {
        hash.wrapping_mul(31).wrapping_add(i32::from(unit))
    })
}

/// The bucket a key takes in a 16-bucket Java `HashMap`.
pub(crate) fn java_bucket(text: &str) -> usize {
    let hash = java_hash(text);
    let spread = hash ^ ((hash as u32) >> 16) as i32;
    (spread & 15) as usize
}

/// A Java `HashMap`'s iteration over `keys` inserted in order, for at
/// most twelve keys (no resize, no tree bin).
pub(crate) fn java_hash_map_order(keys: &[&str]) -> Vec<String> {
    assert!(
        keys.len() <= 12,
        "the emulation stops before the first resize"
    );
    let mut ordered: Vec<(usize, usize, &str)> = keys
        .iter()
        .enumerate()
        .map(|(index, key)| (java_bucket(key), index, *key))
        .collect();
    ordered.sort_unstable();
    ordered
        .into_iter()
        .map(|(_, _, key)| key.to_owned())
        .collect()
}
