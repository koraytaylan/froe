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
use super::sink::{Document, Step};
use super::{ExtractionError, Options};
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
}

/// What `readField` / `readMethod` read of a member before visiting it.
#[derive(Clone)]
struct Member {
    access: i32,
    name: Option<Rc<[u16]>>,
    descriptor: Option<Rc<[u16]>>,
    value: Option<JString>,
    exceptions: Option<Vec<Option<Rc<[u16]>>>>,
    /// The offset after the member.
    end: i32,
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
            if i64::from(length) > reader.len() - i64::from(attribute) {
                return fail("IllegalArgumentException: SourceDebugExtension length");
            }
            let Ok(buffer) = usize::try_from(length) else {
                return fail("NegativeArraySizeException");
            };
            reader.utf(attribute, length, buffer)?;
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
            let member = read_member(reader, offset, field)?;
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

/// `readField` / `readMethod` up to the visit.
fn read_member(reader: &mut Reader<'_>, offset: i32, field: bool) -> Step<Member> {
    let mut access = reader.u16(offset)?;
    let name = reader.utf8(offset.wrapping_add(2))?;
    let descriptor = reader.utf8(offset.wrapping_add(4))?;
    let count = reader.u16(offset.wrapping_add(6))?;
    let mut value = None;
    let mut exceptions: Option<Vec<Option<Rc<[u16]>>>> = None;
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
            value = if index == 0 {
                None
            } else {
                reader.constant(index)?
            };
        } else if field && is(attribute, "Signature") {
            reader.utf8(current)?;
        } else if !field && is(attribute, "Exceptions") {
            let count = reader.u16(current)?;
            let mut list = Vec::new();
            for index in 0..count {
                list.push(reader.class(current.wrapping_add(2 + 2 * index))?);
            }
            exceptions = Some(list);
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
mod tests {
    use super::parse_class;
    use crate::java_charset::JdkCharsets;
    use crate::tika::class::types::Type;
    use crate::tika::{ExtractionError, Metadata, Options, Undecidable};

    fn push_utf8(out: &mut Vec<u8>, s: &str) {
        out.push(1);
        out.extend_from_slice(&(s.len() as u16).to_be_bytes());
        out.extend_from_slice(s.as_bytes());
    }

    fn build_dynamic_dag_class(levels: u16) -> Vec<u8> {
        let mut class = Vec::new();
        class.extend_from_slice(&0xCAFE_BABE_u32.to_be_bytes());
        class.extend_from_slice(&0_u16.to_be_bytes());
        class.extend_from_slice(&55_u16.to_be_bytes());
        let cp_count = 14 + levels;
        class.extend_from_slice(&cp_count.to_be_bytes());
        push_utf8(&mut class, "Test"); // #1
        class.extend_from_slice(&[7, 0, 1]); // #2 Class(#1)
        push_utf8(&mut class, "java/lang/Object"); // #3
        class.extend_from_slice(&[7, 0, 3]); // #4 Class(#3)
        push_utf8(&mut class, "BootstrapMethods"); // #5
        push_utf8(&mut class, "ConstantValue"); // #6
        push_utf8(&mut class, "f"); // #7
        push_utf8(&mut class, "Ljava/lang/Object;"); // #8
        class.extend_from_slice(&[12, 0, 7, 0, 8]); // #9 NameAndType
        class.extend_from_slice(&[15, 6, 0, 11]); // #10 MethodHandle(6, #11)
        class.extend_from_slice(&[10, 0, 4, 0, 9]); // #11 Methodref(#4, #9)
        push_utf8(&mut class, "x"); // #12
        class.extend_from_slice(&[8, 0, 12]); // #13 String(#12)
        for level in 0..levels {
            class.push(17); // CONSTANT_Dynamic
            class.extend_from_slice(&level.to_be_bytes());
            class.extend_from_slice(&9_u16.to_be_bytes());
        }
        // access_flags, this_class, super_class, interfaces_count
        class.extend_from_slice(&0x0021_u16.to_be_bytes());
        class.extend_from_slice(&2_u16.to_be_bytes());
        class.extend_from_slice(&4_u16.to_be_bytes());
        class.extend_from_slice(&0_u16.to_be_bytes());
        // fields_count = 1
        class.extend_from_slice(&1_u16.to_be_bytes());
        class.extend_from_slice(&0x0018_u16.to_be_bytes()); // ACC_STATIC | ACC_FINAL
        class.extend_from_slice(&7_u16.to_be_bytes());
        class.extend_from_slice(&8_u16.to_be_bytes());
        class.extend_from_slice(&1_u16.to_be_bytes()); // attributes_count
        class.extend_from_slice(&6_u16.to_be_bytes()); // ConstantValue
        class.extend_from_slice(&2_u32.to_be_bytes());
        class.extend_from_slice(&14_u16.to_be_bytes()); // level 0 dynamic
        // methods_count = 0
        class.extend_from_slice(&0_u16.to_be_bytes());
        // class attributes_count = 1 (BootstrapMethods)
        class.extend_from_slice(&1_u16.to_be_bytes());
        class.extend_from_slice(&5_u16.to_be_bytes());
        class.extend_from_slice(&(2 + u32::from(levels) * 8).to_be_bytes());
        class.extend_from_slice(&levels.to_be_bytes());
        for level in 0..levels {
            let arg = if level + 1 == levels {
                13
            } else {
                14 + level + 1
            };
            class.extend_from_slice(&10_u16.to_be_bytes()); // MethodHandle #10
            class.extend_from_slice(&2_u16.to_be_bytes()); // 2 arguments
            class.extend_from_slice(&arg.to_be_bytes());
            class.extend_from_slice(&arg.to_be_bytes());
        }
        class
    }

    fn build_wide_method_descriptor_class(arg_count: usize) -> Vec<u8> {
        let mut desc = String::with_capacity(arg_count * 2 + 3);
        desc.push('(');
        for _ in 0..arg_count {
            desc.push_str("L;");
        }
        desc.push_str(")V");
        let mut class = Vec::new();
        class.extend_from_slice(&0xCAFE_BABE_u32.to_be_bytes());
        class.extend_from_slice(&0_u16.to_be_bytes());
        class.extend_from_slice(&55_u16.to_be_bytes());
        class.extend_from_slice(&7_u16.to_be_bytes());
        push_utf8(&mut class, "WideMethod"); // #1
        class.extend_from_slice(&[7, 0, 1]); // #2 Class(#1)
        push_utf8(&mut class, "java/lang/Object"); // #3
        class.extend_from_slice(&[7, 0, 3]); // #4 Class(#3)
        push_utf8(&mut class, "m"); // #5
        push_utf8(&mut class, &desc); // #6
        class.extend_from_slice(&0x0021_u16.to_be_bytes());
        class.extend_from_slice(&2_u16.to_be_bytes());
        class.extend_from_slice(&4_u16.to_be_bytes());
        class.extend_from_slice(&0_u16.to_be_bytes()); // interfaces
        class.extend_from_slice(&0_u16.to_be_bytes()); // fields
        class.extend_from_slice(&1_u16.to_be_bytes()); // methods
        class.extend_from_slice(&0x0001_u16.to_be_bytes()); // ACC_PUBLIC
        class.extend_from_slice(&5_u16.to_be_bytes());
        class.extend_from_slice(&6_u16.to_be_bytes());
        class.extend_from_slice(&0_u16.to_be_bytes()); // method attrs
        class.extend_from_slice(&0_u16.to_be_bytes()); // class attrs
        class
    }

    #[test]
    fn thirty_level_constant_dynamic_dag_returns_undecidable_heap() {
        let class = build_dynamic_dag_class(30);
        let mut metadata = Metadata::new();
        let options = Options {
            write_limit: None,
            charsets: &JdkCharsets,
        };
        let err = parse_class(&class, "application/java-vm", &mut metadata, options).unwrap_err();
        assert!(
            matches!(
                err,
                ExtractionError::Undecidable {
                    cause: Undecidable::Heap,
                    ..
                }
            ),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn wide_method_descriptor_shares_buffer_without_quadratic_allocation() {
        let mut desc: Vec<u16> = vec![u16::from(b'(')];
        for _ in 0..32_766 {
            desc.push(u16::from(b'L'));
            desc.push(u16::from(b';'));
        }
        desc.push(u16::from(b')'));
        desc.push(u16::from(b'V'));
        let args = Type::argument_types(&desc).expect("argument_types succeeds");
        assert_eq!(args.len(), 32_766);

        let class = build_wide_method_descriptor_class(32_766);
        let mut metadata = Metadata::new();
        let options = Options {
            write_limit: None,
            charsets: &JdkCharsets,
        };
        let out = parse_class(&class, "application/java-vm", &mut metadata, options)
            .expect("65 KB method descriptor parses cleanly");
        assert!(out.to_string_lossy().contains("public void m("));
    }

    fn build_repeated_interface_and_exceptions_class(
        interface_count: u16,
        exception_count: u16,
    ) -> Vec<u8> {
        let large_name = "I".repeat(60_000);
        let mut class = Vec::new();
        class.extend_from_slice(&0xCAFE_BABE_u32.to_be_bytes());
        class.extend_from_slice(&0_u16.to_be_bytes());
        class.extend_from_slice(&55_u16.to_be_bytes());
        class.extend_from_slice(&10_u16.to_be_bytes()); // cp_count
        push_utf8(&mut class, "RepeatedRefs"); // #1
        class.extend_from_slice(&[7, 0, 1]); // #2 Class(#1)
        push_utf8(&mut class, "java/lang/Object"); // #3
        class.extend_from_slice(&[7, 0, 3]); // #4 Class(#3)
        push_utf8(&mut class, &large_name); // #5
        class.extend_from_slice(&[7, 0, 5]); // #6 Class(#5)
        push_utf8(&mut class, "m"); // #7
        push_utf8(&mut class, "()V"); // #8
        push_utf8(&mut class, "Exceptions"); // #9
        // access_flags, this_class, super_class, interfaces_count
        class.extend_from_slice(&0x0021_u16.to_be_bytes());
        class.extend_from_slice(&2_u16.to_be_bytes());
        class.extend_from_slice(&4_u16.to_be_bytes());
        class.extend_from_slice(&interface_count.to_be_bytes());
        for _ in 0..interface_count {
            class.extend_from_slice(&6_u16.to_be_bytes());
        }
        // fields_count = 0
        class.extend_from_slice(&0_u16.to_be_bytes());
        // methods_count = 1
        class.extend_from_slice(&1_u16.to_be_bytes());
        class.extend_from_slice(&0x0001_u16.to_be_bytes()); // ACC_PUBLIC
        class.extend_from_slice(&7_u16.to_be_bytes());
        class.extend_from_slice(&8_u16.to_be_bytes());
        if exception_count > 0 {
            class.extend_from_slice(&1_u16.to_be_bytes()); // method attrs
            class.extend_from_slice(&9_u16.to_be_bytes()); // Exceptions
            let attr_len = 2 + u32::from(exception_count) * 2;
            class.extend_from_slice(&attr_len.to_be_bytes());
            class.extend_from_slice(&exception_count.to_be_bytes());
            for _ in 0..exception_count {
                class.extend_from_slice(&6_u16.to_be_bytes());
            }
        } else {
            class.extend_from_slice(&0_u16.to_be_bytes());
        }
        // class attrs
        class.extend_from_slice(&0_u16.to_be_bytes());
        class
    }

    #[test]
    fn repeated_interface_and_exception_references_intern_constant_utf8() {
        use std::rc::Rc;

        // Verify Reader interns repeated CONSTANT_Utf8 lookups into one Rc<[u16]>.
        let class = build_repeated_interface_and_exceptions_class(u16::MAX, 0);
        let reader = super::Reader::new(&class).expect("valid class");
        let first = reader
            .class(reader.header.wrapping_add(8))
            .expect("first interface")
            .expect("non-null");
        let second = reader
            .class(reader.header.wrapping_add(10))
            .expect("second interface")
            .expect("non-null");
        assert!(Rc::ptr_eq(&first, &second));

        // 65,535 repeated interfaces referencing one 60 KB CONSTANT_Class.
        let mut metadata = Metadata::new();
        let options = Options {
            write_limit: None,
            charsets: &JdkCharsets,
        };
        let err = parse_class(&class, "application/java-vm", &mut metadata, options).unwrap_err();
        assert!(matches!(err, ExtractionError::Failed { .. }), "{err:?}");

        // 65,535 repeated Exceptions referencing one 60 KB CONSTANT_Class.
        let exc_class = build_repeated_interface_and_exceptions_class(0, u16::MAX);
        let mut metadata = Metadata::new();
        let options = Options {
            write_limit: None,
            charsets: &JdkCharsets,
        };
        let err =
            parse_class(&exc_class, "application/java-vm", &mut metadata, options).unwrap_err();
        assert!(matches!(err, ExtractionError::Failed { .. }), "{err:?}");
    }

    #[test]
    fn distinct_utf8_entries_exceeding_budget_return_undecidable_heap() {
        let entry_len = 65_000_usize;
        let payload = "A".repeat(entry_len);
        // 520 distinct entries * 65,000 * 2 bytes = 67.6 MB > 64 MiB (67,108,864 bytes).
        let entries = 520_u16;
        let mut class = Vec::new();
        class.extend_from_slice(&0xCAFE_BABE_u32.to_be_bytes());
        class.extend_from_slice(&0_u16.to_be_bytes());
        class.extend_from_slice(&55_u16.to_be_bytes());
        let cp_count = 5 + entries;
        class.extend_from_slice(&cp_count.to_be_bytes());
        push_utf8(&mut class, "ManyUtf8"); // #1
        class.extend_from_slice(&[7, 0, 1]); // #2 Class(#1)
        push_utf8(&mut class, "java/lang/Object"); // #3
        class.extend_from_slice(&[7, 0, 3]); // #4 Class(#3)
        for _ in 0..entries {
            push_utf8(&mut class, &payload);
        }
        class.extend_from_slice(&0x0021_u16.to_be_bytes());
        class.extend_from_slice(&2_u16.to_be_bytes());
        class.extend_from_slice(&4_u16.to_be_bytes());
        class.extend_from_slice(&0_u16.to_be_bytes()); // interfaces
        class.extend_from_slice(&0_u16.to_be_bytes()); // fields
        class.extend_from_slice(&0_u16.to_be_bytes()); // methods
        class.extend_from_slice(&0_u16.to_be_bytes()); // class attrs

        let reader = super::Reader::new(&class).expect("valid class");
        let mut hit = None;
        for idx in 5..i32::from(cp_count) {
            if let Err(err) = reader.utf_entry(idx) {
                hit = Some(err);
                break;
            }
        }
        assert!(
            matches!(
                hit,
                Some(crate::tika::sink::Halt::Error(
                    ExtractionError::Undecidable {
                        cause: Undecidable::Heap,
                        ..
                    }
                ))
            ),
            "expected Undecidable::Heap, got {hit:?}"
        );
    }
}
