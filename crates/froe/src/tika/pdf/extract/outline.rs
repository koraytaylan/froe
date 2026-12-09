//! `AbstractPDF2XHTML.extractBookmarkText`: the document outline as nested
//! `ul`/`li` lists.

use std::collections::HashSet;

use super::lookup::{self, Node};
use super::{Extraction, actions};
use crate::tika::pdf::cos::PdfResult;

/// `AbstractPDF2XHTML.MAX_BOOKMARK_ITEMS`.
const MAXIMUM_BOOKMARK_ITEMS: usize = 10_000;

impl Extraction<'_, '_, '_> {
    /// `extractBookmarkText()`.
    pub(super) fn extract_bookmarks(&mut self) -> PdfResult<()> {
        let outline = lookup::item(self.pdf.objects, self.pdf.catalog.dictionary(), "Outlines")?;
        if let Some(outline) = outline.as_ref().and_then(Node::of) {
            let mut seen = HashSet::new();
            self.extract_bookmark_level(&outline, &mut seen, 0)?;
        }
        Ok(())
    }

    /// `extractBookmarkText(bookmark, seen, itemCount)`.
    fn extract_bookmark_level(
        &mut self,
        node: &Node,
        seen: &mut HashSet<usize>,
        mut item_count: usize,
    ) -> PdfResult<()> {
        let Some(mut current) = self.outline_item(node, "First")? else {
            return Ok(());
        };
        if seen.contains(&current.identity()) || item_count > MAXIMUM_BOOKMARK_ITEMS {
            return Ok(());
        }
        self.start("ul")?;
        loop {
            if seen.contains(&current.identity()) || item_count > MAXIMUM_BOOKMARK_ITEMS {
                break;
            }
            seen.insert(current.identity());
            self.start("li")?;
            let title = lookup::string(self.pdf.objects, current.dictionary(), "Title")?;
            self.characters(title.as_deref().unwrap_or(""))?;
            self.end("li")?;
            actions::outline_action(self.pdf, &current)?;
            self.extract_bookmark_level(&current, seen, item_count + 1)?;
            let next = self.outline_item(&current, "Next")?;
            item_count += 1;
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
