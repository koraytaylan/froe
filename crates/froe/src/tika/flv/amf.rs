//! `FLVParser`'s AMF0 reader (`readAMFData` and its helpers) and the
//! `toString` of what it builds: `Double`, `Boolean`, `String`, `Date`,
//! `HashMap` and `ArrayList`, as JDK 21 prints them.

use crate::tika::Options;
use crate::tika::jlang::{HashMapOrder, date_to_string, double_to_string};

/// How deep objects and arrays may nest before the outcome would depend on
/// the JVM's thread stack (`StackOverflowError`): well below any stack the
/// image's JVM gives a thread.
const MAX_DEPTH: usize = 1000;

/// Why reading stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum AmfError {
    /// `EOFException`.
    Eof,
    /// froe does not reproduce the parse.
    Unsupported(String),
    /// Nesting deep enough that the JVM's stack decides.
    StackDepth(String),
}

/// A value `readAMFData` returns.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Value {
    /// `null`.
    Null,
    /// A `Double`.
    Number(f64),
    /// A `Boolean`.
    Boolean(bool),
    /// A `String` (also `"UNDEFINED"`).
    Text(Vec<u16>),
    /// A `Date`, by its milliseconds.
    Date(i64),
    /// An `ArrayList`.
    List(Vec<Value>),
    /// A `HashMap<String, Object>`, its entries in iteration order — `None`
    /// once a bin turned into a tree, whose order froe does not model.
    Map(Option<Vec<(Vec<u16>, Value)>>),
}

/// A `DataInputStream` over the metadata tag's bytes.
pub(super) struct Reader<'a, 'o> {
    data: &'a [u8],
    position: usize,
    options: Options<'o>,
}

impl<'a, 'o> Reader<'a, 'o> {
    /// A reader of `data`.
    pub(super) fn new(data: &'a [u8], options: Options<'o>) -> Self {
        Self {
            data,
            position: 0,
            options,
        }
    }

    /// `read()`: -1 at the end.
    fn read(&mut self) -> i32 {
        match self.data.get(self.position) {
            Some(&byte) => {
                self.position += 1;
                i32::from(byte)
            }
            None => -1,
        }
    }

    /// `readUnsignedByte`.
    fn unsigned_byte(&mut self) -> Result<u8, AmfError> {
        let byte = *self.data.get(self.position).ok_or(AmfError::Eof)?;
        self.position += 1;
        Ok(byte)
    }

    /// `readFully` of `length` bytes.
    fn bytes(&mut self, length: usize) -> Result<&'a [u8], AmfError> {
        if self.data.len() - self.position < length {
            self.position = self.data.len();
            return Err(AmfError::Eof);
        }
        let bytes = &self.data[self.position..self.position + length];
        self.position += length;
        Ok(bytes)
    }

    /// `readDouble`.
    fn double(&mut self) -> Result<f64, AmfError> {
        let bytes = self.bytes(8)?;
        let mut array = [0; 8];
        array.copy_from_slice(bytes);
        Ok(f64::from_be_bytes(array))
    }

    /// `readUnsignedShort`.
    fn unsigned_short(&mut self) -> Result<usize, AmfError> {
        let bytes = self.bytes(2)?;
        Ok(usize::from(u16::from_be_bytes([bytes[0], bytes[1]])))
    }

    /// `readUInt32`.
    fn uint32(&mut self) -> Result<u64, AmfError> {
        let bytes = self.bytes(4)?;
        Ok(u64::from(u32::from_be_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3],
        ])))
    }

    /// `readAMFString`: a UTF-8 string of a 16-bit length.
    fn string(&mut self) -> Result<Vec<u16>, AmfError> {
        let size = self.unsigned_short()?;
        let bytes = self.bytes(size)?;
        self.options.charsets.decode("UTF-8", bytes).ok_or_else(|| {
            AmfError::Unsupported("FLVParser decodes UTF-8, which froe lacks".into())
        })
    }

    /// `readAMFData(input, type)`; `kind` -1 reads the type first.
    pub(super) fn value(&mut self, kind: i32, depth: usize) -> Result<Value, AmfError> {
        if depth > MAX_DEPTH {
            return Err(AmfError::StackDepth(format!(
                "AMF values nested over {MAX_DEPTH} deep, which may overflow the JVM's stack"
            )));
        }
        let kind = if kind == -1 {
            i32::from(self.unsigned_byte()?)
        } else {
            kind
        };
        Ok(match kind {
            0 => Value::Number(self.double()?),
            1 => Value::Boolean(self.unsigned_byte()? == 1),
            2 => Value::Text(self.string()?),
            3 => self.object(depth)?,
            8 => self.ecma_array(depth)?,
            10 => {
                let count = self.uint32()?;
                let mut list = Vec::new();
                // `for (int i = 0; i < count; i++)`; every element reads a
                // byte, so the input ends the loop.
                let mut index: u64 = 0;
                while index < count {
                    list.push(self.value(-1, depth + 1)?);
                    index += 1;
                }
                Value::List(list)
            }
            11 => {
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "Java's (long) cast of a double saturates the same way"
                )]
                let millis = self.double()? as i64;
                self.bytes(2)?;
                Value::Date(millis)
            }
            13 => Value::Text("UNDEFINED".encode_utf16().collect()),
            _ => Value::Null,
        })
    }

    /// `readAMFObject`: entries up to the object end marker (type 9).
    fn object(&mut self, depth: usize) -> Result<Value, AmfError> {
        let mut map = Map::default();
        loop {
            let key = self.string()?;
            let kind = self.read();
            if kind == 9 {
                break;
            }
            let value = self.value(kind, depth + 1)?;
            map.put(key, value);
        }
        Ok(map.finish())
    }

    /// `readAMFEcmaArray`: a counted run of entries.
    fn ecma_array(&mut self, depth: usize) -> Result<Value, AmfError> {
        let size = self.uint32()?;
        let mut map = Map::default();
        let mut index: u64 = 0;
        while index < size {
            let key = self.string()?;
            let kind = self.read();
            let value = self.value(kind, depth + 1)?;
            map.put(key, value);
            index += 1;
        }
        Ok(map.finish())
    }
}

/// A `HashMap<String, Object>` being filled.
#[derive(Default)]
struct Map {
    entries: Vec<(Vec<u16>, Value)>,
    order: HashMapOrder,
}

impl Map {
    /// `put(key, value)`.
    fn put(&mut self, key: Vec<u16>, value: Value) {
        let entries = &self.entries;
        match self
            .order
            .put(&key, entries.len(), |other| entries[other].0 == key)
        {
            Some(existing) => self.entries[existing].1 = value,
            None => self.entries.push((key, value)),
        }
    }

    /// The map, its entries in iteration order.
    fn finish(self) -> Value {
        let Some(order) = self.order.order() else {
            return Value::Map(None);
        };
        let mut slots: Vec<Option<(Vec<u16>, Value)>> =
            self.entries.into_iter().map(Some).collect();
        Value::Map(Some(
            order
                .into_iter()
                .filter_map(|index| slots[index].take())
                .collect(),
        ))
    }
}

/// `value.toString()`; `None` where froe does not reproduce it.
pub(super) fn to_java_string(value: &Value) -> Option<Vec<u16>> {
    let mut text = Vec::new();
    append(value, &mut text)?;
    Some(text)
}

fn append(value: &Value, text: &mut Vec<u16>) -> Option<()> {
    match value {
        Value::Null => text.extend("null".encode_utf16()),
        Value::Number(number) => text.extend(double_to_string(*number).encode_utf16()),
        Value::Boolean(flag) => text.extend(flag.to_string().encode_utf16()),
        Value::Text(units) => text.extend_from_slice(units),
        Value::Date(millis) => text.extend(date_to_string(*millis)?.encode_utf16()),
        Value::List(items) => {
            text.push(u16::from(b'['));
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    text.extend(", ".encode_utf16());
                }
                append(item, text)?;
            }
            text.push(u16::from(b']'));
        }
        Value::Map(entries) => {
            text.push(u16::from(b'{'));
            for (index, (key, item)) in entries.as_ref()?.iter().enumerate() {
                if index > 0 {
                    text.extend(", ".encode_utf16());
                }
                text.extend_from_slice(key);
                text.push(u16::from(b'='));
                append(item, text)?;
            }
            text.push(u16::from(b'}'));
        }
    }
    Some(())
}
