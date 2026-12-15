//! ASM's `Type`, as far as the visitor names types: object, array,
//! primitive and method types over a descriptor, with ASM's (lack of)
//! validation — a malformed descriptor fails where Java's `charAt` or
//! `substring` would throw.

use super::reader::{JString, fail};
use crate::tika::sink::Step;
use std::rc::Rc;

/// A `Type`: its sort and its slice of the descriptor.
#[derive(Clone)]
pub(super) enum Type {
    /// `VOID` … `DOUBLE`: the Java name.
    Primitive(&'static str),
    /// `ARRAY`, `OBJECT`, `INTERNAL` or `METHOD` over `buffer[begin..end]`.
    Slice {
        sort: Sort,
        buffer: Rc<[u16]>,
        begin: i64,
        end: i64,
    },
}

/// The sorts that keep a descriptor slice.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Sort {
    Array,
    Object,
    Internal,
    Method,
}

/// `String.charAt`.
fn char_at(buffer: &[u16], index: i64) -> Step<u16> {
    match usize::try_from(index)
        .ok()
        .and_then(|index| buffer.get(index))
    {
        Some(&unit) => Ok(unit),
        None => fail("StringIndexOutOfBoundsException"),
    }
}

impl Type {
    /// `getObjectType(internalName)`.
    pub(super) fn object(name: Option<JString>) -> Step<Self> {
        let Some(name) = name else {
            return fail("NullPointerException");
        };
        let sort = if char_at(&name, 0)? == u16::from(b'[') {
            Sort::Array
        } else {
            Sort::Internal
        };
        let end = name.len() as i64;
        Ok(Self::Slice {
            sort,
            buffer: Rc::from(name),
            begin: 0,
            end,
        })
    }

    /// `getType(typeDescriptor)`.
    pub(super) fn descriptor(descriptor: Option<JString>) -> Step<Self> {
        let Some(descriptor) = descriptor else {
            return fail("NullPointerException");
        };
        let end = descriptor.len() as i64;
        let buffer: Rc<[u16]> = Rc::from(descriptor);
        internal(&buffer, 0, end)
    }

    /// `getReturnType(methodDescriptor)`.
    pub(super) fn return_type(descriptor: &[u16]) -> Step<Self> {
        let (offset, _) = scan_arguments(descriptor)?;
        let buffer: Rc<[u16]> = Rc::from(descriptor);
        internal(&buffer, offset + 1, descriptor.len() as i64)
    }

    /// `getArgumentTypes(methodDescriptor)`.
    pub(super) fn argument_types(descriptor: &[u16]) -> Step<Vec<Self>> {
        let (_, spans) = scan_arguments(descriptor)?;
        let buffer: Rc<[u16]> = Rc::from(descriptor);
        spans
            .into_iter()
            .map(|(begin, end)| internal(&buffer, begin, end))
            .collect()
    }

    /// `getClassName`.
    pub(super) fn class_name(&self) -> Step<JString> {
        match self {
            Self::Primitive(name) => Ok(name.encode_utf16().collect()),
            Self::Slice {
                sort: Sort::Array,
                buffer,
                begin,
                end,
            } => {
                let mut dimensions = 1;
                while char_at(buffer, begin + dimensions)? == u16::from(b'[') {
                    dimensions += 1;
                }
                let mut name = internal(buffer, begin + dimensions, *end)?.class_name()?;
                for _ in 0..dimensions {
                    name.extend("[]".encode_utf16());
                }
                Ok(name)
            }
            Self::Slice {
                sort: Sort::Object | Sort::Internal,
                buffer,
                begin,
                end,
            } => {
                // `substring(valueBegin, valueEnd)`.
                if *begin < 0 || begin > end || *end > buffer.len() as i64 {
                    return fail("StringIndexOutOfBoundsException");
                }
                Ok(buffer[*begin as usize..*end as usize]
                    .iter()
                    .map(|&unit| {
                        if unit == u16::from(b'/') {
                            u16::from(b'.')
                        } else {
                            unit
                        }
                    })
                    .collect())
            }
            Self::Slice {
                sort: Sort::Method, ..
            } => fail("AssertionError"),
        }
    }
}

/// `getTypeInternal(descriptorBuffer, descriptorBegin, descriptorEnd)`.
fn internal(buffer: &Rc<[u16]>, begin: i64, end: i64) -> Step<Type> {
    let slice = |sort, begin, end| {
        Ok(Type::Slice {
            sort,
            buffer: Rc::clone(buffer),
            begin,
            end,
        })
    };
    let primitive = |name| Ok(Type::Primitive(name));
    match u8::try_from(char_at(buffer, begin)?).unwrap_or(0) {
        b'V' => primitive("void"),
        b'Z' => primitive("boolean"),
        b'C' => primitive("char"),
        b'B' => primitive("byte"),
        b'S' => primitive("short"),
        b'I' => primitive("int"),
        b'F' => primitive("float"),
        b'J' => primitive("long"),
        b'D' => primitive("double"),
        b'[' => slice(Sort::Array, begin, end),
        b'L' => slice(Sort::Object, begin + 1, end - 1),
        b'(' => slice(Sort::Method, begin, end),
        _ => fail("IllegalArgumentException: Invalid descriptor"),
    }
}

/// The argument loop of `getArgumentCount` / `getReturnTypeOffset`: the
/// offset of `)` and each argument's span.
fn scan_arguments(descriptor: &[u16]) -> Step<(i64, Vec<(i64, i64)>)> {
    let mut offset = 1i64;
    let mut spans = Vec::new();
    let mut no_semicolon = false;
    while char_at(descriptor, offset)? != u16::from(b')') {
        let begin = offset;
        while char_at(descriptor, offset)? == u16::from(b'[') {
            offset += 1;
        }
        let kind = char_at(descriptor, offset)?;
        offset += 1;
        if kind == u16::from(b'L') && !no_semicolon {
            // `indexOf(';', offset)`, -1 when absent.
            if let Some(position) = descriptor
                .iter()
                .skip(offset as usize)
                .position(|&unit| unit == u16::from(b';'))
            {
                offset += position as i64 + 1;
            } else {
                no_semicolon = true;
            }
        }
        spans.push((begin, offset));
    }
    Ok((offset, spans))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn unclosed_object_arguments_do_not_scan_quadratically() {
        let descriptor: Vec<u16> = format!("({})V", "L".repeat(65_532))
            .encode_utf16()
            .collect();
        let start = Instant::now();
        let ret = Type::return_type(&descriptor).expect("return_type succeeds");
        assert!(matches!(ret, Type::Primitive("void")));
        let args = Type::argument_types(&descriptor).expect("argument_types succeeds");
        assert_eq!(args.len(), 65_532);
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "scan_arguments took too long: {:?}",
            start.elapsed()
        );
    }
}
