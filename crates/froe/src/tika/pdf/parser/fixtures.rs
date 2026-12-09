//! The loader against `PDFBox` 2.0.35's results over the files in
//! `tests/fixtures/tika/pdf-parser` (made by `GenPdfParser.java`): each
//! `NNNN.expected` is the canonical dump of what `PDDocument.load` left,
//! or the exception's kind and class. The files are packed in
//! `pdf-parser.pack.zip`.

use std::fmt::Write as _;

use super::{LoadedDocument, load};
use crate::tika::pdf::cos::{Object, PdfError};

/// `AccessPermission.getOwnerAccessPermission().getPermissionBytes()`,
/// what an unencrypted document reports.
const OWNER_PERMISSIONS: i32 = -4;

/// The generator's `escape`: printable ASCII but `\` as is, the rest as
/// `\uXXXX` UTF-16 units.
fn escape(text: &str) -> String {
    let mut out = String::new();
    for unit in text.encode_utf16() {
        if unit > 0x20 && unit < 0x7f && unit != u16::from(b'\\') {
            out.push(char::from(u8::try_from(unit).unwrap_or_default()));
        } else {
            let _ = write!(out, "\\u{unit:04x}");
        }
    }
    out
}

/// Lowercase hex.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

/// The generator's `serialize`.
fn serialize(object: &Object, out: &mut String) {
    match object {
        Object::Reference(key) => {
            let key = key.java_key();
            let _ = write!(out, "R{},{}", key.number as i64, key.generation as i32);
        }
        Object::Null => out.push_str("null"),
        Object::Boolean(value) => {
            let _ = write!(out, "{value}");
        }
        Object::Integer(value) => {
            let _ = write!(out, "i{value}");
        }
        Object::Real(real) => {
            let _ = write!(out, "f{:x}", real.value.to_bits());
        }
        Object::Name(name) => {
            let _ = write!(out, "/{}", escape(name));
        }
        Object::String(bytes) => {
            let _ = write!(out, "<{}>", hex(bytes));
        }
        Object::Array(array) => {
            out.push('[');
            for element in array.iter() {
                out.push(' ');
                serialize(element, out);
            }
            out.push_str(" ]");
        }
        Object::Dictionary(dictionary) => serialize_dictionary(dictionary, out),
        Object::Stream(stream) => {
            serialize_dictionary(&stream.dictionary, out);
            let _ = write!(out, " stream {}", hex(&stream.data));
        }
    }
}

/// A dictionary's entries in order.
fn serialize_dictionary(dictionary: &crate::tika::pdf::cos::Dictionary, out: &mut String) {
    out.push_str("<<");
    for (key, value) in dictionary.entries() {
        let _ = write!(out, " /{} ", escape(key));
        serialize(value, out);
    }
    out.push_str(" >>");
}

/// The generator's `describe` for a loaded document.
fn describe(document: &LoadedDocument) -> String {
    let mut out = String::from("OK\n");
    let _ = writeln!(out, "version {:x}", document.header_version.to_bits());
    let encrypted = matches!(
        document.objects.lookup(&document.trailer, "Encrypt"),
        Ok(Some(Object::Dictionary(_) | Object::Stream(_)))
    );
    let _ = writeln!(out, "encrypted {encrypted}");
    let permissions = document.security.as_ref().map_or(
        OWNER_PERMISSIONS,
        crate::tika::pdf::crypt::SecurityHandler::permissions,
    );
    let _ = writeln!(out, "permissions {permissions}");
    out.push_str("trailer ");
    serialize(
        &Object::Dictionary(document.trailer.clone().into()),
        &mut out,
    );
    out.push('\n');
    let mut keys: Vec<_> = document.objects.table.keys().copied().collect();
    keys.sort_unstable();
    for key in keys.into_iter().filter(|key| !key.is_bare()) {
        if let Some(Ok(object)) = document.objects.table.get(&key) {
            let _ = write!(out, "obj {} {} ", key.number as i64, key.generation as i32);
            serialize(object, &mut out);
            out.push('\n');
        }
    }
    out
}

/// The first line `PDFBox`'s dump has for an error of this kind.
fn error_kind(error: &PdfError) -> &'static str {
    match error {
        PdfError::Io(_) => "ERROR IO",
        PdfError::Runtime(message) if message.starts_with("java.lang.OutOfMemoryError") => {
            "ERROR ERROR"
        }
        _ => "ERROR RUNTIME",
    }
}

#[test]
fn matches_pdfbox() {
    let files = crate::tika::test_fixtures::files("pdf-parser");
    let names: Vec<&String> = files
        .keys()
        .filter(|name| {
            std::path::Path::new(name)
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
        })
        .collect();
    assert!(!names.is_empty(), "no pdf-parser vectors");
    let (mut matched, mut unsupported, mut failures) = (0, Vec::new(), Vec::new());
    for name in names {
        let bytes = &files[name];
        let expected = std::str::from_utf8(&files[&name.replace(".pdf", ".expected")]).unwrap();
        let outcome = match load(bytes) {
            Ok(document) => describe(&document) == expected,
            Err(PdfError::Unsupported(reason)) => {
                unsupported.push(format!("{name}: {reason}"));
                continue;
            }
            Err(error) => expected.starts_with(error_kind(&error)),
        };
        if outcome {
            matched += 1;
        } else {
            failures.push(name.clone());
        }
    }
    eprintln!(
        "{matched} match, {} unsupported: {unsupported:#?}",
        unsupported.len()
    );
    assert!(failures.is_empty(), "differ from PDFBox: {failures:?}");
}
