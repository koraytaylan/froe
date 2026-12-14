//! `AbstractPDF2XHTML.extractBookmarkText`: the document outline as nested
//! `ul`/`li` lists.

use std::collections::HashSet;

use super::lookup::{self, Node};
use super::{Extraction, actions};
use crate::tika::pdf::cos::{PdfError, PdfResult};

/// `AbstractPDF2XHTML.MAX_BOOKMARK_ITEMS`.
const MAXIMUM_BOOKMARK_ITEMS: usize = 10_000;
/// Maximum outline bookmark recursion depth.
const MAX_BOOKMARK_DEPTH: usize = 256;

impl Extraction<'_, '_, '_> {
    /// `extractBookmarkText()`.
    pub(super) fn extract_bookmarks(&mut self) -> PdfResult<()> {
        let outline = lookup::item(self.pdf.objects, self.pdf.catalog.dictionary(), "Outlines")?;
        if let Some(outline) = outline.as_ref().and_then(Node::of) {
            let mut seen = HashSet::new();
            let mut item_count = 0;
            self.extract_bookmark_level(&outline, &mut seen, &mut item_count, 0)?;
        }
        Ok(())
    }

    /// `extractBookmarkText(bookmark, seen, itemCount)`.
    fn extract_bookmark_level(
        &mut self,
        node: &Node,
        seen: &mut HashSet<usize>,
        item_count: &mut usize,
        depth: usize,
    ) -> PdfResult<()> {
        if depth >= MAX_BOOKMARK_DEPTH {
            return Err(PdfError::Undecidable(
                crate::tika::Undecidable::StackDepth,
                "outline bookmarks nested deeper than limit".to_owned(),
            ));
        }
        let Some(mut current) = self.outline_item(node, "First")? else {
            return Ok(());
        };
        if seen.contains(&current.identity()) || *item_count > MAXIMUM_BOOKMARK_ITEMS {
            return Ok(());
        }
        self.start("ul")?;
        loop {
            if seen.contains(&current.identity()) || *item_count > MAXIMUM_BOOKMARK_ITEMS {
                break;
            }
            seen.insert(current.identity());
            self.start("li")?;
            let title = lookup::string(self.pdf.objects, current.dictionary(), "Title")?;
            self.characters(title.as_deref().unwrap_or(""))?;
            self.end("li")?;
            actions::outline_action(self.pdf, &current)?;
            *item_count += 1;
            self.extract_bookmark_level(&current, seen, item_count, depth + 1)?;
            let next = self.outline_item(&current, "Next")?;
            match next {
                Some(next) => current = next,
                None => break,
            }
        }
        self.end("ul")
    }

    /// `PDOutlineNode.getOutlineItem(name)`: the entry if it is a dictionary.
    fn outline_item(&self, node: &Node, key: &str) -> PdfResult<Option<Node>> {
        Ok(lookup::item(self.pdf.objects, node.dictionary(), key)?
            .as_ref()
            .and_then(Node::of))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::rc::Rc;

    use super::MAX_BOOKMARK_DEPTH;
    use crate::tika::JavaCharsets;
    use crate::tika::metadata::Metadata;
    use crate::tika::pdf::cos::{Dictionary, Object, ObjectKey, Objects, PdfError};
    use crate::tika::pdf::extract::{Extraction, Pdf};
    use crate::tika::sink::Document;

    struct NoCharsets;

    impl JavaCharsets for NoCharsets {
        fn decode(&self, _: &str, _: &[u8]) -> Option<Vec<u16>> {
            None
        }
    }

    #[test]
    fn outline_depth_cap_returns_stack_depth() {
        let mut child = Dictionary::new();
        child.set("Title", Object::String(Rc::from(b"leaf".as_slice())));

        let mut first = Dictionary::new();
        first.set("Title", Object::String(Rc::from(b"parent".as_slice())));
        first.set(
            "First",
            Object::Reference(ObjectKey {
                number: 3,
                generation: 0,
            }),
        );

        let mut root = Dictionary::new();
        root.set(
            "First",
            Object::Reference(ObjectKey {
                number: 2,
                generation: 0,
            }),
        );

        let mut pages = Dictionary::new();
        pages.set("Type", Object::Name(Rc::from("Pages")));
        pages.set("Count", Object::Integer(1));

        let mut catalog = Dictionary::new();
        catalog.set(
            "Pages",
            Object::Reference(ObjectKey {
                number: 4,
                generation: 0,
            }),
        );

        let mut table = HashMap::new();
        for (number, dict) in [(1, catalog), (2, first), (3, child), (4, pages)] {
            table.insert(
                ObjectKey {
                    number,
                    generation: 0,
                },
                Ok(Object::Dictionary(Rc::new(dict))),
            );
        }
        let objects = Objects { table };
        let mut trailer = Dictionary::new();
        trailer.set(
            "Root",
            Object::Reference(ObjectKey {
                number: 1,
                generation: 0,
            }),
        );
        let pdf = Pdf::new(&objects, &trailer, 1.4, None).unwrap();
        let mut metadata = Metadata::new();
        let mut document = Document::new(&mut metadata, None);
        let options = crate::tika::Options {
            write_limit: None,
            charsets: &NoCharsets,
        };
        let mut extraction = Extraction::new(&pdf, &mut document, None, options);
        let outline_node = super::Node::Plain(Rc::new(root));
        let mut seen = HashSet::new();
        let mut item_count = 0;
        let result = extraction.extract_bookmark_level(
            &outline_node,
            &mut seen,
            &mut item_count,
            MAX_BOOKMARK_DEPTH - 1,
        );
        assert!(matches!(
            result,
            Err(PdfError::Undecidable(
                crate::tika::Undecidable::StackDepth,
                _
            ))
        ));
    }
}
