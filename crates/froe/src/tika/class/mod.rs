//! Tika 1.28.5's `asm.ClassParser` (`XHTMLClassVisitor`) over the ASM the
//! image's bundle wires, 9.9.1: a Java class file as an outline of its
//! declarations.
//!
//! The visitor asks for API `ASM7`, so a class with a `Record` attribute
//! (any component) or a `PermittedSubclasses` attribute (any subclass)
//! fails: ASM's default visitor methods throw for older APIs. Class access
//! flags are written with the method keywords, so `ACC_SUPER` prints as
//! `synchronized`; a class in the default package strips a `null.` prefix
//! from type names.
//!
//! ASM reads the stream through a buffer sized by `available()` (4096 when
//! that is under 256); a class read in one chunk is the buffer itself, so
//! a class shorter than the buffer is zero-padded to it. On Oak's segment
//! binaries ([`BlobStream::segment`], the default) a class of under 256
//! bytes is padded to 4096 and no other is; [`parse_class_from`] takes the
//! stream.

mod reader;
mod types;

use super::metadata::{Metadata, TITLE};
use super::oakstream::BlobStream;
use super::sink::{Document, Halt, Step};
use super::{ExtractionError, Options, Undecidable};
use reader::{JString, Reader, attribute_loop, fail, is, retained};
use std::collections::HashMap;
use std::rc::Rc;
use types::Type;

/// The text the image's Tika writes for a Java class file: `content`
/// parsed as `media_type` (`application/java-vm`) by `ClassParser`, as
/// [`super::parse`] does.
///
/// # Errors
///
/// As [`super::parse`].
pub fn parse_class(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<super::JavaString, ExtractionError> {
    super::embedded::parse_leaf(
        content,
        media_type,
        metadata,
        options,
        "org.apache.tika.parser.asm.ClassParser",
        parse,
    )
}

/// [`parse_class`] over the stream `stream` (whose `available()` sizes
/// ASM's buffer).
///
/// # Errors
///
/// As [`super::parse`].
pub fn parse_class_from(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
    stream: BlobStream,
) -> Result<super::JavaString, ExtractionError> {
    super::embedded::parse_leaf(
        content,
        media_type,
        metadata,
        options,
        "org.apache.tika.parser.asm.ClassParser",
        |content, document, _| parse_from(content, document, stream),
    )
}

const ACC_PUBLIC: i32 = 0x0001;
const ACC_PRIVATE: i32 = 0x0002;
const ACC_PROTECTED: i32 = 0x0004;
const ACC_STATIC: i32 = 0x0008;
const ACC_FINAL: i32 = 0x0010;
const ACC_SYNCHRONIZED: i32 = 0x0020;
const ACC_VOLATILE: i32 = 0x0040;
const ACC_TRANSIENT: i32 = 0x0080;
const ACC_NATIVE: i32 = 0x0100;
const ACC_INTERFACE: i32 = 0x0200;
const ACC_ABSTRACT: i32 = 0x0400;
const ACC_SYNTHETIC: i32 = 0x1000;
const ACC_ENUM: i32 = 0x4000;

/// The leaf parser's `parse`, for `registry::run`.
pub(crate) fn parse(content: &[u8], document: &mut Document<'_>, _options: Options<'_>) -> Step {
    parse_from(content, document, BlobStream::segment(content.len() as u64))
}

/// `ClassParser.parse` over `stream`.
pub(crate) fn parse_from(content: &[u8], document: &mut Document<'_>, stream: BlobStream) -> Step {
    document.bytes_read = content.len() as u64;
    // `ClassReader.readStream`: the buffer is `available()` bytes, but 4096
    // when that is under 256 and at most 1 MiB; a class read in one chunk
    // (reads fill the buffer) is the buffer itself, zero-padded.
    let available = stream.available(content.len());
    let size = if available < 256 {
        4096
    } else {
        available.min(1 << 20)
    };
    let padded;
    let bytes = if content.len() < size {
        padded = [content, &vec![0; size - content.len()]].concat();
        &padded[..]
    } else {
        content
    };
    let mut reader = Reader::new(bytes)?;
    accept(&mut reader, document)
}

/// Maximum cumulative `Exceptions` entries decoded across a class.
const MAX_EXCEPTIONS_ENTRIES: usize = 4_000_000;

/// Memoized `Exceptions` lists by attribute payload offset, and total
/// entries read across the class.
type ExceptionList = Rc<[Option<Rc<[u16]>>]>;

#[derive(Default)]
struct ExceptionsState {
    by_offset: HashMap<i32, ExceptionList>,
    entries: usize,
}

/// The visitor's state.
struct Visitor<'d, 'm> {
    document: &'d mut Document<'m>,
    /// `type`.
    class: Option<Type>,
    /// `packageName`.
    package: Option<JString>,
    /// What reading each member found, by its offset and kind: members
    /// can repeat (see [`attribute_loop`]), and reading one is pure.
    members: HashMap<(i32, bool), Member>,
    /// Shared `Exceptions` attribute decoding state across the class.
    exceptions: ExceptionsState,
}

/// What `readField` / `readMethod` read of a member before visiting it.
#[derive(Clone)]
struct Member {
    access: i32,
    name: Option<Rc<[u16]>>,
    descriptor: Option<Rc<[u16]>>,
    value: Option<Rc<[u16]>>,
    exceptions: Option<ExceptionList>,
    /// The offset after the member.
    end: i32,
}

/// Maximum cumulative `SourceDebugExtension` bytes decoded across a class.
const MAX_SOURCE_DEBUG_BYTES: usize = 64 << 20;

/// Decodes a `SourceDebugExtension` attribute while enforcing the
/// cumulative [`MAX_SOURCE_DEBUG_BYTES`] budget across the class.
fn read_source_debug_extension(
    reader: &Reader<'_>,
    attribute: i32,
    length: i32,
    decoded_bytes: &mut usize,
) -> Step {
    if i64::from(length) > reader.len() - i64::from(attribute) {
        return fail("IllegalArgumentException: SourceDebugExtension length");
    }
    let Ok(buffer) = usize::try_from(length) else {
        return fail("NegativeArraySizeException");
    };
    let total = decoded_bytes.saturating_add(buffer);
    if total > MAX_SOURCE_DEBUG_BYTES {
        return Err(Halt::undecidable(
            Undecidable::Hang,
            "cumulative SourceDebugExtension bytes exceed 64 MiB",
        ));
    }
    *decoded_bytes = total;
    reader.utf(attribute, length, buffer)?;
    Ok(())
}

/// `ClassReader.accept(visitor, SKIP_FRAMES | SKIP_CODE)`.
fn accept(reader: &mut Reader<'_>, document: &mut Document<'_>) -> Step {
    let header = reader.header;
    let mut access = reader.u16(header)?;
    let this_class = reader.class(header.wrapping_add(2))?;
    let super_class = reader.class(header.wrapping_add(4))?;
    let interface_count = reader.u16(header.wrapping_add(6))?;
    let mut offset = header.wrapping_add(8);
    let mut interfaces = Vec::new();
    for _ in 0..interface_count {
        interfaces.push(reader.class(offset)?);
        offset = offset.wrapping_add(2);
    }
    let mut at = Attributes::default();
    let first = reader.first_attribute_offset()?;
    let count = reader.u16(first.wrapping_sub(2))?;
    let mut source_debug_bytes = 0usize;
    attribute_loop(count, first, |mut attribute| {
        let mut kept = 0;
        let name = reader.utf8(attribute)?;
        let length = reader.int(attribute.wrapping_add(2))?;
        attribute = attribute.wrapping_add(6);
        let name = name.as_deref().unwrap_or(&[]);
        if is(name, "SourceFile") || is(name, "Signature") {
            reader.utf8(attribute)?;
        } else if is(name, "InnerClasses") {
            at.inner_classes = attribute;
        } else if is(name, "EnclosingMethod") {
            at.enclosing_method = attribute;
        } else if is(name, "NestHost") || is(name, "ModuleMainClass") {
            reader.class(attribute)?;
        } else if is(name, "NestMembers") {
            at.nest_members = attribute;
        } else if is(name, "PermittedSubclasses") {
            at.permitted_subclasses = attribute;
        } else if is(name, "RuntimeVisibleAnnotations") {
            at.annotations[0] = attribute;
        } else if is(name, "RuntimeVisibleTypeAnnotations") {
            at.type_annotations[0] = attribute;
        } else if is(name, "Deprecated") || is(name, "ModulePackages") {
        } else if is(name, "Synthetic") {
            access |= ACC_SYNTHETIC;
        } else if is(name, "SourceDebugExtension") {
            read_source_debug_extension(reader, attribute, length, &mut source_debug_bytes)?;
        } else if is(name, "RuntimeInvisibleAnnotations") {
            at.annotations[1] = attribute;
        } else if is(name, "RuntimeInvisibleTypeAnnotations") {
            at.type_annotations[1] = attribute;
        } else if is(name, "Record") {
            at.record = attribute;
        } else if is(name, "Module") {
            at.module = attribute;
        } else if !is(name, "BootstrapMethods") {
            reader.unknown_attribute(attribute, length)?;
            kept = retained(length);
        }
        Ok((attribute.wrapping_add(length), kept))
    })?;
    // `readInt(cpInfoOffsets[1] - 7)`: the version.
    reader.int(reader.offset_of(1)?.wrapping_sub(7))?;
    let mut visitor = Visitor {
        document,
        class: None,
        package: None,
        members: HashMap::new(),
        exceptions: ExceptionsState::default(),
    };
    visitor.visit(
        access,
        this_class.as_deref(),
        super_class.as_deref(),
        &interfaces,
    )?;
    class_attributes(reader, &at)?;
    for fields in [true, false] {
        let members = reader.u16(offset)?;
        offset = offset.wrapping_add(2);
        for _ in 0..members {
            offset = visitor.member(reader, offset, fields)?;
        }
    }
    visitor.visit_end()
}

/// The class attribute offsets `accept` visits after `visit`.
#[derive(Default)]
struct Attributes {
    inner_classes: i32,
    enclosing_method: i32,
    nest_members: i32,
    permitted_subclasses: i32,
    annotations: [i32; 2],
    type_annotations: [i32; 2],
    record: i32,
    module: i32,
}

/// What `accept` reads of the class attributes after `visit`, in order.
fn class_attributes(reader: &mut Reader<'_>, at: &Attributes) -> Step {
    if at.module != 0 {
        reader.class(at.module)?;
        reader.u16(at.module.wrapping_add(2))?;
        reader.utf8(at.module.wrapping_add(4))?;
    }
    if at.enclosing_method != 0 {
        reader.class(at.enclosing_method)?;
        let method = reader.u16(at.enclosing_method.wrapping_add(2))?;
        if method != 0 {
            let offset = reader.offset_of(method)?;
            reader.utf8(offset)?;
            reader.utf8(offset.wrapping_add(2))?;
        }
    }
    for &annotations in &at.annotations {
        if annotations != 0 {
            let count = reader.u16(annotations)?;
            let mut offset = annotations.wrapping_add(2);
            for _ in 0..count {
                reader.utf8(offset)?;
                offset = reader.skip_element_values(offset.wrapping_add(2), true, 0)?;
            }
        }
    }
    for &annotations in &at.type_annotations {
        if annotations != 0 {
            let count = reader.u16(annotations)?;
            let mut offset = annotations.wrapping_add(2);
            for _ in 0..count {
                offset = reader.type_annotation_target(offset)?;
                reader.utf8(offset)?;
                offset = reader.skip_element_values(offset.wrapping_add(2), true, 0)?;
            }
        }
    }
    if at.nest_members != 0 {
        let count = reader.u16(at.nest_members)?;
        for member in 0..count {
            reader.class(at.nest_members.wrapping_add(2 + 2 * member))?;
        }
    }
    if at.permitted_subclasses != 0 && reader.u16(at.permitted_subclasses)? > 0 {
        reader.class(at.permitted_subclasses.wrapping_add(2))?;
        return fail("UnsupportedOperationException: PermittedSubclasses requires ASM9");
    }
    if at.inner_classes != 0 {
        let count = reader.u16(at.inner_classes)?;
        let mut offset = at.inner_classes.wrapping_add(2);
        for _ in 0..count {
            reader.class(offset)?;
            reader.class(offset.wrapping_add(2))?;
            reader.utf8(offset.wrapping_add(4))?;
            reader.u16(offset.wrapping_add(6))?;
            offset = offset.wrapping_add(8);
        }
    }
    if at.record != 0 && reader.u16(at.record)? > 0 {
        reader.utf8(at.record.wrapping_add(2))?;
        reader.utf8(at.record.wrapping_add(4))?;
        return fail("UnsupportedOperationException: Record requires ASM8");
    }
    Ok(())
}

impl Visitor<'_, '_> {
    /// `xhtml.characters(String)`: nothing for an empty string.
    fn text(&mut self, units: &[u16]) -> Step {
        if units.is_empty() {
            return Ok(());
        }
        self.document.characters(units)
    }

    /// `characters` of ASCII text.
    fn ascii(&mut self, text: &str) -> Step {
        let units: Vec<u16> = text.encode_utf16().collect();
        self.text(&units)
    }

    /// `writeKeyword`.
    fn keyword(&mut self, keyword: &str) -> Step {
        self.span(
            "java-keyword",
            &keyword.encode_utf16().collect::<Vec<u16>>(),
        )
    }

    /// `writeIdentifier`.
    fn span(&mut self, class: &str, units: &[u16]) -> Step {
        self.document.start_with_class("span", Some(class))?;
        self.text(units)?;
        self.document.end("span")
    }

    /// `writeAccess`.
    fn access(&mut self, access: i32) -> Step {
        for (flag, keyword) in [
            (ACC_PRIVATE, "private"),
            (ACC_PROTECTED, "protected"),
            (ACC_PUBLIC, "public"),
            (ACC_STATIC, "static"),
            (ACC_FINAL, "final"),
            (ACC_ABSTRACT, "abstract"),
            (ACC_SYNCHRONIZED, "synchronized"),
            (ACC_TRANSIENT, "transient"),
            (ACC_VOLATILE, "volatile"),
            (ACC_NATIVE, "native"),
        ] {
            if access & flag != 0 {
                self.keyword(keyword)?;
                self.ascii(" ")?;
            }
        }
        Ok(())
    }

    /// `writeType`.
    fn write_type(&mut self, kind: &Type) -> Step {
        let name = kind.class_name()?;
        let mut prefix = self
            .package
            .clone()
            .unwrap_or_else(|| "null".encode_utf16().collect());
        prefix.push(u16::from(b'.'));
        let lang: Vec<u16> = "java.lang.".encode_utf16().collect();
        if name.starts_with(&prefix) {
            self.text(&name[prefix.len()..])
        } else if name.starts_with(&lang) {
            self.text(&name[lang.len()..])
        } else {
            self.text(&name)
        }
    }

    /// `visit`.
    fn visit(
        &mut self,
        access: i32,
        name: Option<&[u16]>,
        super_name: Option<&[u16]>,
        interfaces: &[Option<Rc<[u16]>>],
    ) -> Step {
        let class = Type::object(name.map(<[u16]>::to_vec))?;
        let mut class_name = class.class_name()?;
        if let Some(dot) = class_name.iter().rposition(|&unit| unit == u16::from(b'.')) {
            self.package = Some(class_name[..dot].to_vec());
            class_name = class_name[dot + 1..].to_vec();
        }
        let title = crate::tika::metadata::head_value(&class_name);
        let metadata = &mut *self.document.metadata;
        metadata.set(&TITLE, &title);
        metadata.set_name(super::embedded::RESOURCE_NAME, &format!("{title}.class"));
        self.class = Some(class.clone());
        self.document.start("pre")?;
        if let Some(package) = self.package.clone() {
            self.keyword("package")?;
            let mut line = vec![u16::from(b' ')];
            line.extend(package);
            line.extend(";\n".encode_utf16());
            self.text(&line)?;
        }
        self.access(access)?;
        if access & ACC_INTERFACE != 0 {
            self.keyword("interface")?;
            self.ascii(" ")?;
            self.write_type(&class)?;
            self.ascii(" ")?;
            self.interfaces("extends", interfaces)?;
        } else if access & ACC_ENUM != 0 {
            self.keyword("enum")?;
            self.ascii(" ")?;
            self.write_type(&class)?;
            self.ascii(" ")?;
        } else {
            self.keyword("class")?;
            self.ascii(" ")?;
            self.write_type(&class)?;
            self.ascii(" ")?;
            if let Some(super_name) = super_name {
                let super_type = Type::object(Some(super_name.to_vec()))?;
                if !is(&super_type.class_name()?, "java.lang.Object") {
                    self.keyword("extends")?;
                    self.ascii(" ")?;
                    self.write_type(&super_type)?;
                    self.ascii(" ")?;
                }
            }
            self.interfaces("implements", interfaces)?;
        }
        self.ascii("{\n")
    }

    /// `writeInterfaces`.
    fn interfaces(&mut self, keyword: &str, interfaces: &[Option<Rc<[u16]>>]) -> Step {
        if interfaces.is_empty() {
            return Ok(());
        }
        self.keyword(keyword)?;
        let mut separator = " ";
        for interface in interfaces {
            self.ascii(separator)?;
            self.write_type(&Type::object(interface.as_deref().map(<[u16]>::to_vec))?)?;
            separator = ", ";
        }
        self.ascii(" ")
    }

    /// `readField` / `readMethod` and the visitor's `visitField` /
    /// `visitMethod`: the offset after the member.
    fn member(&mut self, reader: &mut Reader<'_>, offset: i32, field: bool) -> Step<i32> {
        let member = if let Some(member) = self.members.get(&(offset, field)) {
            member.clone()
        } else {
            let mut member = read_member(reader, offset, field, &mut self.exceptions)?;
            // `visit_end` does not inspect `self.members`, and synthetic members
            // are skipped immediately below, so drop their retained payloads
            // before memoizing `(offset, field)`.
            if member.access & ACC_SYNTHETIC != 0 {
                member.name = None;
                member.descriptor = None;
                member.value = None;
                member.exceptions = None;
            }
            self.members.insert((offset, field), member.clone());
            member
        };
        if member.access & ACC_SYNTHETIC == 0 {
            if field {
                self.field(
                    member.access,
                    member.name.as_deref(),
                    member.descriptor.as_deref(),
                    member.value.as_deref(),
                )?;
            } else {
                let exceptions = member.exceptions.as_deref().unwrap_or(&[]);
                self.method(
                    member.access,
                    member.name.as_deref(),
                    member.descriptor.as_deref(),
                    exceptions,
                )?;
            }
        }
        Ok(member.end)
    }

    /// `visitField`.
    fn field(
        &mut self,
        access: i32,
        name: Option<&[u16]>,
        descriptor: Option<&[u16]>,
        value: Option<&[u16]>,
    ) -> Step {
        self.ascii("    ")?;
        self.access(access)?;
        self.write_type(&Type::descriptor(descriptor.map(<[u16]>::to_vec))?)?;
        self.ascii(" ")?;
        self.span("java-identifier", name.unwrap_or(&[]))?;
        if access & ACC_STATIC != 0
            && let Some(value) = value
        {
            self.ascii(" = ")?;
            self.text(value)?;
        }
        self.ascii(";")?;
        self.ascii("\n")
    }

    /// `visitMethod`.
    fn method(
        &mut self,
        access: i32,
        name: Option<&[u16]>,
        descriptor: Option<&[u16]>,
        exceptions: &[Option<Rc<[u16]>>],
    ) -> Step {
        let Some(descriptor) = descriptor else {
            self.ascii("    ")?;
            self.access(access)?;
            return fail("NullPointerException: method descriptor");
        };
        self.ascii("    ")?;
        self.access(access)?;
        self.write_type(&Type::return_type(descriptor)?)?;
        self.ascii(" ")?;
        match name {
            Some(name) if is(name, "<init>") => {
                if let Some(class) = self.class.clone() {
                    self.write_type(&class)?;
                }
            }
            name => self.span("java-identifier", name.unwrap_or(&[]))?,
        }
        self.ascii("(")?;
        let mut separator = "";
        for argument in Type::argument_types(descriptor)? {
            self.ascii(separator)?;
            self.write_type(&argument)?;
            separator = ", ";
        }
        self.ascii(")")?;
        if !exceptions.is_empty() {
            self.ascii(" ")?;
            self.keyword("throws")?;
            let mut separator = " ";
            for exception in exceptions {
                self.ascii(separator)?;
                self.write_type(&Type::object(exception.as_deref().map(<[u16]>::to_vec))?)?;
                separator = ", ";
            }
        }
        self.ascii(";")?;
        self.ascii("\n")
    }

    /// `visitEnd`.
    fn visit_end(&mut self) -> Step {
        self.ascii("}\n")?;
        self.document.end("pre")?;
        self.document.end_document()
    }
}

/// Reads an `Exceptions` attribute at `offset`, sharing decoded lists by
/// offset and bounding cumulative entries read across the class.
fn read_exceptions(
    reader: &Reader<'_>,
    offset: i32,
    state: &mut ExceptionsState,
) -> Step<ExceptionList> {
    if let Some(cached) = state.by_offset.get(&offset) {
        return Ok(Rc::clone(cached));
    }
    let count = reader.u16(offset)?;
    let mut list = Vec::with_capacity(usize::try_from(count).unwrap_or(0));
    for index in 0..count {
        if state.entries >= MAX_EXCEPTIONS_ENTRIES {
            return Err(Halt::undecidable(
                Undecidable::Heap,
                "cumulative Exceptions entries exceed 4,000,000",
            ));
        }
        state.entries += 1;
        list.push(reader.class(offset.wrapping_add(2 + 2 * index))?);
    }
    let shared: ExceptionList = Rc::from(list);
    state.by_offset.insert(offset, Rc::clone(&shared));
    Ok(shared)
}

/// `readField` / `readMethod` up to the visit.
fn read_member(
    reader: &mut Reader<'_>,
    offset: i32,
    field: bool,
    exceptions_state: &mut ExceptionsState,
) -> Step<Member> {
    let mut access = reader.u16(offset)?;
    let name = reader.utf8(offset.wrapping_add(2))?;
    let descriptor = reader.utf8(offset.wrapping_add(4))?;
    let count = reader.u16(offset.wrapping_add(6))?;
    let mut value = None;
    let mut exceptions: Option<ExceptionList> = None;
    let mut signature = 0;
    let end = attribute_loop(count, offset.wrapping_add(8), |mut current| {
        let mut kept = 0;
        let attribute = reader.utf8(current)?;
        let length = reader.int(current.wrapping_add(2))?;
        current = current.wrapping_add(6);
        let attribute = attribute.as_deref().unwrap_or(&[]);
        let known: &[&str] = if field {
            &[
                "Deprecated",
                "RuntimeVisibleAnnotations",
                "RuntimeVisibleTypeAnnotations",
                "RuntimeInvisibleAnnotations",
                "RuntimeInvisibleTypeAnnotations",
            ]
        } else {
            &[
                "Code",
                "Deprecated",
                "RuntimeVisibleAnnotations",
                "RuntimeVisibleTypeAnnotations",
                "AnnotationDefault",
                "RuntimeInvisibleAnnotations",
                "RuntimeInvisibleTypeAnnotations",
                "RuntimeVisibleParameterAnnotations",
                "RuntimeInvisibleParameterAnnotations",
                "MethodParameters",
            ]
        };
        if is(attribute, "Synthetic") {
            access |= ACC_SYNTHETIC;
        } else if field && is(attribute, "ConstantValue") {
            let index = reader.u16(current)?;
            let constant = if index == 0 {
                None
            } else {
                reader.constant(index)?
            };
            if access & ACC_STATIC != 0 {
                value = constant;
            }
        } else if field && is(attribute, "Signature") {
            reader.utf8(current)?;
        } else if !field && is(attribute, "Exceptions") {
            exceptions = Some(read_exceptions(reader, current, exceptions_state)?);
        } else if !field && is(attribute, "Signature") {
            signature = reader.u16(current)?;
        } else if !known.iter().any(|known| is(attribute, known)) {
            reader.unknown_attribute(current, length)?;
            kept = retained(length);
        }
        Ok((current.wrapping_add(length), kept))
    })?;
    if !field && signature != 0 {
        reader.utf_entry(signature)?;
    }
    Ok(Member {
        access,
        name,
        descriptor,
        value,
        exceptions,
        end,
    })
}

#[cfg(test)]
mod tests;
