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
use super::{ExtractionError, Options, Undecidable};

/// `DIFParser`'s class name.
const CLASS: &str = "org.apache.tika.parser.dif.DIFParser";

/// Maximum element nesting depth tracked on `tree`.
const MAX_DEPTH: usize = 100;

/// Maximum cumulative metadata bytes (keys and values) added by `DIFParser`.
const MAX_METADATA_BYTES: usize = 8 * 1024 * 1024;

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
            metadata_bytes: 0,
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
    /// Cumulative metadata key and value bytes added so far.
    metadata_bytes: usize,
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
        if self.tree.len() >= MAX_DEPTH {
            return Err(Halt::undecidable(
                Undecidable::Heap,
                format!("DIF element nesting exceeds {MAX_DEPTH} levels"),
            ));
        }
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
            let next_bytes = self
                .metadata_bytes
                .saturating_add(key.len())
                .saturating_add(value.len());
            if next_bytes > MAX_METADATA_BYTES {
                return Err(Halt::undecidable(
                    Undecidable::Heap,
                    "DIF metadata size exceeds limit",
                ));
            }
            self.metadata_bytes = next_bytes;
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

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::{MAX_DEPTH, parse_dif};
    use crate::java_charset::JdkCharsets;
    use crate::tika::{ExtractionError, Metadata, Options, Undecidable};

    #[test]
    fn deeply_nested_elements_halt_with_undecidable_heap() {
        let mut xml = String::from("<DIF>\n");
        for depth in 0..=MAX_DEPTH {
            let _ = writeln!(xml, "<n{depth}>");
        }
        xml.push_str("leaf");
        for depth in (0..=MAX_DEPTH).rev() {
            let _ = writeln!(xml, "</n{depth}>");
        }
        xml.push_str("</DIF>");

        let mut metadata = Metadata::new();
        let options = Options {
            write_limit: None,
            charsets: &JdkCharsets,
        };
        let err = parse_dif(
            xml.as_bytes(),
            "application/dif+xml",
            &mut metadata,
            options,
        )
        .unwrap_err();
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
    fn many_leaf_tags_halt_with_undecidable_heap() {
        const NESTING: usize = 90;
        const LEAF_COUNT: usize = 250;
        let pad = "a".repeat(500);
        let mut xml = String::new();
        for depth in 0..NESTING {
            let _ = writeln!(xml, "<e{depth}_{pad}>");
        }
        for _ in 0..LEAF_COUNT {
            xml.push_str("<L>v</L>");
        }
        for depth in (0..NESTING).rev() {
            let _ = writeln!(xml, "</e{depth}_{pad}>");
        }

        let mut metadata = Metadata::new();
        let options = Options {
            write_limit: None,
            charsets: &JdkCharsets,
        };
        let err = parse_dif(
            xml.as_bytes(),
            "application/dif+xml",
            &mut metadata,
            options,
        )
        .unwrap_err();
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
}
