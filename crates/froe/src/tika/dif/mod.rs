//! Tika 1.28.5's `DIFParser` (`org.apache.tika.parser.dif`), which takes
//! `application/dif+xml` (NASA's Directory Interchange Format).
//!
//! `parse` is `XMLParser`'s (see [`crate::tika::dcxml`]) with
//! `DIFContentHandler`, which writes to the parser's own handler — so
//! unfiltered — only:
//!
//! * for a `Spatial_Coverage` start tag, `\n\tGeographic Data: \n\t` (an
//!   `h3` and a `table` open around it, which carry no text);
//! * for character data directly in an `Entry_Title`, `\n\tTitle: ` and
//!   the chunk, for every chunk Xerces delivers;
//! * for character data directly in a `Southernmost_Latitude`,
//!   `Northernmost_Latitude`, `Westernmost_Longitude` or
//!   `Easternmost_Longitude`, `\n\t\t`, the element's name, ` : ` and the
//!   chunk;
//! * for a `Spatial_Coverage` end tag, `\n\t`;
//! * ignorable whitespace as it comes.
//!
//! Every chunk is pushed on a data stack and every end tag pops one, so an
//! element with fewer chunks than its descendants have end tags empties
//! the stack: `EmptyStackException`, which fails the parse. A leaf
//! element's end tag records its last chunk as metadata named by the
//! element path.

use super::metadata::Metadata;
use super::sink::{Document, Halt, Step};
use super::xml::leaf;
use super::xml::sax::{self, Attribute, ContentHandler};
use super::{ExtractionError, Options};

/// `DIFParser`'s class name.
const CLASS: &str = "org.apache.tika.parser.dif.DIFParser";

/// The elements whose character data is written as a table row.
const COORDINATES: &[&str] = &[
    "Southernmost_Latitude",
    "Northernmost_Latitude",
    "Westernmost_Longitude",
    "Easternmost_Longitude",
];

/// The text the image's Tika writes for a DIF document parsed as
/// `media_type`, with `metadata` changed as Tika changes it.
///
/// # Errors
///
/// [`ExtractionError::Failed`] when the image's parse throws (a document
/// Xerces rejects, or the data stack running empty);
/// [`ExtractionError::Undecidable`] where the image's outcome depends on what froe cannot
/// know.
pub fn parse_dif(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<super::JavaString, ExtractionError> {
    super::embedded::parse_leaf(content, media_type, metadata, options, CLASS, parse)
}

/// The leaf parser's `parse`, for `registry::run`.
pub(crate) fn parse(content: &[u8], document: &mut Document<'_>, options: Options<'_>) -> Step {
    leaf::in_paragraph(document, |document| {
        let input = document.input.clone();
        let mut handler = Handler {
            document,
            tree: Vec::new(),
            data: Vec::new(),
            is_leaf: false,
        };
        sax::parse_input(content, &input, &mut handler, options.charsets)
    })
}

/// `DIFContentHandler`.
struct Handler<'d, 'm> {
    document: &'d mut Document<'m>,
    /// `treeStack`: the open elements' local names.
    tree: Vec<String>,
    /// `dataStack`: every character chunk not yet popped.
    data: Vec<Vec<u16>>,
    is_leaf: bool,
}

/// `Stack.peek()`/`pop()` on an empty stack.
fn empty_stack() -> Halt {
    Halt::failed("java.util.EmptyStackException")
}

impl Handler<'_, '_> {
    fn write(&mut self, text: &str) -> Step {
        let units: Vec<u16> = text.encode_utf16().collect();
        self.document.characters_raw(&units)
    }

    fn write_joined(&mut self, prefix: &str, units: &[u16]) -> Step {
        let mut joined: Vec<u16> = prefix.encode_utf16().collect();
        joined.extend_from_slice(units);
        self.document.characters_raw(&joined)
    }
}

impl ContentHandler for Handler<'_, '_> {
    fn start_element(&mut self, _: &str, local_name: &str, _: &str, _: &[Attribute]) -> Step {
        self.is_leaf = true;
        if local_name == "Spatial_Coverage" {
            self.write("\n")?;
            self.write("\t")?;
            self.write("Geographic Data: ")?;
            self.write("\n")?;
            self.write("\t")?;
        }
        self.tree.push(local_name.to_owned());
        Ok(())
    }

    fn end_element(&mut self, _: &str, local_name: &str, _: &str) -> Step {
        if local_name == "Spatial_Coverage" {
            self.write("\n")?;
            self.write("\t")?;
        }
        if self.is_leaf {
            let key = self.tree.join("-");
            let value = self.data.last().ok_or_else(empty_stack)?;
            let value = String::from_utf16_lossy(value);
            self.document.metadata.add_name(&key, &value);
            self.is_leaf = false;
        }
        self.tree.pop().ok_or_else(empty_stack)?;
        self.data.pop().ok_or_else(empty_stack)?;
        Ok(())
    }

    fn characters(&mut self, units: &[u16]) -> Step {
        self.data.push(units.to_vec());
        let top = self.tree.last().ok_or_else(empty_stack)?.clone();
        if top == "Entry_Title" {
            self.write("\n")?;
            self.write("\t")?;
            self.write_joined("Title: ", units)?;
        }
        if COORDINATES.contains(&top.as_str()) {
            self.write("\n")?;
            self.write("\t")?;
            self.write("\t")?;
            self.write(&format!("{top} : "))?;
            self.document.characters_raw(units)?;
        }
        Ok(())
    }

    fn ignorable_whitespace(&mut self, units: &[u16]) -> Step {
        self.document.ignorable_whitespace_raw(units)
    }

    fn bytes_read(&mut self, total: u64) {
        self.document.bytes_read = total;
    }
}
