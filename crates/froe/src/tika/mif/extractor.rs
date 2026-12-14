//! `MIFExtractor.parse` and `MIFContentHandler`: MIF lines to XHTML.
//!
//! The extractor reads the document line by line (`BufferedReader.readLine`:
//! `\n`, `\r` and `\r\n` end a line) and keeps a stack of open tag names:
//!
//! * a line with a `<` but no `>` whose trimmed form matches
//!   `<(\S*).*` opens the tag `group(1)`;
//! * a line whose trimmed form starts with `>` closes the innermost open
//!   tag (popped only when the word after the line's last space is its
//!   name, but ended either way; nothing happens with no tag open);
//! * any other line whose trimmed form matches `(<(\S*))(\s)(.*)(\>).*` is
//!   a whole tag: its name, then its value — up to the line's last `>`,
//!   less a leading `` ` `` and a trailing `'`, XML-escaped by commons-lang3's
//!   `escapeXml` — as characters.
//!
//! `MIFContentHandler` turns a `Para` into a `p`, passes the characters of
//! `String` tags (and of anything while an open `String` lasts), counts
//! page types, and sets four page counts at the end — before the XHTML
//! head when nothing was written, so they then add head newlines.

use super::super::sink::{Document, Step};
use crate::java_charset::stream::TextReader;

/// Java's `String.trim`: every char up to U+0020 off both ends.
fn trim(line: &[u16]) -> &[u16] {
    let start = line.iter().position(|&unit| unit > 0x20);
    let Some(start) = start else {
        return &[];
    };
    let end = line
        .iter()
        .rposition(|&unit| unit > 0x20)
        .map_or(start, |end| end + 1);
    &line[start..end]
}

/// `\s` without `UNICODE_CHARACTER_CLASS`.
fn is_space(unit: u16) -> bool {
    matches!(unit, 0x20 | 0x09 | 0x0A | 0x0B | 0x0C | 0x0D)
}

/// A char `.` does not match (no `DOTALL`, no `UNIX_LINES`).
fn is_line_terminator(unit: u16) -> bool {
    matches!(unit, 0x0A | 0x0D | 0x85 | 0x2028 | 0x2029)
}

const LT: u16 = b'<' as u16;
const GT: u16 = b'>' as u16;

/// `<(\S*).*` matched against a whole trimmed line: `group(1)`. `\S*`
/// takes the longest run; a shorter one only leaves more for `.*`.
fn open_tag(line: &[u16]) -> Option<&[u16]> {
    if line.first() != Some(&LT) {
        return None;
    }
    let run = line[1..]
        .iter()
        .take_while(|&&unit| !is_space(unit))
        .count();
    let tail = &line[1 + run..];
    (!tail.iter().any(|&unit| is_line_terminator(unit))).then_some(&line[1..=run])
}

/// `(<(\S*))(\s)(.*)(\>).*` matched against a whole trimmed line:
/// `group(2)` and `group(4)`. `\S*` must take the longest run (a shorter
/// one is followed by a non-space), then one `\s`; the greedy `(.*)` ends
/// at the last `>`, and no `.` may meet a line terminator.
fn whole_tag(line: &[u16]) -> Option<(&[u16], &[u16])> {
    if line.first() != Some(&LT) {
        return None;
    }
    let run = line[1..]
        .iter()
        .take_while(|&&unit| !is_space(unit))
        .count();
    let name = &line[1..=run];
    // The `\s` after the name: the run stopped at one, or at the end.
    if 1 + run >= line.len() {
        return None;
    }
    let rest = &line[2 + run..];
    if rest.iter().any(|&unit| is_line_terminator(unit)) {
        return None;
    }
    let last = rest.iter().rposition(|&unit| unit == GT)?;
    Some((name, &rest[..last]))
}

/// `StringEscapeUtils.escapeXml` (commons-lang3): the four basic entities
/// and `&apos;`.
fn escape_xml(value: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(value.len());
    for &unit in value {
        let entity: Option<&str> = match unit {
            0x22 => Some("&quot;"),
            0x26 => Some("&amp;"),
            0x3C => Some("&lt;"),
            0x3E => Some("&gt;"),
            0x27 => Some("&apos;"),
            _ => None,
        };
        match entity {
            Some(entity) => out.extend(entity.encode_utf16()),
            None => out.push(unit),
        }
    }
    out
}

/// `MIFContentHandler`'s state.
#[derive(Default)]
struct Handler {
    in_content: bool,
    in_page: bool,
    body_pages: u64,
    master_pages: u64,
    reference_pages: u64,
}

impl Handler {
    /// `startElement`.
    fn start(&mut self, name: &[u16], document: &mut Document<'_>) -> Step {
        if is(name, "PageType") {
            self.in_page = true;
        }
        if is(name, "Para") {
            document.start("p")?;
        }
        if is(name, "String") {
            self.in_content = true;
        }
        Ok(())
    }

    /// `characters`.
    fn characters(&mut self, text: &[u16], document: &mut Document<'_>) -> Step {
        if self.in_content {
            document.characters(text)?;
        }
        if self.in_page {
            if is(text, "BodyPage") {
                self.body_pages += 1;
            } else if is(text, "LeftMasterPage")
                || is(text, "RightMasterPage")
                || is(text, "OtherMasterPage")
            {
                self.master_pages += 1;
            } else if is(text, "ReferencePage") {
                self.reference_pages += 1;
            }
        }
        Ok(())
    }

    /// `endElement`.
    fn end(&mut self, name: &[u16], document: &mut Document<'_>) -> Step {
        if is(name, "String") {
            self.in_content = false;
        }
        if is(name, "Para") {
            document.end("p")?;
        }
        if is(name, "PageType") {
            self.in_page = false;
        }
        Ok(())
    }

    /// `endDocument`: the counts, set (not added).
    fn end_document(&self, document: &mut Document<'_>) {
        let metadata = &mut *document.metadata;
        metadata.set_name("PageCount", &self.body_pages.to_string());
        metadata.set_name("MasterPageCount", &self.master_pages.to_string());
        metadata.set_name("ReferencePageCount", &self.reference_pages.to_string());
        let total = self.body_pages + self.reference_pages + self.master_pages;
        metadata.set_name("TotalPageCount", &total.to_string());
    }
}

/// Whether the UTF-16 `units` spell `text`.
fn is(units: &[u16], text: &str) -> bool {
    units.iter().copied().eq(text.encode_utf16())
}

/// Streams lines from a [`TextReader`] with `BufferedReader.readLine`
/// boundaries (`\n`, `\r`, `\r\n`), capturing `(position, past_end)` at
/// each line terminator.
#[derive(Default)]
struct LineReader {
    after_cr: bool,
    line: Vec<u16>,
}

impl LineReader {
    /// Reads the next line into `self.line`, returning `(position, past_end)`
    /// at its terminator (or `(content_len, true)` for a final unterminated
    /// non-empty line when the stream did not throw).
    fn next_line(&mut self, reader: &mut TextReader<'_>, content_len: u64) -> Option<(u64, bool)> {
        self.line.clear();
        while let Some(unit) = reader.read() {
            if self.after_cr && unit == 0x0A {
                self.after_cr = false;
                continue;
            }
            self.after_cr = false;
            if unit == 0x0A || unit == 0x0D {
                self.after_cr = unit == 0x0D;
                return Some((reader.input().position() as u64, reader.input().past_end()));
            }
            self.line.push(unit);
        }
        (!reader.input().threw() && !self.line.is_empty()).then_some((content_len, true))
    }
}

/// Processes one decoded line through `MIFExtractor`'s open-tag stack and
/// `handler`.
fn handle_line(
    line: &[u16],
    open: &mut Vec<Vec<u16>>,
    handler: &mut Handler,
    document: &mut Document<'_>,
) -> Step {
    let trimmed = trim(line);
    if line.contains(&LT) && !line.contains(&GT) {
        if let Some(name) = open_tag(trimmed) {
            open.push(name.to_vec());
            handler.start(name, document)?;
        }
    } else if trimmed.first() == Some(&GT) {
        // `EmptyStackException` is swallowed: nothing happens.
        let Some(parent) = open.last() else {
            return Ok(());
        };
        let word = trimmed
            .iter()
            .rposition(|&unit| unit == u16::from(b' '))
            .map_or(trimmed, |space| &trimmed[space + 1..]);
        if word == parent.as_slice() {
            let popped = open.pop().expect("checked non-empty");
            handler.end(&popped, document)?;
        } else {
            handler.end(parent, document)?;
        }
    } else if let Some((name, value)) = whole_tag(trimmed) {
        // `processTag`.
        handler.start(name, document)?;
        let value = value.strip_prefix(&[u16::from(b'`')]).unwrap_or(value);
        let value = value.strip_suffix(&[u16::from(b'\'')]).unwrap_or(value);
        handler.characters(&escape_xml(value), document)?;
        handler.end(name, document)?;
    }
    Ok(())
}

/// `MIFExtractor.parse` into `MIFContentHandler` over `document`, streaming
/// lines directly from `reader`. For a zip entry (`entry`),
/// `document.bytes_read` and `document.input.past_end` are updated before
/// each line is handled with the stream state at that line's terminator
/// (`(content_len, true)` for a final unterminated line). Where the reader
/// threw, any trailing unterminated text is lost with the throw, and the
/// handler never ends the document.
pub(super) fn extract(
    reader: &mut TextReader<'_>,
    content_len: u64,
    entry: bool,
    document: &mut Document<'_>,
) -> Step {
    let mut handler = Handler::default();
    let mut open: Vec<Vec<u16>> = Vec::new();
    let mut lines = LineReader::default();
    while let Some((position, past_end)) = lines.next_line(reader, content_len) {
        if entry {
            document.bytes_read = position;
            document.input.past_end.set(past_end);
        }
        handle_line(&lines.line, &mut open, &mut handler, document)?;
    }
    if !reader.input().threw() {
        handler.end_document(document);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn tag_patterns_follow_the_regex_backtracking() {
        let line = units("<String `a > b'> # x");
        let (name, value) = whole_tag(&line).unwrap();
        assert_eq!(name, units("String").as_slice());
        assert_eq!(value, units("`a > b'").as_slice());
        assert!(whole_tag(&units("<x>")).is_none());
        assert!(whole_tag(&units("<x \u{2028}>")).is_none());
        assert_eq!(
            open_tag(&units("<Para x")).unwrap(),
            units("Para").as_slice()
        );
        assert!(open_tag(&units("<Para \u{85}")).is_none());
    }

    #[test]
    fn lines_end_as_read_line_ends_them() {
        use crate::java_charset::{Charset, stream::Availability, stream::ByteStream};

        let bytes = b"a\r\nb\rc\n\nd";
        let decoder = Charset::fixed("UTF-8").new_decoder();
        let mut reader = TextReader::new(ByteStream::new(bytes, Availability::Remaining), decoder);
        let mut lines = LineReader::default();
        let mut found = Vec::new();
        while lines.next_line(&mut reader, bytes.len() as u64).is_some() {
            found.push(lines.line.clone());
        }
        assert_eq!(
            found,
            vec![units("a"), units("b"), units("c"), units(""), units("d"),]
        );
        assert_eq!(trim(&units("\u{1} x \u{0}")), units("x").as_slice());
    }
}
