//! Embedded files: `AbstractPDF2XHTML.extractEmbeddedDocuments` over the
//! catalog's `/EmbeddedFiles` name tree, the file attachment annotations
//! of `endPage`, and their shared `extractMultiOSPDEmbeddedFiles` and
//! `extractPDEmbeddedFile`.
//!
//! Each embedded file stream is handed to Oak's
//! `ParsingEmbeddedDocumentExtractor` (`parseEmbedded(stream,
//! EmbeddedContentHandler(xhtml), metadata, false)`), so the embedded
//! document's body reaches the PDF's own `XHTMLContentHandler`
//! ([`crate::tika::embedded::parse_embedded`]); an empty
//! `div class=embedded` follows it.

use std::collections::HashMap;
use std::rc::Rc;

use super::Extraction;
use super::lookup::{self, Node};
use super::strings::{cos_to_string, java_trim, text_string};
use crate::java_hash::JavaHashMap;
use crate::tika::metadata::{Metadata, Property};
use crate::tika::pdf::cos::{Object, PdfError, PdfResult, Stream};
use crate::tika::pdf::filter::decode_stream;
use crate::tika::sink::{Document, Halt};
use crate::tika::{ExtractionError, embedded, mime};

/// `AbstractPDF2XHTML.MAX_RECURSION_DEPTH`.
const MAXIMUM_DEPTH: usize = 100;
/// `TikaCoreProperties.TIKA_META_EXCEPTION_EMBEDDED_STREAM`.
const EMBEDDED_STREAM_EXCEPTION: Property =
    Property::bag("X-TIKA:EXCEPTION:embedded_stream_exception");
/// `PDAnnotationFileAttachment.ATTACHMENT_NAME_PUSH_PIN`.
const PUSH_PIN: &str = "PushPin";

/// The name tree's entries: each key once, where it was first put, with
/// the value it was last put with (`null` for a `null` value).
#[derive(Clone, Default)]
struct Entries {
    /// Keys and values in first-put order.
    list: Vec<(String, Option<Node>)>,
    /// Each key's position in `list`.
    positions: HashMap<String, usize>,
}

/// A name tree key and its file specification.
type NameEntry = (String, Option<Node>);

impl Entries {
    /// `put`.
    fn put(&mut self, key: String, value: Option<Node>) {
        if let Some(&position) = self.positions.get(&key) {
            self.list[position].1 = value;
        } else {
            self.positions.insert(key.clone(), self.list.len());
            self.list.push((key, value));
        }
    }

    /// Every put of `other`, in order.
    fn put_all(&mut self, other: &Self) {
        for (key, value) in &other.list {
            self.put(key.clone(), value.clone());
        }
    }
}

/// What walking a node of the tree came to.
enum Walk {
    /// The walk reached a node deeper than the limit: "Hit max recursion
    /// depth".
    TooDeep,
    /// The puts of the node's subtree and its height.
    Done(Rc<Entries>, usize),
}

/// A node's state during the walk.
enum Visit {
    /// On the path being walked: reaching it again is a cycle.
    Active,
    /// Walked: its subtree's puts and height.
    Done(Rc<Entries>, usize),
}

/// `extractFilesfromEFTree`. A subtree walked again puts the same entries
/// again, so its puts are kept and replayed; a cycle (or a path past the
/// limit) ends the walk with the `IOException`.
struct TreeWalk<'a> {
    /// The document's objects.
    objects: &'a crate::tika::pdf::cos::Objects,
    /// The nodes walked so far, by identity.
    visits: HashMap<usize, Visit>,
}

impl TreeWalk<'_> {
    /// `extractFilesfromEFTree(node, map, depth)`.
    fn walk(&mut self, node: Option<&Node>, depth: usize) -> PdfResult<Walk> {
        if depth > MAXIMUM_DEPTH {
            return Ok(Walk::TooDeep);
        }
        // `createChildNode(new COSDictionary())`: no names, no kids.
        let Some(node) = node else {
            return Ok(Walk::Done(Rc::new(Entries::default()), 0));
        };
        match self.visits.get(&node.identity()) {
            Some(Visit::Active) => return Ok(Walk::TooDeep),
            Some(Visit::Done(entries, height)) => {
                return Ok(if depth + height > MAXIMUM_DEPTH {
                    Walk::TooDeep
                } else {
                    Walk::Done(Rc::clone(entries), *height)
                });
            }
            None => {}
        }
        self.visits.insert(node.identity(), Visit::Active);
        let mut entries = Entries::default();
        // `getNames()`, whose `IOException` the walk swallows.
        if let Some(names) = self.names(node)? {
            for (key, value) in names {
                entries.put(key, value);
            }
        }
        let mut height = 0;
        if let Some(kids) = lookup::array(self.objects, node.dictionary(), "Kids")? {
            for kid in kids.iter() {
                let kid = lookup::element(self.objects, kid)?
                    .as_ref()
                    .and_then(Node::of);
                match self.walk(kid.as_ref(), depth + 1)? {
                    Walk::TooDeep => return Ok(Walk::TooDeep),
                    Walk::Done(kid_entries, kid_height) => {
                        entries.put_all(&kid_entries);
                        height = height.max(kid_height + 1);
                    }
                }
            }
        }
        let entries = Rc::new(entries);
        self.visits
            .insert(node.identity(), Visit::Done(Rc::clone(&entries), height));
        Ok(Walk::Done(entries, height))
    }

    /// `PDNameTreeNode.getNames()` of the embedded files tree: the
    /// `LinkedHashMap` of key strings to file specifications, `None` for
    /// no `/Names` array or where it throws its `IOException` (a key that
    /// is not a string, a value that is not a dictionary).
    fn names(&self, node: &Node) -> PdfResult<Option<Vec<NameEntry>>> {
        let Some(array) = lookup::array(self.objects, node.dictionary(), "Names")? else {
            return Ok(None);
        };
        let mut names = Entries::default();
        let mut index = 0;
        while index + 1 < array.len() {
            let Some(Object::String(key)) = lookup::element(self.objects, &array[index])? else {
                return Ok(None);
            };
            let value = match lookup::element(self.objects, &array[index + 1])? {
                None => None,
                Some(value) => match Node::of(&value) {
                    Some(node) => Some(node),
                    None => return Ok(None),
                },
            };
            names.put(text_string(&key), value);
            index += 2;
        }
        Ok(Some(names.list))
    }
}

impl Extraction<'_, '_, '_> {
    /// `extractEmbeddedDocuments`: every file of the `/EmbeddedFiles` name
    /// tree, in the order of the `HashMap` its names are collected in.
    pub(super) fn extract_embedded_documents(&mut self) -> PdfResult<()> {
        let objects = self.pdf.objects;
        // `new PDDocumentNameDictionary(catalog)` casts `/Names`.
        let names = match lookup::item(objects, self.pdf.catalog.dictionary(), "Names")? {
            None => return Ok(()),
            Some(names) => Node::of(&names).ok_or_else(|| {
                PdfError::Runtime(
                    "ClassCastException: the catalog's /Names is not a dictionary".to_owned(),
                )
            })?,
        };
        let Some(tree) = lookup::dictionary(objects, names.dictionary(), "EmbeddedFiles")? else {
            return Ok(());
        };
        let mut walk = TreeWalk {
            objects,
            visits: HashMap::new(),
        };
        let entries = match walk.walk(Some(&tree), 0)? {
            Walk::TooDeep => return Err(PdfError::Io("Hit max recursion depth".to_owned())),
            Walk::Done(entries, _) => entries,
        };
        for (name, specification) in java_hash_map_order(&entries.list) {
            // `processDoc` with a `PDComplexFileSpecification`, which a
            // `null` value is too (an empty one).
            if let Some(specification) = specification {
                self.extract_multi_os(&name, &specification)?;
            }
        }
        Ok(())
    }

    /// The `PDAnnotationFileAttachment` branch of `endPage`: a complex
    /// file specification's files; a string is a simple one, which is
    /// skipped; anything else is an `IOException`.
    pub(super) fn extract_attachment(&mut self, annotation: &Node) -> PdfResult<()> {
        let objects = self.pdf.objects;
        let specification = match lookup::item(objects, annotation.dictionary(), "FS")? {
            None | Some(Object::String(_)) => return Ok(()),
            Some(other) => match Node::of(&other) {
                Some(node) => node,
                None => {
                    return Err(PdfError::Io(format!(
                        "Error: Unknown file specification {}",
                        cos_to_string(objects, &other)?
                    )));
                }
            },
        };
        let name = lookup::name_or_string(objects, annotation.dictionary(), "Name")?
            .unwrap_or_else(|| PUSH_PIN.to_owned());
        self.extract_multi_os(&name, &specification)
    }

    /// `extractMultiOSPDEmbeddedFiles`: the `/F`, `/Mac`, `/DOS` and
    /// `/Unix` files, each named by its own file name, else the Unicode
    /// one, else the display name.
    fn extract_multi_os(&mut self, display_name: &str, specification: &Node) -> PdfResult<()> {
        let objects = self.pdf.objects;
        let dictionary = specification.dictionary();
        // `getEFDictionary`, cached by the specification.
        let files = lookup::dictionary(objects, dictionary, "EF")?;
        for key in ["F", "Mac", "DOS", "Unix"] {
            let unicode_name = lookup::string(objects, dictionary, "UF")?;
            let file_name = lookup::string(objects, dictionary, key)?;
            let file = match &files {
                Some(files) => match lookup::item(objects, files.dictionary(), key)? {
                    Some(Object::Stream(stream)) => Some(stream),
                    _ => None,
                },
                None => None,
            };
            if let Some(file) = file {
                let name = [file_name, unicode_name]
                    .into_iter()
                    .flatten()
                    .find(|name| !java_trim(name).is_empty())
                    .unwrap_or_else(|| display_name.to_owned());
                self.extract_file(&name, &file)?;
            }
        }
        Ok(())
    }

    /// `extractPDEmbeddedFile` of a file named `name`.
    fn extract_file(&mut self, name: &str, file: &Rc<Stream>) -> PdfResult<()> {
        let objects = self.pdf.objects;
        let mut metadata = Metadata::new();
        metadata.set_name(embedded::RESOURCE_NAME, name);
        let subtype = lookup::name_or_string(objects, &file.dictionary, "Subtype")?;
        // `getSize()`: `getEmbeddedInt("Params", "Size")` casts `/Params`.
        let size = match lookup::item(objects, &file.dictionary, "Params")? {
            None => -1,
            Some(parameters) => match Node::of(&parameters) {
                Some(parameters) => lookup::integer(objects, parameters.dictionary(), "Size", -1)?,
                None => {
                    return Err(PdfError::Runtime(
                        "ClassCastException: an embedded file's /Params is not a dictionary"
                            .to_owned(),
                    ));
                }
            },
        };
        // `AutoDetectParser`'s `TypeDetector` rewrites the type it reads.
        metadata.set_name("Content-Type", &mime::type_detector(subtype.as_deref()));
        metadata.set_name("Content-Length", &size.to_string());
        metadata.set_name("embeddedResourceType", "ATTACHMENT");
        metadata.set_name("X-TIKA:origResourceName", name);
        let content = match decode_stream(file, objects) {
            Ok(content) => content,
            Err(PdfError::Io(message)) => return record_stream_exception(self.document, &message),
            Err(other) => return Err(other),
        };
        let options = self.options;
        embedded::parse_embedded(self.document, &content, &mut metadata, false, options)
            .map_err(embedded_failure)?;
        self.start_with_class("div", "embedded")?;
        self.end("div")
    }
}

/// How an embedded parse's failure leaves `parseEmbedded`: a Java `Error`
/// (which no Tika class catches) as a runtime failure, everything else as
/// the handler exception it is.
fn embedded_failure(halt: Halt) -> PdfError {
    match halt {
        Halt::Error(ExtractionError::Failed { reason })
            if crate::tika::registry::is_java_error(&reason) =>
        {
            PdfError::Runtime(reason)
        }
        other => PdfError::Handler(other),
    }
}

/// The entries of `HashMap<String, PDComplexFileSpecification>` filled in
/// `entries`' order, in its iteration order (tree bins included).
fn java_hash_map_order(entries: &[(String, Option<Node>)]) -> Vec<(String, Option<Node>)> {
    let mut map = JavaHashMap::new();
    for (index, (key, _)) in entries.iter().enumerate() {
        map.insert(key.clone(), index);
    }
    map.iter()
        .map(|(_, &index)| entries[index].clone())
        .collect()
}

/// `EmbeddedDocumentUtil.recordEmbeddedStreamException(e, metadata)`.
pub(super) fn record_stream_exception(document: &mut Document<'_>, message: &str) -> PdfResult<()> {
    document
        .metadata
        .add(&EMBEDDED_STREAM_EXCEPTION, message)
        .map_err(|error| PdfError::Runtime(format!("PropertyTypeException: {}", error.name)))
}

#[cfg(test)]
mod tests {
    use super::embedded_failure;
    use crate::tika::ExtractionError;
    use crate::tika::pdf::cos::PdfError;
    use crate::tika::sink::Halt;

    fn failed(reason: &str) -> Halt {
        Halt::Error(ExtractionError::Failed {
            reason: reason.to_owned(),
        })
    }

    #[test]
    fn only_java_errors_leave_the_embedded_parse_as_runtime_failures() {
        let error = "java.lang.NoClassDefFoundError: org/apache/commons/csv/CSVFormat";
        assert_eq!(
            embedded_failure(failed(error)),
            PdfError::Runtime(error.to_owned())
        );
        // PDFBox messages that start with a bare `Error:` (probe z09) are
        // exceptions the handler sees.
        for reason in [
            "Error: Expected an integer type, actual='x'",
            "Error",
            "TikaException: Unable to extract PDF content",
        ] {
            assert_eq!(
                embedded_failure(failed(reason)),
                PdfError::Handler(failed(reason)),
                "{reason}"
            );
        }
    }
}
