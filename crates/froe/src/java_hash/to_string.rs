//! `AbstractMap.toString` and `AbstractCollection.toString` (spec §7), as
//! UTF-16 so that lone surrogates in keys survive.
//!
//! A map prints `{key=value, key=value}` and a collection `[a, b]`, in
//! iteration order, separated by a comma and a space; an empty one prints
//! `{}` or `[]`. Each element prints through its own `toString`, which the
//! caller supplies.
//!
//! Spec: docs/clean-room/spec-java-hash-collections.md §7.
//! References: Javadoc of `AbstractMap#toString` and
//! `AbstractCollection#toString`.
//! Written clean-room; no JDK or prior-port source consulted.

const SEPARATOR: [u16; 2] = [b',' as u16, b' ' as u16];

/// Appends `AbstractCollection.toString` of `items` to `text`.
pub(crate) fn append_collection<T>(
    items: impl IntoIterator<Item = T>,
    text: &mut Vec<u16>,
    mut append_item: impl FnMut(T, &mut Vec<u16>),
) {
    text.push(u16::from(b'['));
    for (index, item) in items.into_iter().enumerate() {
        if index > 0 {
            text.extend_from_slice(&SEPARATOR);
        }
        append_item(item, text);
    }
    text.push(u16::from(b']'));
}

/// Appends `AbstractMap.toString` of `entries` to `text`.
pub(crate) fn append_map<K, V>(
    entries: impl IntoIterator<Item = (K, V)>,
    text: &mut Vec<u16>,
    mut append_key: impl FnMut(K, &mut Vec<u16>),
    mut append_value: impl FnMut(V, &mut Vec<u16>),
) {
    text.push(u16::from(b'{'));
    for (index, (key, value)) in entries.into_iter().enumerate() {
        if index > 0 {
            text.extend_from_slice(&SEPARATOR);
        }
        append_key(key, text);
        text.push(u16::from(b'='));
        append_value(value, text);
    }
    text.push(u16::from(b'}'));
}

#[cfg(test)]
mod tests {
    use super::{append_collection, append_map};
    use crate::java_hash::probe_tests::clean_room;
    use crate::java_hash::{JavaHashMap, JavaHashSet};
    use crate::tika::jlang::double_to_string;

    fn text(units: &[u16]) -> String {
        String::from_utf16(units).expect("well-formed")
    }

    #[test]
    fn empty_collections_print_their_brackets() {
        let mut out = Vec::new();
        append_collection(Vec::<u16>::new(), &mut out, |_, _| {});
        append_map(Vec::<(u16, u16)>::new(), &mut out, |_, _| {}, |_, _| {});
        assert_eq!(text(&out), "[]{}");
    }

    #[test]
    fn elements_are_separated_by_a_comma_and_a_space() {
        let mut out = Vec::new();
        let push = |item: &str, out: &mut Vec<u16>| out.extend(item.encode_utf16());
        append_map([("a", "1"), ("b", "null")], &mut out, push, push);
        append_collection(["x", "y"], &mut out, push);
        assert_eq!(text(&out), "{a=1, b=null}[x, y]");
    }

    /// The values `ToStringProbe.java` prints.
    enum Value {
        Null,
        Number(f64),
        Boolean(bool),
        Text(&'static str),
        Units(Vec<u16>),
        List(Vec<Value>),
        Map(JavaHashMap<Value, Vec<u16>>),
        Set(JavaHashSet),
        /// The map being printed, inside itself.
        ThisMap,
        /// The collection being printed, inside itself.
        ThisCollection,
    }

    fn append(value: &Value, out: &mut Vec<u16>) {
        let push = |text: &str, out: &mut Vec<u16>| out.extend(text.encode_utf16());
        match value {
            Value::Null => push("null", out),
            Value::Number(number) => push(&double_to_string(*number), out),
            Value::Boolean(flag) => push(&flag.to_string(), out),
            Value::Text(text) => push(text, out),
            Value::Units(units) => out.extend_from_slice(units),
            Value::List(items) => append_collection(items, out, append),
            Value::Map(map) => append_map(
                map.iter(),
                out,
                |key, out| out.extend_from_slice(key),
                append,
            ),
            Value::Set(set) => append_collection(set.iter(), out, push),
            Value::ThisMap => push("(this Map)", out),
            Value::ThisCollection => push("(this Collection)", out),
        }
    }

    fn map(entries: Vec<(&str, Value)>) -> Value {
        let mut map = JavaHashMap::new();
        for (key, value) in entries {
            map.insert(key.encode_utf16().collect(), value);
        }
        Value::Map(map)
    }

    fn probed_value(name: &str) -> Value {
        match name {
            "empty-map" => map(Vec::new()),
            "empty-list" => Value::List(Vec::new()),
            "empty-set" => Value::Set(JavaHashSet::new()),
            "media-metadata" => map(vec![
                ("width", Value::Number(640.0)),
                ("height", Value::Number(480.0)),
                ("duration", Value::Number(12.5)),
                ("framerate", Value::Number(29.97)),
                ("a", Value::Null),
                ("b", Value::Boolean(true)),
            ]),
            "nested" => map(vec![
                (
                    "list",
                    Value::List(vec![
                        Value::Number(1.0),
                        Value::Text("x"),
                        Value::Null,
                        Value::List(Vec::new()),
                        map(Vec::new()),
                    ]),
                ),
                (
                    "map",
                    map(vec![("k", Value::Text("v")), ("n", Value::Number(1.0E10))]),
                ),
            ]),
            "self-map" => map(vec![("a", Value::Text("1")), ("self", Value::ThisMap)]),
            "self-list" => Value::List(vec![Value::Text("x"), Value::ThisCollection]),
            "surrogate-keys" => {
                let mut map = JavaHashMap::new();
                map.insert(vec![0xD800], Value::Text("lone"));
                map.insert("\u{1D54A}".encode_utf16().collect(), Value::Text("pair"));
                map.insert(Vec::new(), Value::Units(Vec::new()));
                Value::Map(map)
            }
            "string-set" => {
                let mut set = JavaHashSet::new();
                for name in ["jcr:read", "jcr:write", "rep:write", "jcr:all", "Aa", "BB"] {
                    set.insert(name.to_owned());
                }
                Value::Set(set)
            }
            other => panic!("no value named {other}"),
        }
    }

    #[test]
    fn to_string_matches_the_image() {
        clean_room::load("wp3-hash-collections/to-string.tsv")
            .compare(|case| {
                let mut out = Vec::new();
                append(&probed_value(&case.input), &mut out);
                clean_room::Outcome::returned_utf16(&out)
            })
            .assert_conforms();
    }
}
