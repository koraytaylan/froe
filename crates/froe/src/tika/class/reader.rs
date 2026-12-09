//! ASM 9.9.1's `ClassReader`, as far as `accept(visitor, SKIP_FRAMES |
//! SKIP_CODE)` reads a class for a visitor that visits no annotation,
//! field or method body: the constant pool, the class attributes, and the
//! field and method headers. Offsets are Java `int`s (wrapping), and any
//! read outside the class file is the `ArrayIndexOutOfBoundsException`
//! that fails the parse.

use super::super::sink::{Halt, Step};

/// Java's `String`: UTF-16 units.
pub(super) type JString = Vec<u16>;

/// The class file and the constant pool's layout.
pub(super) struct Reader<'a> {
    bytes: &'a [u8],
    /// `cpInfoOffsets`.
    offsets: Vec<i32>,
    /// `maxStringLength`: the size of the `charBuffer` strings decode into.
    pub(super) max_string_length: usize,
    /// `header`: the offset of the access flags.
    pub(super) header: i32,
    /// Whether the pool holds a `CONSTANT_Dynamic`.
    pub(super) has_constant_dynamic: bool,
    /// Work left before the parse is refused (see [`Reader::spend`]).
    budget: u64,
}

/// The `RuntimeException` (or `Error`) that fails the parse.
pub(super) fn fail<T>(reason: &str) -> Step<T> {
    Err(Halt::failed(format!(
        "TikaException: Failed to parse a Java class ({reason})"
    )))
}

/// Loop iterations (attribute and member headers, annotation values)
/// allowed: the counts are unsigned shorts, so a hostile class can make
/// ASM loop billions of times without failing.
const BUDGET: u64 = 20_000_000;

impl<'a> Reader<'a> {
    /// `new ClassReader(classFile)`.
    pub(super) fn new(bytes: &'a [u8]) -> Step<Self> {
        let mut reader = Self {
            bytes,
            offsets: Vec::new(),
            max_string_length: 0,
            header: 0,
            has_constant_dynamic: false,
            budget: BUDGET,
        };
        let version = reader.u16(6)? as u16 as i16;
        if version > 70 {
            return fail("Unsupported class file major version");
        }
        let count = reader.u16(8)?;
        reader.offsets = vec![0; usize::try_from(count).unwrap_or(0)];
        let mut index = 1;
        let mut offset: i32 = 10;
        let mut max_string = 0;
        let mut bootstrap = false;
        while index < count {
            reader.offsets[index as usize] = offset.wrapping_add(1);
            index += 1;
            let size = match reader.byte(offset)? {
                9 | 10 | 11 | 3 | 4 | 12 => 5,
                17 => {
                    bootstrap = true;
                    reader.has_constant_dynamic = true;
                    5
                }
                18 => {
                    bootstrap = true;
                    5
                }
                5 | 6 => {
                    index += 1;
                    9
                }
                1 => {
                    let size = 3 + reader.u16(offset.wrapping_add(1))?;
                    max_string = max_string.max(size);
                    size
                }
                15 => 4,
                7 | 8 | 16 | 19 | 20 => 3,
                _ => return fail("IllegalArgumentException: constant pool tag"),
            };
            offset = offset.wrapping_add(size);
        }
        reader.max_string_length = usize::try_from(max_string).unwrap_or(0);
        reader.header = offset;
        if bootstrap {
            reader.bootstrap_methods()?;
        }
        Ok(reader)
    }

    /// `classFileBuffer.length`.
    pub(super) fn len(&self) -> i64 {
        self.bytes.len() as i64
    }

    /// Counts a unit of work; refuses the parse past [`BUDGET`].
    pub(super) fn spend(&mut self) -> Step {
        self.budget = self.budget.checked_sub(1).ok_or_else(|| {
            Halt::unsupported(
                "a class whose attribute counts make ASM loop more than 20 million times",
            )
        })?;
        Ok(())
    }

    /// `classFileBuffer[offset] & 0xFF`.
    pub(super) fn byte(&self, offset: i32) -> Step<i32> {
        match usize::try_from(offset)
            .ok()
            .and_then(|offset| self.bytes.get(offset))
        {
            Some(&byte) => Ok(i32::from(byte)),
            None => fail("ArrayIndexOutOfBoundsException"),
        }
    }

    /// `readUnsignedShort`.
    pub(super) fn u16(&self, offset: i32) -> Step<i32> {
        Ok(self.byte(offset)? << 8 | self.byte(offset.wrapping_add(1))?)
    }

    /// `readInt`.
    pub(super) fn int(&self, offset: i32) -> Step<i32> {
        let mut value = 0i32;
        for step in 0..4 {
            value = value << 8 | self.byte(offset.wrapping_add(step))?;
        }
        Ok(value)
    }

    /// `readLong`.
    fn long(&self, offset: i32) -> Step<i64> {
        let high = i64::from(self.int(offset)?);
        let low = i64::from(self.int(offset.wrapping_add(4))?) & 0xFFFF_FFFF;
        Ok(high << 32 | low)
    }

    /// `cpInfoOffsets[index]`.
    pub(super) fn offset_of(&self, index: i32) -> Step<i32> {
        match usize::try_from(index)
            .ok()
            .and_then(|index| self.offsets.get(index))
        {
            Some(&offset) => Ok(offset),
            None => fail("ArrayIndexOutOfBoundsException"),
        }
    }

    /// `readUTF8(offset, charBuffer)`: null for index 0 (or offset 0).
    pub(super) fn utf8(&self, offset: i32) -> Step<Option<JString>> {
        let index = self.u16(offset)?;
        if offset == 0 || index == 0 {
            return Ok(None);
        }
        self.utf_entry(index).map(Some)
    }

    /// `readUtf(constantPoolEntryIndex, charBuffer)`: the entry's bytes as
    /// modified UTF-8, whatever its tag.
    pub(super) fn utf_entry(&self, index: i32) -> Step<JString> {
        let offset = self.offset_of(index)?;
        let length = self.u16(offset)?;
        self.utf(offset.wrapping_add(2), length, self.max_string_length)
    }

    /// `readUtf(utfOffset, utfLength, charBuffer)`, the buffer
    /// `buffer_length` units long.
    pub(super) fn utf(&self, offset: i32, length: i32, buffer_length: usize) -> Step<JString> {
        let mut current = offset;
        let end = offset.wrapping_add(length);
        let mut out = Vec::new();
        while current < end {
            let byte = self.byte(current)?;
            current = current.wrapping_add(1);
            let unit = if byte & 0x80 == 0 {
                byte & 0x7F
            } else if byte & 0xE0 == 0xC0 {
                let next = self.byte(current)?;
                current = current.wrapping_add(1);
                ((byte & 0x1F) << 6) + (next & 0x3F)
            } else {
                let second = self.byte(current)?;
                let third = self.byte(current.wrapping_add(1))?;
                current = current.wrapping_add(2);
                ((byte & 0xF) << 12) + ((second & 0x3F) << 6) + (third & 0x3F)
            };
            if out.len() >= buffer_length {
                return fail("ArrayIndexOutOfBoundsException in readUtf");
            }
            out.push(unit as u16);
        }
        Ok(out)
    }

    /// `readClass` / `readModule` / `readStringish`.
    pub(super) fn class(&self, offset: i32) -> Step<Option<JString>> {
        let index = self.u16(offset)?;
        self.utf8(self.offset_of(index)?)
    }

    /// `getFirstAttributeOffset`.
    pub(super) fn first_attribute_offset(&mut self) -> Step<i32> {
        let header = self.header;
        let interfaces = self.u16(header.wrapping_add(6))?;
        let mut offset = header.wrapping_add(8).wrapping_add(interfaces * 2);
        for _ in 0..2 {
            let members = self.u16(offset)?;
            offset = offset.wrapping_add(2);
            for _ in 0..members {
                let attributes = self.u16(offset.wrapping_add(6))?;
                offset = offset.wrapping_add(8);
                for _ in 0..attributes {
                    self.spend()?;
                    let length = self.int(offset.wrapping_add(2))?;
                    offset = offset.wrapping_add(6).wrapping_add(length);
                }
            }
        }
        Ok(offset.wrapping_add(2))
    }

    /// `readBootstrapMethodsAttribute`: only its failures matter here.
    fn bootstrap_methods(&mut self) -> Step {
        let mut offset = self.first_attribute_offset()?;
        let count = self.u16(offset.wrapping_sub(2))?;
        for _ in 0..count {
            self.spend()?;
            let name = self.utf8(offset)?;
            let length = self.int(offset.wrapping_add(2))?;
            offset = offset.wrapping_add(6);
            if name
                .as_deref()
                .is_some_and(|name| is(name, "BootstrapMethods"))
            {
                let methods = self.u16(offset)?;
                let mut method = offset.wrapping_add(2);
                for _ in 0..methods {
                    self.spend()?;
                    let arguments = self.u16(method.wrapping_add(2))?;
                    method = method.wrapping_add(4).wrapping_add(arguments * 2);
                }
                return Ok(());
            }
            offset = offset.wrapping_add(length);
        }
        fail("IllegalArgumentException: no BootstrapMethods attribute")
    }

    /// `readAttribute` for an attribute no prototype reads: a copy of its
    /// bytes.
    pub(super) fn unknown_attribute(&self, offset: i32, length: i32) -> Step {
        if i64::from(length) > self.len() - i64::from(offset) {
            return fail("IllegalArgumentException: attribute length");
        }
        if length < 0 {
            return fail("NegativeArraySizeException");
        }
        if length > 0 {
            // `System.arraycopy` from `offset`.
            self.byte(offset)?;
        }
        Ok(())
    }

    /// `readConst(index, charBuffer)` as the field's `ConstantValue`,
    /// already `toString`-ed; `None` for a null value.
    pub(super) fn constant(&self, index: i32) -> Step<Option<JString>> {
        let offset = self.offset_of(index)?;
        let text = |text: String| Ok(Some(text.encode_utf16().collect()));
        match self.byte(offset.wrapping_sub(1))? {
            3 => text(self.int(offset)?.to_string()),
            4 => text(super::super::javanum::float_to_string(f32::from_bits(
                self.int(offset)? as u32,
            ))),
            5 => text(self.long(offset)?.to_string()),
            6 => text(super::super::javanum::double_to_string(f64::from_bits(
                self.long(offset)? as u64,
            ))),
            // `Type.getObjectType(name).toString()`: the descriptor.
            7 => {
                let Some(name) = self.utf8(offset)? else {
                    return fail("NullPointerException");
                };
                if name.is_empty() {
                    return fail("StringIndexOutOfBoundsException");
                }
                if name[0] == u16::from(b'[') {
                    return Ok(Some(name));
                }
                let mut descriptor = vec![u16::from(b'L')];
                descriptor.extend(name);
                descriptor.push(u16::from(b';'));
                Ok(Some(descriptor))
            }
            8 => self.utf8(offset),
            // `Type.getMethodType(descriptor).toString()`.
            16 => match self.utf8(offset)? {
                Some(descriptor) => Ok(Some(descriptor)),
                None => fail("NullPointerException"),
            },
            15 => self.handle(offset).map(Some),
            17 => Err(Halt::unsupported(
                "a field whose ConstantValue is a dynamic constant, which froe does not resolve",
            )),
            _ => fail("IllegalArgumentException: constant tag"),
        }
    }

    /// A `CONSTANT_MethodHandle` as `Handle.toString`.
    fn handle(&self, offset: i32) -> Step<JString> {
        let kind = self.byte(offset)?;
        let reference = self.offset_of(self.u16(offset.wrapping_add(1))?)?;
        let name_and_type = self.offset_of(self.u16(reference.wrapping_add(2))?)?;
        let owner = self.class(reference)?;
        let name = self.utf8(name_and_type)?;
        let descriptor = self.utf8(name_and_type.wrapping_add(2))?;
        let interface = self.byte(reference.wrapping_sub(1))? == 11;
        let null = || "null".encode_utf16().collect::<JString>();
        let mut out = owner.unwrap_or_else(null);
        out.push(u16::from(b'.'));
        out.extend(name.unwrap_or_else(null));
        out.extend(descriptor.unwrap_or_else(null));
        out.extend(format!(" ({kind}{})", if interface { " itf" } else { "" }).encode_utf16());
        Ok(out)
    }

    /// `readElementValues(null, offset, named, charBuffer)`.
    pub(super) fn skip_element_values(
        &mut self,
        offset: i32,
        named: bool,
        depth: u32,
    ) -> Step<i32> {
        if depth > 1000 {
            return Err(Halt::undecidable(
                crate::tika::Undecidable::StackDepth,
                "annotation values nested more than 1000 deep, where the image's stack may \
                 overflow",
            ));
        }
        let count = self.u16(offset)?;
        let mut current = offset.wrapping_add(2);
        for _ in 0..count {
            self.spend()?;
            if named {
                self.utf8(current)?;
                current = current.wrapping_add(2);
            }
            current = match self.byte(current)? {
                0x65 => current.wrapping_add(5),
                0x40 => self.skip_element_values(current.wrapping_add(3), true, depth + 1)?,
                0x5B => self.skip_element_values(current.wrapping_add(1), false, depth + 1)?,
                _ => current.wrapping_add(3),
            };
        }
        Ok(current)
    }

    /// `readTypeAnnotationTarget` outside a method: the offset after the
    /// target and its type path.
    pub(super) fn type_annotation_target(&self, offset: i32) -> Step<i32> {
        let target = self.int(offset)?;
        let mut current = offset;
        match (target as u32) >> 24 {
            0x00 | 0x01 | 0x16 => current = current.wrapping_add(2),
            0x13..=0x15 => current = current.wrapping_add(1),
            0x40 | 0x41 => {
                let table = self.u16(current.wrapping_add(1))?;
                current = current.wrapping_add(3);
                if table > 0 {
                    self.u16(current)?;
                    self.u16(current.wrapping_add(2))?;
                    self.u16(current.wrapping_add(4))?;
                    // `createLabel` on the null label array of a class.
                    return fail("NullPointerException in createLabel");
                }
            }
            0x47..=0x4B => current = current.wrapping_add(4),
            0x10..=0x12 | 0x17 | 0x42..=0x46 => current = current.wrapping_add(3),
            _ => return fail("IllegalArgumentException: type annotation target"),
        }
        let path = self.byte(current)?;
        Ok(current.wrapping_add(1).wrapping_add(2 * path))
    }
}

/// Whether the Java string is the ASCII `text`.
pub(super) fn is(string: &[u16], text: &str) -> bool {
    string.len() == text.len()
        && string
            .iter()
            .zip(text.bytes())
            .all(|(&unit, byte)| unit == u16::from(byte))
}
