//! The decoder state the pinned image's JVM holds, read from
//! `data/charsets.bin`.
//!
//! The file is what `GenerateCharsetTables.java` (in
//! `crates/froe/tests/fixtures/java_charset/`, with its README) wrote by
//! walking a fresh decoder of every charset of the image's
//! `Charset.availableCharsets()`: each field the decoder reads — its own,
//! its superclasses', their enclosing classes' statics, and those of the
//! decoders it holds — under the key `<charset>/<field path>`. The format is
//! documented at the head of the generator; this module parses it once and
//! answers lookups by key.

use std::collections::HashMap;
use std::sync::OnceLock;

/// The generated file.
static DATA: &[u8] = include_bytes!("data/charsets.bin");

/// One dumped value.
#[derive(Debug)]
pub(crate) enum Value {
    /// An `int`, `short`, `byte`, `char` or `boolean` (as 0 or 1).
    Scalar(i64),
    /// A `char[]` or `String`.
    Chars(Vec<u16>),
    /// A `char[][]`.
    Rows(Vec<Row>),
    /// A `String[]`.
    Strings(Vec<Vec<u16>>),
    /// A `byte[]`.
    Bytes(Vec<u8>),
    /// An `int[]` or `short[]`, which no ported decoder reads.
    Ints,
    /// A value of another class, by name; or `null` (`None`).
    Object(Option<String>),
}

/// One row of a `char[][]`.
#[derive(Debug)]
pub(crate) enum Row {
    /// `null`.
    Null,
    /// `DoubleByte.B2C_UNMAPPABLE` itself, which `DoubleByte.Decoder`
    /// compares rows against by identity.
    SharedUnmappable,
    /// A row of its own.
    Chars(Vec<u16>),
}

/// Every record, with references resolved to the record they name.
struct Tables {
    values: Vec<Value>,
    index: HashMap<String, usize>,
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| parse(DATA).expect("the generated charset tables parse"))
}

/// The value stored under `key`.
pub(crate) fn get(key: &str) -> Option<&'static Value> {
    let tables = tables();
    tables.index.get(key).map(|&slot| &tables.values[slot])
}

/// The `char[]` or `String` under `key`.
///
/// # Panics
///
/// If the generated file has no such value — a mismatch between the port
/// and its data, not an input condition.
pub(crate) fn chars(key: &str) -> &'static [u16] {
    match get(key) {
        Some(Value::Chars(chars)) => chars,
        other => panic!("charset table {key} is not a char array: {other:?}"),
    }
}

/// The `char[][]` under `key`.
pub(crate) fn rows(key: &str) -> &'static [Row] {
    match get(key) {
        Some(Value::Rows(rows)) => rows,
        other => panic!("charset table {key} is not a char[][]: {other:?}"),
    }
}

/// The `String[]` under `key`.
pub(crate) fn strings(key: &str) -> &'static [Vec<u16>] {
    match get(key) {
        Some(Value::Strings(strings)) => strings,
        other => panic!("charset table {key} is not a String[]: {other:?}"),
    }
}

/// The `byte[]` under `key`.
pub(crate) fn bytes(key: &str) -> &'static [u8] {
    match get(key) {
        Some(Value::Bytes(bytes)) => bytes,
        other => panic!("charset table {key} is not a byte[]: {other:?}"),
    }
}

/// The scalar under `key`.
pub(crate) fn scalar(key: &str) -> i64 {
    match get(key) {
        Some(Value::Scalar(value)) => *value,
        other => panic!("charset table {key} is not a scalar: {other:?}"),
    }
}

/// Whether `key` holds `null`.
pub(crate) fn is_null(key: &str) -> bool {
    matches!(get(key), Some(Value::Object(None)))
}

/// The class name recorded under `key`.
pub(crate) fn class(key: &str) -> Option<&'static str> {
    match get(key) {
        Some(Value::Object(Some(name))) => Some(name),
        _ => None,
    }
}

/// The names of every dumped charset, in `Charset.availableCharsets()`
/// order (case-insensitive name order).
pub(crate) fn charset_names() -> impl Iterator<Item = &'static str> {
    tables()
        .index
        .keys()
        .filter_map(|key| key.strip_suffix("/#decoder"))
}

struct Cursor<'a> {
    data: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn take(&mut self, count: usize) -> Option<&[u8]> {
        let end = self.at.checked_add(count)?;
        let slice = self.data.get(self.at..end)?;
        self.at = end;
        Some(slice)
    }

    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn u16(&mut self) -> Option<u16> {
        let bytes = self.take(2)?;
        Some(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    fn u32(&mut self) -> Option<u32> {
        let bytes = self.take(4)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?))
    }

    fn i64(&mut self) -> Option<i64> {
        let bytes = self.take(8)?;
        Some(i64::from_le_bytes(bytes.try_into().ok()?))
    }

    fn string(&mut self) -> Option<String> {
        let length = usize::from(self.u16()?);
        String::from_utf8(self.take(length)?.to_vec()).ok()
    }

    fn u16s(&mut self) -> Option<Vec<u16>> {
        let length = self.u32()? as usize;
        let mut values = Vec::with_capacity(length);
        while values.len() < length {
            let token = self.u16()?;
            let count = usize::from(token & 0x3fff) + 1;
            match token >> 14 {
                0 => {
                    for _ in 0..count {
                        values.push(self.u16()?);
                    }
                }
                1 => {
                    let start = self.u16()?;
                    values.extend((0..count).map(|step| start.wrapping_add(step as u16)));
                }
                2 => {
                    let value = self.u16()?;
                    values.extend(std::iter::repeat_n(value, count));
                }
                _ => return None,
            }
        }
        (values.len() == length).then_some(values)
    }
}

fn parse(data: &[u8]) -> Option<Tables> {
    let mut cursor = Cursor { data, at: 0 };
    if cursor.take(8)? != b"FROEJCS1" {
        return None;
    }
    let count = cursor.u32()? as usize;
    let mut values = Vec::with_capacity(count);
    let mut index = HashMap::with_capacity(count);
    let mut references = Vec::new();
    for _ in 0..count {
        let key = cursor.string()?;
        let value = match cursor.u8()? {
            1 => Value::Scalar(cursor.i64()?),
            2 => Value::Chars(cursor.u16s()?),
            3 => {
                let length = cursor.u32()? as usize;
                let mut rows = Vec::with_capacity(length);
                for _ in 0..length {
                    rows.push(match cursor.u8()? {
                        0 => Row::Null,
                        1 => Row::SharedUnmappable,
                        2 => Row::Chars(cursor.u16s()?),
                        _ => return None,
                    });
                }
                Value::Rows(rows)
            }
            4 => {
                let length = cursor.u32()? as usize;
                let mut strings = Vec::with_capacity(length);
                for _ in 0..length {
                    strings.push(cursor.u16s()?);
                }
                Value::Strings(strings)
            }
            5 => {
                let length = cursor.u32()? as usize;
                Value::Bytes(cursor.take(length)?.to_vec())
            }
            6 => {
                references.push((key, cursor.string()?));
                continue;
            }
            7 => Value::Object(Some(cursor.string()?)),
            8 => Value::Object(None),
            9 => {
                let length = cursor.u32()? as usize;
                cursor.take(length.checked_mul(4)?)?;
                Value::Ints
            }
            _ => return None,
        };
        index.insert(key, values.len());
        values.push(value);
    }
    for (key, target) in references {
        let slot = *index.get(&target)?;
        index.insert(key, slot);
    }
    (cursor.at == data.len()).then_some(Tables { values, index })
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_generated_tables_parse_and_name_every_charset() {
        assert_eq!(super::charset_names().count(), 173);
        assert_eq!(
            super::class("UTF-8/#decoder"),
            Some("sun.nio.cs.UTF_8$Decoder")
        );
    }
}
