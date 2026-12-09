//! Paragraphs, lists and group ends: the elements `TextExtractor` writes.
//!
//! `paragraphStack` tracks the `p`, `li`, `ul` and `ol` elements written so
//! far, so a misaligned close does not write a mismatched end tag
//! (TIKA-2899); the newlines in the text come from those elements' ends.

use super::super::sink::{Halt, Step};
use super::control::CREATED;
use super::{Extractor, MAXIMUM_PARAGRAPH_STACK, NUMBER_TYPE_BULLET};

impl Extractor<'_, '_, '_> {
    /// `lazyStartParagraph`.
    pub(super) fn lazy_start_paragraph(&mut self) -> Step {
        if self.in_paragraph || self.paragraph_stack.contains(&"p") {
            return Ok(());
        }
        if self.group.italic {
            self.document.end("i")?;
        }
        if self.group.bold {
            self.document.end("b")?;
        }
        if self.pending_list_end != 0 && self.group.list != self.pending_list_end {
            self.end_list(self.pending_list_end)?;
            self.pending_list_end = 0;
        }
        if self.in_list() && self.pending_list_end != self.group.list {
            self.start_list(self.group.list)?;
        }
        let tag = if self.in_list() { "li" } else { "p" };
        self.document.start(tag)?;
        self.push_paragraph_tag(tag);
        if self.group.bold {
            self.document.start("b")?;
        }
        if self.group.italic {
            self.document.start("i")?;
        }
        self.in_paragraph = true;
        Ok(())
    }

    fn push_paragraph_tag(&mut self, tag: &'static str) {
        if self.paragraph_stack.len() < MAXIMUM_PARAGRAPH_STACK {
            self.paragraph_stack.push(tag);
        }
    }

    /// `endParagraph`: `preserve_styles` reopens bold and italic in a new
    /// paragraph, as `\par` and `\cell` do.
    pub(super) fn end_paragraph(&mut self, preserve_styles: bool) -> Step {
        self.push_text()?;
        if !self.in_paragraph {
            self.lazy_start_paragraph()?;
        }
        if self.in_paragraph || !self.paragraph_stack.is_empty() {
            self.close_paragraph(preserve_styles)?;
        }
        if !preserve_styles && self.pending_list_end != 0 {
            self.end_list(self.pending_list_end)?;
            self.pending_list_end = 0;
        }
        Ok(())
    }

    /// The part of `endParagraph` that ends the open paragraph or item.
    fn close_paragraph(&mut self, preserve_styles: bool) -> Step {
        if self.group.italic {
            self.document.end("i")?;
            self.group.italic = preserve_styles;
        }
        if self.group.bold {
            self.document.end("b")?;
            self.group.bold = preserve_styles;
        }
        let expected = if self.in_list() { "li" } else { "p" };
        let mut misaligned = false;
        if let Some(last) = self.paragraph_stack.pop() {
            if last == expected {
                self.document.end(expected)?;
            } else {
                self.push_paragraph_tag(last);
                misaligned = true;
            }
        }
        if misaligned {
            while let Some(tag) = self.paragraph_stack.pop() {
                self.document.end(tag)?;
            }
        }
        if preserve_styles && (self.group.bold || self.group.italic) {
            self.document.start("p")?;
            self.push_paragraph_tag("p");
            if self.group.bold {
                self.document.start("b")?;
            }
            if self.group.italic {
                self.document.start("i")?;
            }
            self.in_paragraph = true;
        } else {
            self.in_paragraph = false;
        }
        Ok(())
    }

    /// `inList`.
    pub(super) fn in_list(&self) -> bool {
        self.group.list != 0
    }

    /// `pendingListEnd()`.
    pub(super) fn pending_list_end(&mut self) {
        self.pending_list_end = self.group.list;
        self.group.list = 0;
    }

    /// `endList`: ends the list's element if it is the one on top.
    fn end_list(&mut self, list: i32) -> Step {
        let tag = self.list_tag(list)?;
        if let Some(last) = self.paragraph_stack.pop()
            && last == tag
        {
            self.document.end(tag)?;
        }
        Ok(())
    }

    /// `startList`.
    fn start_list(&mut self, list: i32) -> Step {
        let tag = self.list_tag(list)?;
        self.document.start(tag)?;
        self.push_paragraph_tag(tag);
        Ok(())
    }

    /// `isUnorderedList`: `ul` for a bullet list or an unknown one. The
    /// level indexes a nine-element array, so a level outside it throws.
    fn list_tag(&self, list: i32) -> Step<&'static str> {
        let Some(&index) = self.list_table.get(&list) else {
            return Ok("ul");
        };
        let level = usize::try_from(self.group.list_level)
            .ok()
            .filter(|level| *level < 9)
            .ok_or_else(|| {
                Halt::failed(format!(
                    "ArrayIndexOutOfBoundsException: list level {}",
                    self.group.list_level
                ))
            })?;
        Ok(
            if self.lists[index].number_type[level] == NUMBER_TYPE_BULLET {
                "ul"
            } else {
                "ol"
            },
        )
    }

    /// `processGroupEnd`.
    pub(super) fn process_group_end(&mut self) -> Step {
        if self.in_header {
            self.record_header_metadata()?;
        }
        self.ansi_skip = 0;
        self.end_embedded_group()?;
        if self.group.annotation {
            self.add_output_char(u16::from(b' '))?;
        }
        if self.group.object {
            self.embedded.set_in_object(false);
        }
        if let Some(outer) = self.groups.pop() {
            self.restore_styles(&outer)?;
            self.group = outer;
        }
        match self.field_state {
            1 => self.end_field_instruction(),
            3 => {
                self.document.end("a")?;
                self.field_state = 0;
            }
            _ => {}
        }
        Ok(())
    }

    /// Stores the header text collected for an `\info` destination.
    fn record_header_metadata(&mut self) -> Step {
        if let Some(property) = self.next_metadata.take() {
            if property.name == CREATED.name {
                // A `Calendar` date: its value never reaches the text.
                self.document.metadata.set(&property, "");
            } else {
                let value = String::from_utf16_lossy(&self.pending_buffer);
                if property.multi_valued {
                    self.add_metadata(&property, &value)?;
                } else {
                    self.document.metadata.set(&property, &value);
                }
            }
        }
        self.pending_buffer.clear();
        Ok(())
    }

    /// Ends bold and italic the group had and its parent does not, and
    /// reopens those the parent has.
    fn restore_styles(&mut self, outer: &super::GroupState) -> Step {
        if self.group.italic && (!outer.italic || self.group.bold != outer.bold) {
            self.document.end("i")?;
            self.group.italic = false;
        }
        if self.group.bold && !outer.bold {
            self.document.end("b")?;
        }
        if !self.group.bold && outer.bold {
            self.document.start("b")?;
        }
        if !self.group.italic && outer.italic {
            self.document.start("i")?;
        }
        Ok(())
    }

    /// A field instruction ended: a `HYPERLINK` makes its result a link.
    fn end_field_instruction(&mut self) {
        let instruction = String::from_utf16_lossy(&self.pending_buffer);
        self.pending_buffer.clear();
        let trimmed = instruction.trim_matches(|character: char| character <= ' ');
        self.field_state = if trimmed.starts_with("HYPERLINK") {
            2
        } else {
            0
        };
    }
}
