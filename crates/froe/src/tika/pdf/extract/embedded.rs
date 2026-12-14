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
/// Maximum cumulative entry puts across a `/EmbeddedFiles` tree walk so a
/// shared-node DAG cannot multiply entries exponentially.
const MAX_EMBEDDED_PUTS: usize = 100_000;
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

    /// `put`, enforcing the cumulative tree-walk entry budget.
    fn put_budgeted(
        &mut self,
        key: String,
        value: Option<Node>,
        puts: &mut usize,
    ) -> PdfResult<()> {
        *puts += 1;
        if *puts > MAX_EMBEDDED_PUTS {
            return Err(PdfError::Undecidable(
                crate::tika::Undecidable::Heap,
                "embedded files tree walk exceeds entry budget".to_owned(),
            ));
        }
        self.put(key, value);
        Ok(())
    }

    /// Every put of `other`, in order, within `puts` budget.
    fn put_all(&mut self, other: &Self, puts: &mut usize) -> PdfResult<()> {
        for (key, value) in &other.list {
            self.put_budgeted(key.clone(), value.clone(), puts)?;
        }
        Ok(())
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
    /// Cumulative entry puts performed across the walk.
    puts: usize,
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
        // `getNames()`, whose `IOException` the walk swallows.
        let mut entries = self.names(node)?.unwrap_or_default();
        let mut height = 0;
        if let Some(kids) = lookup::array(self.objects, node.dictionary(), "Kids")? {
            for kid in kids.iter() {
                let kid = lookup::element(self.objects, kid)?
                    .as_ref()
                    .and_then(Node::of);
                match self.walk(kid.as_ref(), depth + 1)? {
                    Walk::TooDeep => return Ok(Walk::TooDeep),
                    Walk::Done(kid_entries, kid_height) => {
                        entries.put_all(&kid_entries, &mut self.puts)?;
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
    fn names(&mut self, node: &Node) -> PdfResult<Option<Entries>> {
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
            names.put_budgeted(text_string(&key), value, &mut self.puts)?;
            index += 2;
        }
        Ok(Some(names))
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
            puts: 0,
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
    use std::collections::HashMap;
    use std::rc::Rc;

    use super::super::lookup::Node;
    use super::{TreeWalk, Walk, embedded_failure};
    use crate::tika::ExtractionError;
    use crate::tika::pdf::cos::{Dictionary, Object, ObjectKey, Objects, PdfError};
    use crate::tika::sink::Halt;

    fn failed(reason: &str) -> Halt {
        Halt::Error(ExtractionError::Failed {
            reason: reason.to_owned(),
        })
    }

    fn key(number: u64) -> ObjectKey {
        ObjectKey {
            number,
            generation: 0,
        }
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

    #[test]
    fn deep_high_fanout_embedded_files_dag_hits_entry_budget() {
        let mut objects = Objects::default();

        // Leaf node with 500 distinct entries.
        let leaf_key = key(100);
        let mut names = Vec::with_capacity(1_000);
        for index in 0..500 {
            names.push(Object::String(Rc::from(format!("f{index}").into_bytes())));
            names.push(Object::Dictionary(Rc::new(Dictionary::new())));
        }
        let mut leaf_dict = Dictionary::new();
        leaf_dict.set("Names", Object::Array(Rc::new(names)));
        objects
            .table
            .insert(leaf_key, Ok(Object::Dictionary(Rc::new(leaf_dict))));

        // Chain of 15 levels (well below MAXIMUM_DEPTH = 100), each with 20 kids
        // referencing the next level down: 15 * 20 * 500 > MAX_EMBEDDED_PUTS.
        let mut child_key = leaf_key;
        for level in (1..=15_u64).rev() {
            let mut node_dict = Dictionary::new();
            node_dict.set(
                "Kids",
                Object::Array(Rc::new(vec![Object::Reference(child_key); 20])),
            );
            let node_key = key(level);
            objects
                .table
                .insert(node_key, Ok(Object::Dictionary(Rc::new(node_dict))));
            child_key = node_key;
        }

        let root_obj = objects.table.get(&child_key).unwrap().as_ref().unwrap();
        let root = Node::of(root_obj).unwrap();
        let mut walk = TreeWalk {
            objects: &objects,
            visits: HashMap::new(),
            puts: 0,
        };
        assert!(matches!(
            walk.walk(Some(&root), 0),
            Err(PdfError::Undecidable(crate::tika::Undecidable::Heap, _))
        ));
    }

    #[test]
    fn tree_walk_preserves_first_put_order_overwrite_and_height_depth_checks() {
        let objects = Objects::default();
        let mut first_val = Dictionary::new();
        first_val.set("V", Object::Integer(1));
        let mut second_val = Dictionary::new();
        second_val.set("V", Object::Integer(2));

        let mut kid1 = Dictionary::new();
        kid1.set(
            "Names",
            Object::Array(Rc::new(vec![
                Object::String(Rc::from(b"a".as_slice())),
                Object::Dictionary(Rc::new(first_val)),
                Object::String(Rc::from(b"b".as_slice())),
                Object::Dictionary(Rc::new(Dictionary::new())),
            ])),
        );
        let mut kid2 = Dictionary::new();
        kid2.set(
            "Names",
            Object::Array(Rc::new(vec![
                Object::String(Rc::from(b"a".as_slice())),
                Object::Dictionary(Rc::new(second_val)),
            ])),
        );
        let mut root_dict = Dictionary::new();
        root_dict.set(
            "Kids",
            Object::Array(Rc::new(vec![
                Object::Dictionary(Rc::new(kid1)),
                Object::Dictionary(Rc::new(kid2)),
            ])),
        );
        let root = Node::of(&Object::Dictionary(Rc::new(root_dict))).unwrap();

        let mut walk = TreeWalk {
            objects: &objects,
            visits: HashMap::new(),
            puts: 0,
        };
        let Walk::Done(entries, height) = walk.walk(Some(&root), 0).unwrap() else {
            panic!("expected Walk::Done");
        };
        assert_eq!(height, 1);
        assert_eq!(entries.list.len(), 2);
        assert_eq!(entries.list[0].0, "a");
        assert_eq!(
            entries.list[0].1.as_ref().unwrap().dictionary().get("V"),
            Some(&Object::Integer(2))
        );
        assert_eq!(entries.list[1].0, "b");

        // Re-walking cached subtree at depth == MAXIMUM_DEPTH must yield TooDeep.
        assert!(matches!(
            walk.walk(Some(&root), super::MAXIMUM_DEPTH),
            Ok(Walk::TooDeep)
        ));
    }
}
