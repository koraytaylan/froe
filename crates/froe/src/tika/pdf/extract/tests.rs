//! The Tika layer over hand-built documents: metadata counts, bookmarks,
//! form fields, annotations and the deferred exceptions.

use std::collections::HashMap;
use std::rc::Rc;

use super::{Extraction, Pdf, form, information};
use crate::tika::JavaCharsets;
use crate::tika::metadata::Metadata;
use crate::tika::pdf::cos::{Dictionary, Object, ObjectKey, Objects, PdfError};
use crate::tika::sink::Document;

/// No charsets beyond the ones the XML parser knows itself.
struct NoCharsets;

impl JavaCharsets for NoCharsets {
    fn decode(&self, _: &str, _: &[u8]) -> Option<Vec<u16>> {
        None
    }
}

/// A dictionary of `entries`.
fn dictionary(entries: &[(&str, Object)]) -> Object {
    let mut dictionary = Dictionary::new();
    for (key, value) in entries {
        dictionary.set(key, value.clone());
    }
    Object::Dictionary(Rc::new(dictionary))
}

/// A literal string.
fn string(text: &str) -> Object {
    Object::String(Rc::from(text.as_bytes()))
}

/// A name.
fn name(text: &str) -> Object {
    Object::Name(Rc::from(text))
}

/// `n 0 R`.
fn reference(number: u64) -> Object {
    Object::Reference(ObjectKey {
        number,
        generation: 0,
    })
}

/// The objects `numbered` holds, by object number.
fn objects(numbered: Vec<(u64, Object)>) -> Objects {
    let table: HashMap<ObjectKey, _> = numbered
        .into_iter()
        .map(|(number, object)| {
            (
                ObjectKey {
                    number,
                    generation: 0,
                },
                Ok(object),
            )
        })
        .collect();
    Objects { table }
}

/// The trailer of a document whose catalog is object 1.
fn trailer(information: Option<u64>) -> Dictionary {
    let mut trailer = Dictionary::new();
    trailer.set("Root", reference(1));
    if let Some(number) = information {
        trailer.set("Info", reference(number));
    }
    trailer
}

/// The catalog `entries` with a one-page tree at object 2.
fn catalog(entries: &[(&str, Object)]) -> Vec<(u64, Object)> {
    let mut all = vec![("Pages", reference(2))];
    all.extend(entries.iter().cloned());
    vec![
        (1, dictionary(&all)),
        (
            2,
            dictionary(&[("Type", name("Pages")), ("Count", Object::Integer(1))]),
        ),
    ]
}

#[test]
fn document_information_sets_tikas_names() {
    let mut numbered = catalog(&[]);
    numbered.push((
        9,
        dictionary(&[
            ("Title", string("A title")),
            ("Author", string("Someone")),
            ("Keywords", string("a, b")),
            ("Subject", string("Subject")),
            ("Trapped", name("False")),
            ("CreationDate", string("D:20010920125919+00'00'")),
            ("Custom0", string("value")),
        ]),
    ));
    let objects = objects(numbered);
    let trailer = trailer(Some(9));
    let pdf = Pdf::new(&objects, &trailer, 1.4, None).unwrap();
    let mut metadata = Metadata::new();
    information::extract(&pdf, None, &mut metadata, &NoCharsets).unwrap();
    let counts = [
        ("dc:title", 1),
        ("title", 1),
        ("pdf:docinfo:title", 1),
        ("dc:creator", 1),
        ("Author", 1),
        ("subject", 1),
        ("cp:subject", 1),
        ("dc:subject", 1),
        ("trapped", 1),
        ("created", 1),
        ("Creation-Date", 1),
        ("Custom0", 1),
        ("pdf:docinfo:custom:Custom0", 1),
        ("access_permission:can_print", 1),
        ("xmpTPg:NPages", 1),
        ("dc:format", 1),
        ("pdf:PDFVersion", 1),
        ("pdf:hasXMP", 1),
        ("pdf:hasXFA", 1),
        ("pdf:hasMarkedContent", 1),
        ("pdf:encrypted", 1),
    ];
    for (name, count) in counts {
        assert_eq!(metadata.values(name).len(), count, "{name}");
    }
    assert_eq!(metadata.get("subject"), Some("Subject"));
    assert_eq!(metadata.get("pdf:PDFVersion"), Some("1.4"));
    assert_eq!(
        metadata.get("dcterms:created"),
        Some("2001-09-20T12:59:19Z")
    );
    assert_eq!(metadata.head_value_count(), 39);
}

#[test]
fn a_missing_page_tree_fails_the_parse() {
    let objects = objects(vec![(1, dictionary(&[]))]);
    let trailer = trailer(None);
    let pdf = Pdf::new(&objects, &trailer, 1.4, None).unwrap();
    let mut metadata = Metadata::new();
    let result = information::extract(&pdf, None, &mut metadata, &NoCharsets);
    assert!(matches!(result, Err(PdfError::Runtime(_))));
}

/// Runs `endDocument` over `numbered` and returns its result and text.
fn run_end_document(numbered: Vec<(u64, Object)>) -> crate::tika::pdf::cos::PdfResult<String> {
    let objects = objects(numbered);
    let trailer = trailer(None);
    let pdf = Pdf::new(&objects, &trailer, 1.4, None).unwrap();
    let acro_form = form::acro_form(&pdf).unwrap();
    let mut metadata = Metadata::new();
    let mut document = Document::new(&mut metadata, None);
    let options = crate::tika::Options {
        write_limit: None,
        charsets: &NoCharsets,
    };
    let mut extraction = Extraction::new(&pdf, &mut document, acro_form, options);
    extraction.end_document()?;
    assert_eq!(extraction.exceptions, Vec::<String>::new());
    Ok(document
        .finish(Ok(()))
        .unwrap()
        .to_rust_string()
        .expect("no unpaired surrogate"))
}

/// The text written for `catalog_entries` by `endDocument` alone.
fn end_document_text(numbered: Vec<(u64, Object)>) -> String {
    run_end_document(numbered).unwrap()
}

#[test]
fn bookmarks_become_nested_lists() {
    let mut numbered = catalog(&[("Outlines", reference(3))]);
    numbered.extend([
        (3, dictionary(&[("First", reference(4))])),
        (
            4,
            dictionary(&[
                ("Title", string("One")),
                ("First", reference(6)),
                ("Next", reference(5)),
            ]),
        ),
        (
            5,
            dictionary(&[("Title", string("Two")), ("Next", reference(4))]),
        ),
        (6, dictionary(&[("Title", string("Child"))])),
    ]);
    // html, head, title, head: four newlines before the body.
    assert_eq!(
        end_document_text(numbered),
        "\n\n\n\n\tOne\n\tChild\n\n\tTwo\n\n"
    );
}

#[test]
fn form_fields_become_list_items() {
    let mut numbered = catalog(&[("AcroForm", reference(3))]);
    numbered.extend([
        (
            3,
            dictionary(&[(
                "Fields",
                Object::Array(Rc::new(vec![reference(4), reference(5)])),
            )]),
        ),
        (
            4,
            dictionary(&[
                ("FT", name("Tx")),
                ("T", string("field0")),
                ("V", string("value one")),
            ]),
        ),
        (
            5,
            dictionary(&[("FT", name("Tx")), ("T", string("field1"))]),
        ),
    ]);
    assert_eq!(
        end_document_text(numbered),
        "\n\n\n\n\tfield0: value one\n\tfield1: \n\n\n"
    );
}

#[test]
fn acroform_binary_dag_hits_visit_limit() {
    let mut numbered = catalog(&[("AcroForm", reference(3))]);
    numbered.push((
        3,
        dictionary(&[("Fields", Object::Array(Rc::new(vec![reference(10)])))]),
    ));
    for id in 10_u64..35 {
        numbered.push((
            id,
            dictionary(&[
                ("T", string("branch")),
                (
                    "Kids",
                    Object::Array(Rc::new(vec![reference(id + 1), reference(id + 1)])),
                ),
            ]),
        ));
    }
    numbered.push((
        35,
        dictionary(&[
            ("FT", name("Tx")),
            ("T", string("leaf")),
            ("V", string("v")),
        ]),
    ));
    assert!(matches!(
        run_end_document(numbered),
        Err(PdfError::Undecidable(crate::tika::Undecidable::Hang, _))
    ));
}

#[test]
fn deep_outline_chain_halts_cleanly() {
    let mut numbered = catalog(&[("Outlines", reference(3))]);
    numbered.push((3, dictionary(&[("First", reference(10))])));
    for id in 10_u64..270 {
        numbered.push((
            id,
            dictionary(&[("Title", string("node")), ("First", reference(id + 1))]),
        ));
    }
    numbered.push((270, dictionary(&[("Title", string("leaf"))])));
    // `Document` (`SecureContentHandler`) rejects XML nesting at depth 100
    // before `MAX_BOOKMARK_DEPTH = 256`; both prevent stack overflow.
    assert!(run_end_document(numbered).is_err());
}

#[test]
fn wide_branching_outline_respects_maximum_bookmark_items() {
    let mut numbered = catalog(&[("Outlines", reference(3))]);
    numbered.push((3, dictionary(&[("First", reference(10))])));
    let mut next_child_id = 1_000_u64;
    for top in 10_u64..210 {
        let first_child = next_child_id;
        for offset in 0..100_u64 {
            let child_id = next_child_id;
            next_child_id += 1;
            let mut entries = vec![("Title", string("item"))];
            if offset + 1 < 100 {
                entries.push(("Next", reference(child_id + 1)));
            }
            numbered.push((child_id, dictionary(&entries)));
        }
        let mut top_entries = vec![("Title", string("item")), ("First", reference(first_child))];
        if top + 1 < 210 {
            top_entries.push(("Next", reference(top + 1)));
        }
        numbered.push((top, dictionary(&top_entries)));
    }
    let text = end_document_text(numbered);
    let emitted = text.matches("item").count();
    assert!(emitted <= 10_001, "emitted {emitted} items");
    assert!(emitted >= 10_000, "emitted {emitted} items");
}
