//! ASM 9.9.1's `ClassReader`, as far as `accept(visitor, SKIP_FRAMES |
//! SKIP_CODE)` reads a class for a visitor that visits no annotation,
//! field or method body: the constant pool, the class attributes, and the
//! field and method headers. Offsets are Java `int`s (wrapping), and any
//! read outside the class file is the `ArrayIndexOutOfBoundsException`
//! that fails the parse.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use super::super::sink::{Halt, Step};
use crate::tika::Undecidable;

/// Java's `String`: UTF-16 units.
pub(super) type JString = Vec<u16>;

/// Maximum cumulative bytes of distinct decoded `CONSTANT_Utf8` entries
/// cached on [`Reader`].
const MAX_UTF8_BYTES: usize = 64 << 20;

/// Maximum cumulative newly-allocated UTF-16 units across decoded
/// constant-pool entries cached by [`Reader::constant`].
const MAX_CONSTANT_UNITS: usize = MAX_UTF8_BYTES / 2;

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
    /// `bootstrapMethodOffsets`.
    bootstrap_offsets: Vec<i32>,
    /// `constantDynamicValues`, `toString`-ed: each dynamic constant is
    /// built once and shared via [`Rc`].
    dynamics: RefCell<HashMap<i32, Rc<[u16]>>>,
    /// Total UTF-16 units stored across `dynamics`.
    dynamic_units: Cell<usize>,
    /// Interned decoded `CONSTANT_Utf8` entries by constant pool index.
    utf8_cache: RefCell<HashMap<i32, Rc<[u16]>>>,
    /// Cumulative decoded UTF-16 byte size across `utf8_cache`.
    utf8_bytes: Cell<usize>,
    /// Interned decoded [`Reader::constant`] entries by constant pool index.
    constants: RefCell<HashMap<i32, Option<Rc<[u16]>>>>,
    /// Cumulative newly-allocated UTF-16 units across `constants`.
    constant_units: Cell<usize>,
    /// `getFirstAttributeOffset()`, once computed.
    first_attribute: Option<i32>,
}

/// The `RuntimeException` (or `Error`) that fails the parse.
pub(super) fn fail<T>(reason: &str) -> Step<T> {
    Err(Halt::failed(format!(
        "TikaException: Failed to parse a Java class ({reason})"
    )))
}

/// The most bytes of unknown attributes one attribute loop is taken to
/// hold (`Attribute.read` copies each one, and the copies stay chained
/// until the loop's member or class is visited): what happens past it (an
/// `OutOfMemoryError`) depends on the JVM's heap.
const RETAINED_LIMIT: u64 = 64 << 20;

/// What an attribute holds on to: the copy of an unknown attribute and
/// its `Attribute` object.
pub(super) fn retained(length: i32) -> u64 {
    u64::try_from(length).unwrap_or(0) + 64
}

/// How deep `readConstantDynamic` is taken to recurse before the image's
/// stack may overflow.
const DYNAMIC_DEPTH: usize = 1000;

/// Maximum UTF-16 units permitted for a single `CONSTANT_Dynamic` string
/// or in aggregate across `Reader::dynamics`.
const MAX_DYNAMIC_UNITS: usize = 1 << 20;

/// Runs `count` iterations of an attribute loop from `start`: `step` reads
/// the attribute at an offset and gives the next offset and what it
/// retains (see [`retained`]). An iteration's effects depend on its offset
/// alone and repeat idempotently (a flag set, an offset or value
/// recorded), so once an offset comes back the whole periods left change
/// nothing but the bytes retained, and they are not run. The counts are
/// unsigned shorts and a negative length can point an attribute back at
/// itself: ASM loops through such cycles billions of times, and finishes.
///
/// # Errors
///
/// The first iteration's failure; [`Undecidable::Heap`] once the bytes
/// retained pass [`RETAINED_LIMIT`].
pub(super) fn attribute_loop(
    count: i32,
    start: i32,
    mut step: impl FnMut(i32) -> Step<(i32, u64)>,
) -> Step<i32> {
    let heap = |retained: u64| {
        if retained > RETAINED_LIMIT {
            Err(Halt::undecidable(
                Undecidable::Heap,
                "unknown class attributes whose copies ASM holds at once pass 64 MiB",
            ))
        } else {
            Ok(())
        }
    };
    let mut seen: Option<HashMap<i32, (i32, u64)>> = Some(HashMap::new());
    let (mut offset, mut done, mut retained) = (start, 0, 0_u64);
    while done < count {
        if let Some(map) = seen.as_mut()
            && let Some((then, retained_then)) = map.insert(offset, (done, retained))
        {
            let period = done - then;
            let periods = (count - done) / period;
            let per_period = retained - retained_then;
            retained = retained.saturating_add(per_period.saturating_mul(periods as u64));
            heap(retained)?;
            done += periods * period;
            seen = None;
            continue;
        }
        let (next, kept) = step(offset)?;
        retained = retained.saturating_add(kept);
        heap(retained)?;
        offset = next;
        done += 1;
    }
    Ok(offset)
}

impl<'a> Reader<'a> {
    /// `new ClassReader(classFile)`.
    pub(super) fn new(bytes: &'a [u8]) -> Step<Self> {
        let mut reader = Self {
            bytes,
            offsets: Vec::new(),
            max_string_length: 0,
            header: 0,
            has_constant_dynamic: false,
            bootstrap_offsets: Vec::new(),
            dynamics: RefCell::new(HashMap::new()),
            dynamic_units: Cell::new(0),
            utf8_cache: RefCell::new(HashMap::new()),
            utf8_bytes: Cell::new(0),
            constants: RefCell::new(HashMap::new()),
            constant_units: Cell::new(0),
            first_attribute: None,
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
    pub(super) fn utf8(&self, offset: i32) -> Step<Option<Rc<[u16]>>> {
        let index = self.u16(offset)?;
        if offset == 0 || index == 0 {
            return Ok(None);
        }
        self.utf_entry(index).map(Some)
    }

    /// `readUtf(constantPoolEntryIndex, charBuffer)`: the entry's bytes as
    /// modified UTF-8, whatever its tag, interned per constant pool index.
    pub(super) fn utf_entry(&self, index: i32) -> Step<Rc<[u16]>> {
        if let Some(cached) = self.utf8_cache.borrow().get(&index) {
            return Ok(Rc::clone(cached));
        }
        let offset = self.offset_of(index)?;
        let length = self.u16(offset)?;
        let decoded = self.utf(offset.wrapping_add(2), length, self.max_string_length)?;
        let bytes = decoded.len().saturating_mul(std::mem::size_of::<u16>());
        let total = self.utf8_bytes.get().saturating_add(bytes);
        if total > MAX_UTF8_BYTES {
            return Err(Halt::undecidable(
                Undecidable::Heap,
                "decoded CONSTANT_Utf8 strings exceed 64 MiB heap limit",
            ));
        }
        self.utf8_bytes.set(total);
        let interned: Rc<[u16]> = Rc::from(decoded);
        self.utf8_cache
            .borrow_mut()
            .insert(index, Rc::clone(&interned));
        Ok(interned)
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
    pub(super) fn class(&self, offset: i32) -> Step<Option<Rc<[u16]>>> {
        let index = self.u16(offset)?;
        self.utf8(self.offset_of(index)?)
    }

    /// `getFirstAttributeOffset`: its result is the same every time (the
    /// members it walks may repeat, see [`attribute_loop`]).
    pub(super) fn first_attribute_offset(&mut self) -> Step<i32> {
        if let Some(offset) = self.first_attribute {
            return Ok(offset);
        }
        let header = self.header;
        let interfaces = self.u16(header.wrapping_add(6))?;
        let mut offset = header.wrapping_add(8).wrapping_add(interfaces * 2);
        let mut ends: HashMap<i32, i32> = HashMap::new();
        for _ in 0..2 {
            let members = self.u16(offset)?;
            offset = offset.wrapping_add(2);
            for _ in 0..members {
                if let Some(&end) = ends.get(&offset) {
                    offset = end;
                    continue;
                }
                let attributes = self.u16(offset.wrapping_add(6))?;
                let end = attribute_loop(attributes, offset.wrapping_add(8), |at| {
                    let length = self.int(at.wrapping_add(2))?;
                    Ok((at.wrapping_add(6).wrapping_add(length), 0))
                })?;
                ends.insert(offset, end);
                offset = end;
            }
        }
        let offset = offset.wrapping_add(2);
        self.first_attribute = Some(offset);
        Ok(offset)
    }

    /// `readBootstrapMethodsAttribute`: `bootstrapMethodOffsets`.
    fn bootstrap_methods(&mut self) -> Step {
        let mut offset = self.first_attribute_offset()?;
        let count = self.u16(offset.wrapping_sub(2))?;
        let mut seen = std::collections::HashSet::new();
        for _ in 0..count {
            // An offset met again: the cycle holds no `BootstrapMethods`,
            // and repeats until the count runs out.
            if !seen.insert(offset) {
                break;
            }
            let name = self.utf8(offset)?;
            let length = self.int(offset.wrapping_add(2))?;
            offset = offset.wrapping_add(6);
            if name
                .as_deref()
                .is_some_and(|name| is(name, "BootstrapMethods"))
            {
                let methods = self.u16(offset)?;
                let mut method = offset.wrapping_add(2);
                let mut offsets = Vec::with_capacity(usize::try_from(methods).unwrap_or(0));
                for _ in 0..methods {
                    offsets.push(method);
                    let arguments = self.u16(method.wrapping_add(2))?;
                    method = method.wrapping_add(4).wrapping_add(arguments * 2);
                }
                self.bootstrap_offsets = offsets;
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

    /// Charges `units` newly-allocated UTF-16 units against [`MAX_CONSTANT_UNITS`].
    fn charge_constant_units(&self, units: usize) -> Step {
        let total = self.constant_units.get().saturating_add(units);
        if total > MAX_CONSTANT_UNITS {
            return Err(Halt::undecidable(
                Undecidable::Heap,
                "decoded constant-pool entries exceed 64 MiB heap limit",
            ));
        }
        self.constant_units.set(total);
        Ok(())
    }

    /// `readConst(index, charBuffer)` as the field's `ConstantValue`,
    /// already `toString`-ed; `None` for a null value.
    pub(super) fn constant(&self, index: i32) -> Step<Option<Rc<[u16]>>> {
        self.constant_in(index, &mut Vec::new())
    }

    /// [`Reader::constant`] inside the dynamic constants `building`.
    fn constant_in(&self, index: i32, building: &mut Vec<i32>) -> Step<Option<Rc<[u16]>>> {
        if let Some(cached) = self.constants.borrow().get(&index) {
            return Ok(cached.clone());
        }
        let offset = self.offset_of(index)?;
        let text = |text: String| -> Step<Option<Rc<[u16]>>> {
            let units: Vec<u16> = text.encode_utf16().collect();
            self.charge_constant_units(units.len())?;
            Ok(Some(Rc::from(units)))
        };
        let decoded = match self.byte(offset.wrapping_sub(1))? {
            3 => text(self.int(offset)?.to_string())?,
            4 => text(super::super::javanum::float_to_string(f32::from_bits(
                self.int(offset)? as u32,
            )))?,
            5 => text(self.long(offset)?.to_string())?,
            6 => text(super::super::javanum::double_to_string(f64::from_bits(
                self.long(offset)? as u64,
            )))?,
            // `Type.getObjectType(name).toString()`: the descriptor.
            7 => {
                let Some(name) = self.utf8(offset)? else {
                    return fail("NullPointerException");
                };
                if name.is_empty() {
                    return fail("StringIndexOutOfBoundsException");
                }
                if name[0] == u16::from(b'[') {
                    Some(name)
                } else {
                    let len = name.len().saturating_add(2);
                    self.charge_constant_units(len)?;
                    let mut descriptor = Vec::with_capacity(len);
                    descriptor.push(u16::from(b'L'));
                    descriptor.extend_from_slice(&name);
                    descriptor.push(u16::from(b';'));
                    Some(Rc::from(descriptor))
                }
            }
            8 => self.utf8(offset)?,
            // `Type.getMethodType(descriptor).toString()`.
            16 => match self.utf8(offset)? {
                Some(descriptor) => Some(descriptor),
                None => return fail("NullPointerException"),
            },
            15 => Some(Rc::from(self.handle(offset)?)),
            17 => Some(self.dynamic(index, building)?),
            _ => return fail("IllegalArgumentException: constant tag"),
        };
        self.constants.borrow_mut().insert(index, decoded.clone());
        Ok(decoded)
    }

    /// `readConstantDynamic(index, charBuffer)` as `ConstantDynamic.toString`:
    /// `name : descriptor handle [arguments]`. ASM caches a constant only
    /// once built, so one among its own arguments recurses until the stack
    /// overflows.
    fn dynamic(&self, index: i32, building: &mut Vec<i32>) -> Step<Rc<[u16]>> {
        if let Some(built) = self.dynamics.borrow().get(&index) {
            return Ok(Rc::clone(built));
        }
        if building.contains(&index) {
            // A dynamic constant among its own arguments: the recursion
            // never ends, whatever the stack.
            return Err(Halt::failed("java.lang.StackOverflowError"));
        }
        if building.len() >= DYNAMIC_DEPTH {
            return Err(Halt::undecidable(
                Undecidable::StackDepth,
                "dynamic constants nested more than 1000 deep, where the image's stack may \
                 overflow",
            ));
        }
        building.push(index);
        let offset = self.offset_of(index)?;
        let name_and_type = self.offset_of(self.u16(offset.wrapping_add(2))?)?;
        let name = self.utf8(name_and_type)?;
        let descriptor = self.utf8(name_and_type.wrapping_add(2))?;
        let Some(&method) = usize::try_from(self.u16(offset)?)
            .ok()
            .and_then(|method| self.bootstrap_offsets.get(method))
        else {
            return fail("ArrayIndexOutOfBoundsException");
        };
        let handle_index = self.u16(method)?;
        let handle = self.constant_in(handle_index, building)?;
        // `(Handle)`: the cast of whatever `readConst` built.
        let null_units: JString = "null".encode_utf16().collect();
        let tag = self.byte(self.offset_of(handle_index)?.wrapping_sub(1))?;
        let handle_slice = match (tag, handle.as_deref()) {
            (15, Some(handle)) => handle,
            // A null string casts.
            (_, None) => &null_units,
            _ => return fail("ClassCastException"),
        };
        let check_units = |units: usize| -> Step {
            if units > MAX_DYNAMIC_UNITS {
                Err(Halt::undecidable(
                    Undecidable::Heap,
                    "CONSTANT_Dynamic expansion exceeds heap limit",
                ))
            } else {
                Ok(())
            }
        };
        let mut out = name.as_deref().unwrap_or(&null_units).to_vec();
        out.extend(" : ".encode_utf16());
        let desc = descriptor.as_deref().unwrap_or(&null_units);
        check_units(out.len().saturating_add(desc.len()))?;
        out.extend_from_slice(desc);
        check_units(
            out.len()
                .saturating_add(3)
                .saturating_add(handle_slice.len()),
        )?;
        out.push(u16::from(b' '));
        out.extend_from_slice(handle_slice);
        out.extend(" [".encode_utf16());
        let arguments = self.u16(method.wrapping_add(2))?;
        for argument in 0..arguments {
            if argument > 0 {
                check_units(out.len().saturating_add(2))?;
                out.extend(", ".encode_utf16());
            }
            let at = method.wrapping_add(4).wrapping_add(2 * argument);
            let value = self.constant_in(self.u16(at)?, building)?;
            let value_slice = value.as_deref().unwrap_or(&null_units);
            check_units(out.len().saturating_add(value_slice.len()))?;
            out.extend_from_slice(value_slice);
        }
        check_units(out.len().saturating_add(1))?;
        out.push(u16::from(b']'));
        building.pop();
        let total = self.dynamic_units.get().saturating_add(out.len());
        check_units(total)?;
        self.dynamic_units.set(total);
        let shared: Rc<[u16]> = Rc::from(out);
        self.dynamics.borrow_mut().insert(index, Rc::clone(&shared));
        Ok(shared)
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
        let suffix = format!(" ({kind}{})", if interface { " itf" } else { "" });
        let null_len = 4_usize;
        let total_len = owner
            .as_deref()
            .map_or(null_len, <[u16]>::len)
            .saturating_add(1)
            .saturating_add(name.as_deref().map_or(null_len, <[u16]>::len))
            .saturating_add(descriptor.as_deref().map_or(null_len, <[u16]>::len))
            .saturating_add(suffix.encode_utf16().count());
        self.charge_constant_units(total_len)?;
        let null = || "null".encode_utf16().collect::<JString>();
        let mut out = Vec::with_capacity(total_len);
        match owner.as_deref() {
            Some(owner) => out.extend_from_slice(owner),
            None => out.extend(null()),
        }
        out.push(u16::from(b'.'));
        match name.as_deref() {
            Some(name) => out.extend_from_slice(name),
            None => out.extend(null()),
        }
        match descriptor.as_deref() {
            Some(descriptor) => out.extend_from_slice(descriptor),
            None => out.extend(null()),
        }
        out.extend(suffix.encode_utf16());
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
