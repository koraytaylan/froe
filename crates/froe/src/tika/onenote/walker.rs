//! `OneNoteTreeWalker` with the parser's default `OneNoteTreeWalkerOptions`:
//! `crawlAllFileNodesFromRoot`, so every file node of the root list is
//! walked depth first — its child list, its property set, its file data —
//! and every object a property refers to is walked again where it is
//! referred to.
//!
//! What becomes text:
//!
//! * `TextExtendedAscii` (`0x1C003498`): its bytes as US-ASCII in a `p`;
//! * `RichEditTextUnicode` (`0x1C001C22`): the UTF-16LE text before the
//!   first aligned pair of zero bytes — none, or one at the start, writes
//!   nothing — as a `p`, or as an `a` with the hyperlink's display text
//!   when it matches `﷟HYPERLINK\s+"([^"]+)"([^"]+)$`;
//! * file data: an embedded parse of the bytes (which writes nothing in
//!   the image) and an empty `div class="embedded"`.
//!
//! The options name three UTF-16 properties to print, but the walker asks
//! the set for the property's ID object rather than its enum, so no
//! UTF-16 property is ever printed. Authors and timestamps are collected
//! for the metadata Tika sets after the walk.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::store::{
    ChunkReference, Cursor, ExtendedGuid, Fault, FileAccess, FileNode, FileNodeList, Outcome,
    PropertyValue,
};
use crate::tika::charsets::decode_fixed;
use crate::tika::embedded::parse_embedded;
use crate::tika::metadata::Metadata;
use crate::tika::sink::{Document, Halt};
use crate::tika::{ExtractionError, Options, Undecidable};

/// The property IDs the walk branches on (`OneNotePropertyEnum`).
mod property {
    pub(super) const LAST_MODIFIED_TIME_STAMP: i64 = 0x1800_1D77;
    pub(super) const CREATION_TIME_STAMP: i64 = 0x1400_1D09;
    pub(super) const LAST_MODIFIED_TIME: i64 = 0x1400_1D7A;
    pub(super) const AUTHOR: i64 = 0x1C00_1D75;
    pub(super) const AUTHOR_MOST_RECENT: i64 = 0x2000_1D79;
    pub(super) const AUTHOR_ORIGINAL: i64 = 0x2000_1D78;
    pub(super) const TEXT_EXTENDED_ASCII: i64 = 0x1C00_3498;
    pub(super) const RG_OUTLINE_INDENT_DISTANCE: i64 = 0x1C00_1C12;
    pub(super) const NOTEBOOK_MANAGEMENT_ENTITY_GUID: i64 = 0x1C00_1C30;
    pub(super) const RICH_EDIT_TEXT_UNICODE: i64 = 0x1C00_1C22;
}

/// Seconds from 1970 to 1980 (`TIME32_EPOCH_DIFF_1980`).
const TIME32_EPOCH_DIFFERENCE: i64 = 315_532_800;
/// Seconds from 1970 to 1601 (`DATETIME_EPOCH_DIFF_1601`).
const DATETIME_EPOCH_DIFFERENCE: i64 = -11_644_473_600;
/// Walk depth (`walkFileNode` frames) froe follows; past it the image's
/// outcome depends on its thread's stack.
const MAXIMUM_WALK_DEPTH: usize = 256;
/// Maximum cumulative `IOException` stream exception records kept in
/// metadata across the walk (including quiet-node replays).
const MAX_STREAM_EXCEPTIONS: usize = 10_000;
/// Maximum cumulative `walk_node` visits across a single `Walker::walk`
/// so an emitting DAG cannot force exponential traversal.
const MAX_WALK_VISITS: usize = 2_000_000;
/// Maximum cumulative distinct author bytes retained across all author sets
/// in [`Collected`] (64 MiB).
const MAX_AUTHOR_BYTES: usize = 64 << 20;
/// `TikaCoreProperties.TIKA_META_EXCEPTION_EMBEDDED_STREAM`.
const EMBEDDED_STREAM_EXCEPTION: &str = "X-TIKA:EXCEPTION:embedded_stream_exception";

/// Insertion-ordered set of distinct raw UTF-16LE author byte sequences.
#[derive(Debug, Default)]
pub(super) struct AuthorSet {
    ordered: Vec<Rc<[u8]>>,
    seen: HashSet<Rc<[u8]>>,
}

impl AuthorSet {
    /// Inserts `bytes` if not already present, preserving first-seen order and
    /// enforcing [`MAX_AUTHOR_BYTES`] cumulatively via `total_bytes`.
    fn insert(&mut self, bytes: &[u8], total_bytes: &mut usize) -> Outcome {
        if !self.seen.contains(bytes) {
            let next_total = total_bytes
                .checked_add(bytes.len())
                .filter(|&total| total <= MAX_AUTHOR_BYTES)
                .ok_or_else(|| {
                    Fault::undecidable(
                        Undecidable::Heap,
                        "OneNoteParser: distinct author bytes exceed heap budget",
                    )
                })?;
            let owned: Rc<[u8]> = Rc::from(bytes);
            self.seen.insert(Rc::clone(&owned));
            self.ordered.push(owned);
            *total_bytes = next_total;
        }
        Ok(())
    }

    /// The distinct entries in first-seen order.
    pub(super) fn as_slice(&self) -> &[Rc<[u8]>] {
        &self.ordered
    }
}

/// What the walk collects for the metadata set after it.
#[derive(Debug, Default)]
pub(super) struct Collected {
    /// `authors`, as their UTF-16LE bytes, in first-seen order.
    pub(super) authors: AuthorSet,
    /// `mostRecentAuthors`.
    pub(super) most_recent_authors: AuthorSet,
    /// `originalAuthors`.
    pub(super) original_authors: AuthorSet,
    /// Cumulative distinct byte count stored across all three [`AuthorSet`]s.
    author_bytes: usize,
    /// `lastModifiedTimestamp` in epoch seconds; `None` for `Instant.MIN`.
    pub(super) last_modified_timestamp: Option<i64>,
    /// `creationTimestamp`.
    pub(super) creation_timestamp: i64,
    /// `lastModified`.
    pub(super) last_modified: i64,
}

/// What a walk of one node from given author flags did, when it wrote
/// nothing and completed: walking the node again from the same flags does
/// the same, which changes nothing but these (`Collected` only takes
/// minima, maxima and set members the first walk already took).
#[derive(Clone, Copy, Debug)]
struct Quiet {
    /// The author flags it left.
    flags: (bool, bool),
    /// The frames it stacked, its own included.
    depth: usize,
    /// The `IOException`s it recorded in the metadata.
    stream_exceptions: usize,
    /// The file position it left.
    position: i64,
}

/// The walk over a deserialized document.
pub(super) struct Walker<'w, 'm, 'a> {
    document: &'w mut Document<'m>,
    file: &'w mut FileAccess<'a>,
    root: &'w FileNodeList,
    objects: &'w HashMap<ExtendedGuid, Vec<usize>>,
    options: Options<'w>,
    /// What the metadata will be made of.
    pub(super) collected: Collected,
    most_recent_author_next: bool,
    original_author_next: bool,
    /// The nodes being walked, with the events written when each began.
    stack: Vec<(usize, u64)>,
    events: u64,
    /// The deepest the stack has been since the current node's walk began.
    deepest: usize,
    /// `IOException`s recorded in the metadata so far.
    stream_exceptions: usize,
    /// Cumulative `walk_node` visits so far.
    walk_visits: usize,
    /// Walks that wrote nothing, by node and author flags: the walk is
    /// exponential in a chain of objects that refer to the next one twice,
    /// and a walk that writes nothing is repeated without being redone.
    quiet: HashMap<(usize, (bool, bool)), Quiet>,
}

impl<'w, 'm, 'a> Walker<'w, 'm, 'a> {
    /// A walk of `root`, resolving references through `objects`.
    pub(super) fn new(
        document: &'w mut Document<'m>,
        file: &'w mut FileAccess<'a>,
        root: &'w FileNodeList,
        objects: &'w HashMap<ExtendedGuid, Vec<usize>>,
        options: Options<'w>,
    ) -> Self {
        Self {
            document,
            file,
            root,
            objects,
            options,
            collected: Collected {
                creation_timestamp: i64::MAX,
                last_modified: i64::MIN,
                ..Collected::default()
            },
            most_recent_author_next: false,
            original_author_next: false,
            stack: Vec::new(),
            events: 0,
            deepest: 0,
            stream_exceptions: 0,
            walk_visits: 0,
            quiet: HashMap::new(),
        }
    }

    /// `walkTree`: the root list.
    pub(super) fn walk(&mut self) -> Outcome {
        self.walk_list(self.root)
    }

    /// `walkFileNodeList`.
    fn walk_list(&mut self, list: &'w FileNodeList) -> Outcome {
        for child in &list.children {
            self.walk_node(child)?;
        }
        Ok(())
    }

    /// `walkFileNode`, with the recursion bounds froe needs: a node met
    /// again inside its own walk repeats forever.
    fn walk_node(&mut self, node: &'w FileNode) -> Outcome {
        self.walk_visits += 1;
        if self.walk_visits > MAX_WALK_VISITS {
            return Err(Fault::undecidable(
                Undecidable::Hang,
                "OneNoteParser: node walk visits exceed froe's traversal budget",
            ));
        }
        let key = std::ptr::from_ref(node) as usize;
        let repeated = self.stack.iter().find(|(seen, _)| *seen == key).copied();
        if let Some((_, events_then)) = repeated
            && events_then == self.events
        {
            // The object refers back to itself and writes nothing on the
            // way: the recursion ends in `StackOverflowError`.
            return Err(Fault::thrown(
                "StackOverflowError: an object refers to itself",
            ));
        }
        if self.stack.len() >= MAXIMUM_WALK_DEPTH {
            return Err(self.too_deep());
        }
        let flags = (self.most_recent_author_next, self.original_author_next);
        if let Some(quiet) = self.quiet.get(&(key, flags)).copied()
            && self.stack.len() + quiet.depth <= MAXIMUM_WALK_DEPTH
        {
            // The walk wrote nothing, so the objects it reached do not
            // lead back to the stack (that walk would have overflowed).
            if self
                .stream_exceptions
                .saturating_add(quiet.stream_exceptions)
                > MAX_STREAM_EXCEPTIONS
            {
                return Err(Fault::undecidable(
                    Undecidable::Heap,
                    "OneNoteParser: embedded stream exceptions past what froe holds; whether the \
                     image's heap does is not part of the input",
                ));
            }
            (self.most_recent_author_next, self.original_author_next) = quiet.flags;
            for _ in 0..quiet.stream_exceptions {
                self.stream_exception()?;
            }
            self.file.seek(quiet.position)?;
            self.deepest = self.deepest.max(self.stack.len() + quiet.depth);
            return Ok(());
        }
        let (events, exceptions, deepest) = (self.events, self.stream_exceptions, self.deepest);
        self.stack.push((key, self.events));
        self.deepest = self.stack.len();
        let outcome = self.walk_node_body(node);
        self.stack.pop();
        let depth = self.deepest - self.stack.len();
        self.deepest = deepest.max(self.deepest);
        if outcome.is_ok() && self.events == events {
            let quiet = Quiet {
                flags: (self.most_recent_author_next, self.original_author_next),
                depth,
                stream_exceptions: self.stream_exceptions - exceptions,
                position: self.file.position(),
            };
            self.quiet.insert((key, flags), quiet);
        }
        outcome
    }

    /// Records the `IOException` of file data that runs past the file on
    /// the parent's metadata.
    fn stream_exception(&mut self) -> Outcome {
        if self.stream_exceptions >= MAX_STREAM_EXCEPTIONS {
            return Err(Fault::undecidable(
                Undecidable::Heap,
                "OneNoteParser: embedded stream exceptions past what froe holds; whether the \
                 image's heap does is not part of the input",
            ));
        }
        self.stream_exceptions += 1;
        self.document
            .metadata
            .add_name(EMBEDDED_STREAM_EXCEPTION, "java.io.IOException");
        Ok(())
    }

    /// Past the depth froe follows. A cycle that writes text never ends:
    /// without a write limit it ends in an exception whichever comes
    /// first (`StackOverflowError` or the zip-bomb check); with one, it
    /// depends on how deep the image's stack is.
    fn too_deep(&self) -> Fault {
        let mut keys: Vec<usize> = self.stack.iter().map(|(key, _)| *key).collect();
        keys.sort_unstable();
        let cyclic = keys.windows(2).any(|pair| pair[0] == pair[1]);
        if cyclic && self.options.write_limit.is_none() {
            Fault::thrown("StackOverflowError: objects refer to each other without end")
        } else {
            Fault::undecidable(
                Undecidable::StackDepth,
                "OneNoteParser: the walk nests deeper than froe follows; where the image's stack \
                 ends is not part of the input",
            )
        }
    }

    /// The child list, the property set, the file data.
    fn walk_node_body(&mut self, node: &'w FileNode) -> Outcome {
        if node.children.has_header {
            self.walk_list(&node.children)?;
        }
        if let Some(properties) = &node.property_set {
            self.walk_properties(properties)?;
        }
        if let Some(file_data) = node.file_data
            && file_data != ChunkReference::NIL
        {
            self.walk_file_data(file_data)?;
        }
        Ok(())
    }

    /// `walkFileDataStoreObjectReference` and `handleEmbedded`.
    fn walk_file_data(&mut self, file_data: ChunkReference) -> Outcome {
        let mut content = Cursor::at_file(self.file);
        content.reposition(self.file, file_data)?;
        if file_data.count > self.file.size() {
            return Err(Fault::thrown(
                "TikaMemoryLimitException: file data store cb",
            ));
        }
        let length = file_data.count as i32;
        if length < 0 {
            return Err(Fault::thrown("IllegalArgumentException: capacity < 0"));
        }
        let Ok(bytes) = self.file.slice_exact(length as usize) else {
            // The `IOException` is recorded on the parent's metadata.
            self.stream_exception()?;
            return Ok(());
        };
        let mut embedded_metadata = Metadata::new();
        parse_embedded(
            self.document,
            bytes,
            &mut embedded_metadata,
            false,
            self.options,
        )
        .map_err(from_halt)?;
        self.event();
        self.document
            .start_with_class("div", Some("embedded"))
            .map_err(from_halt)?;
        self.document.end("div").map_err(from_halt)
    }

    /// `processPropertySet`.
    fn walk_properties(&mut self, properties: &'w [PropertyValue]) -> Outcome {
        for value in properties {
            self.walk_property(value)?;
        }
        Ok(())
    }

    /// `processPropertyValue`: the value by its property, then the objects
    /// it refers to, then its nested values.
    fn walk_property(&mut self, value: &'w PropertyValue) -> Outcome {
        match value.property_id {
            property::LAST_MODIFIED_TIME_STAMP => {
                let seconds = value.scalar / 10_000_000 + DATETIME_EPOCH_DIFFERENCE;
                let latest = &mut self.collected.last_modified_timestamp;
                if latest.is_none_or(|current| seconds > current) {
                    *latest = Some(seconds);
                }
            }
            property::CREATION_TIME_STAMP => {
                let created = value.scalar.wrapping_add(TIME32_EPOCH_DIFFERENCE);
                self.collected.creation_timestamp = self.collected.creation_timestamp.min(created);
            }
            property::LAST_MODIFIED_TIME => {
                let modified = value.scalar.wrapping_add(TIME32_EPOCH_DIFFERENCE);
                self.collected.last_modified = self.collected.last_modified.max(modified);
            }
            property::AUTHOR => self.author(value)?,
            property::AUTHOR_MOST_RECENT => self.most_recent_author_next = true,
            property::AUTHOR_ORIGINAL => self.original_author_next = true,
            _ if (1..=6).contains(&value.property_type) => {}
            _ => self.data(value)?,
        }
        for id in &value.compact_ids {
            if let Some(path) = self.objects.get(id) {
                let node = self.dereference(path)?;
                self.walk_node(node)?;
            }
        }
        self.walk_properties(&value.property_set)
    }

    /// `FileNodePtr.dereference`.
    fn dereference(&self, path: &[usize]) -> Outcome<&'w FileNode> {
        let Some((&first, rest)) = path.split_first() else {
            return Err(Fault::thrown("NullPointerException: an empty node path"));
        };
        let missing = || Fault::thrown("IndexOutOfBoundsException: a node path past its list");
        let mut node = self.root.children.get(first).ok_or_else(missing)?;
        for &index in rest {
            node = node.children.children.get(index).ok_or_else(missing)?;
        }
        Ok(node)
    }

    /// `getAuthor`, filed by the flag the previous property left.
    fn author(&mut self, value: &PropertyValue) -> Outcome {
        let bytes = self.raw_bytes(value.raw_data)?;
        let set = if self.most_recent_author_next {
            &mut self.collected.most_recent_authors
        } else if self.original_author_next {
            &mut self.collected.original_authors
        } else {
            &mut self.collected.authors
        };
        set.insert(bytes, &mut self.collected.author_bytes)?;
        self.most_recent_author_next = false;
        self.original_author_next = false;
        Ok(())
    }

    /// The value's data, read as Tika reads it: whether it is printed
    /// depends on the property, whether the read throws only on where it
    /// points.
    fn data(&mut self, value: &PropertyValue) -> Outcome {
        let id = value.property_id;
        let is_binary = matches!(
            id,
            property::RG_OUTLINE_INDENT_DISTANCE
                | property::NOTEBOOK_MANAGEMENT_ENTITY_GUID
                | property::RICH_EDIT_TEXT_UNICODE
        );
        if id == property::TEXT_EXTENDED_ASCII {
            let bytes = self.raw_bytes(value.raw_data)?;
            let text = decode_fixed("US-ASCII", bytes);
            return self.paragraph(&text);
        }
        if !is_binary {
            self.raw_bytes(value.raw_data)?;
            return Ok(());
        }
        let mut content = Cursor::at_file(self.file);
        content.reposition(self.file, value.raw_data)?;
        if i64::from(content.room() as i32) > self.file.size() {
            return Err(Fault::thrown("TikaMemoryLimitException: binary property"));
        }
        if id == property::RICH_EDIT_TEXT_UNICODE {
            let bytes = self.file.slice_allocated(content.room() as i32)?;
            return self.rich_text(bytes);
        }
        Ok(())
    }

    /// Positions to `raw_data` and borrows `size()` bytes after the
    /// `TikaMemoryLimitException` check.
    fn raw_bytes(&mut self, raw_data: ChunkReference) -> Outcome<&'a [u8]> {
        let mut content = Cursor::at_file(self.file);
        content.reposition(self.file, raw_data)?;
        let size = content.room() as i32;
        if i64::from(size) > self.file.size() {
            return Err(Fault::thrown("TikaMemoryLimitException: property data"));
        }
        self.file.slice_allocated(size)
    }

    /// `handleRichEditTextUnicode`: the text before the first aligned
    /// pair of zero bytes.
    fn rich_text(&mut self, bytes: &[u8]) -> Outcome {
        let first_null = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .position(|pair| *pair == [0, 0])
            .map_or(0, |pair| pair * 2);
        if first_null == 0 {
            return Ok(());
        }
        let text = decode_fixed("UTF-16LE", &bytes[..first_null]);
        if let Some(display) = hyperlink_display(&text) {
            self.event();
            self.document.start("a").map_err(from_halt)?;
            self.document.characters(display).map_err(from_halt)?;
            return self.document.end("a").map_err(from_halt);
        }
        self.paragraph(&text)
    }

    /// `startElement("p")`, the text, `endElement("p")`.
    fn paragraph(&mut self, text: &[u16]) -> Outcome {
        self.event();
        self.document.start("p").map_err(from_halt)?;
        if !text.is_empty() {
            self.document.characters(text).map_err(from_halt)?;
        }
        self.document.end("p").map_err(from_halt)
    }

    /// Records that the walk wrote something.
    fn event(&mut self) {
        self.events += 1;
    }
}

/// The sink's halt as a fault.
pub(super) fn from_halt(halt: Halt) -> Fault {
    match halt {
        Halt::WriteLimit => Fault::Limit,
        Halt::Error(ExtractionError::Failed { reason }) => Fault::Thrown(reason),
        Halt::Error(ExtractionError::Undecidable { cause, reason }) => {
            Fault::Undecidable(cause, reason)
        }
    }
}

/// The display text of a `﷟HYPERLINK\s+"([^"]+)"([^"]+)$` match
/// (`Matcher.find`): group 2 runs from the closing quote of the URL to
/// the end of the text, so it matches only where no quote follows.
fn hyperlink_display(text: &[u16]) -> Option<&[u16]> {
    const KEYWORD: &[u8] = b"HYPERLINK";
    const QUOTE: u16 = b'"' as u16;
    let is_space = |unit: u16| matches!(unit, 0x20 | 0x09 | 0x0a | 0x0b | 0x0c | 0x0d);
    (0..text.len()).find_map(|start| {
        let rest = text[start..].strip_prefix(&[0xFDDF])?;
        let keyword_matches = rest.len() >= KEYWORD.len()
            && rest
                .iter()
                .zip(KEYWORD)
                .all(|(&unit, &letter)| unit == u16::from(letter));
        if !keyword_matches {
            return None;
        }
        let rest = &rest[KEYWORD.len()..];
        let spaces = rest.iter().take_while(|&&unit| is_space(unit)).count();
        let rest = rest[spaces..]
            .strip_prefix(&[QUOTE])
            .filter(|_| spaces > 0)?;
        let url = rest.iter().position(|&unit| unit == QUOTE)?;
        let display = &rest[url + 1..];
        (url > 0 && !display.is_empty() && !display.contains(&QUOTE)).then_some(display)
    })
}

#[cfg(test)]
mod tests {
    use super::{Walker, hyperlink_display};
    use crate::java_charset::JdkCharsets;
    use crate::tika::metadata::Metadata;
    use crate::tika::onenote::store::{
        ChunkReference, ExtendedGuid, Fault, FileAccess, FileNode, FileNodeList, PropertyValue,
    };
    use crate::tika::sink::Document;
    use crate::tika::{Options, Undecidable};
    use std::collections::HashMap;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn a_hyperlink_shows_its_display_text() {
        let text = units("see \u{FDDF}HYPERLINK \"https://example.com\"Example");
        assert_eq!(hyperlink_display(&text), Some(&units("Example")[..]));
    }

    #[test]
    fn a_quote_after_the_url_means_no_match() {
        // `([^"]+)$` must run to the end without a quote.
        let text = units("\u{FDDF}HYPERLINK \"x\"display\"tail");
        assert_eq!(hyperlink_display(&text), None);
    }

    #[test]
    fn the_keyword_needs_whitespace_and_a_url() {
        assert_eq!(hyperlink_display(&units("\u{FDDF}HYPERLINK\"x\"y")), None);
        assert_eq!(hyperlink_display(&units("\u{FDDF}HYPERLINK \"\"y")), None);
        assert_eq!(hyperlink_display(&units("\u{FDDF}HYPERLINK \"x\"")), None);
        let tabbed = units("\u{FDDF}HYPERLINK\t\t\"x\"y");
        assert_eq!(hyperlink_display(&tabbed), Some(&units("y")[..]));
    }

    #[test]
    fn quiet_stream_exception_dag_bomb_halts_with_undecidable_heap() {
        const LEVELS: usize = 20;
        let guid = |n: usize| ExtendedGuid {
            guid: [0; 16],
            number: n as i64,
        };
        let mut children = Vec::with_capacity(LEVELS);
        let mut objects = HashMap::new();
        for level in 0..LEVELS {
            objects.insert(guid(level), vec![level]);
            let mut node = FileNode::default();
            if level + 1 < LEVELS {
                node.property_set = Some(vec![PropertyValue {
                    property_type: 1,
                    compact_ids: vec![guid(level + 1), guid(level + 1)],
                    ..PropertyValue::default()
                }]);
            } else {
                node.file_data = Some(ChunkReference { start: 3, count: 4 });
            }
            children.push(node);
        }
        let root = FileNodeList {
            has_header: true,
            children,
        };
        let backing = [0_u8; 5];
        let mut file = FileAccess::new(&backing);
        let mut metadata = Metadata::new();
        let mut document = Document::new(&mut metadata, None);
        let options = Options {
            write_limit: None,
            charsets: &JdkCharsets,
        };
        let mut walker = Walker::new(&mut document, &mut file, &root, &objects, options);
        let err = walker.walk().unwrap_err();
        assert!(
            matches!(err, Fault::Undecidable(Undecidable::Heap, _)),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn many_distinct_authors_preserve_insertion_order() {
        use super::property;

        const DISTINCT: usize = 10_000;
        let mut backing = Vec::new();
        let mut props = Vec::with_capacity(DISTINCT * 2);
        let mut expected = Vec::with_capacity(DISTINCT);
        for i in (0..DISTINCT).rev() {
            let encoded: Vec<u8> = format!("Author-{i:05}")
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            let start = backing.len() as i64;
            let count = encoded.len() as i64;
            backing.extend_from_slice(&encoded);
            expected.push(encoded);
            props.push(PropertyValue {
                property_id: property::AUTHOR,
                raw_data: ChunkReference { start, count },
                ..PropertyValue::default()
            });
        }
        // Interleave duplicates of already-seen authors in reverse order.
        for i in (0..DISTINCT).step_by(3) {
            let entry = &expected[i];
            let start = backing.len() as i64;
            let count = entry.len() as i64;
            backing.extend_from_slice(entry);
            props.push(PropertyValue {
                property_id: property::AUTHOR,
                raw_data: ChunkReference { start, count },
                ..PropertyValue::default()
            });
        }

        let root = FileNodeList {
            has_header: true,
            children: vec![FileNode {
                property_set: Some(props),
                ..FileNode::default()
            }],
        };
        let objects = HashMap::new();
        let mut file = FileAccess::new(&backing);
        let mut metadata = Metadata::new();
        let mut document = Document::new(&mut metadata, None);
        let options = Options {
            write_limit: None,
            charsets: &JdkCharsets,
        };
        let mut walker = Walker::new(&mut document, &mut file, &root, &objects, options);
        walker.walk().unwrap();
        assert_eq!(
            walker
                .collected
                .authors
                .as_slice()
                .iter()
                .map(AsRef::as_ref)
                .collect::<Vec<&[u8]>>(),
            expected.iter().map(Vec::as_slice).collect::<Vec<&[u8]>>()
        );
    }

    #[test]
    fn repeated_multi_mb_references_borrow_without_copy_churn() {
        use super::property;

        const NODES: usize = 2_500;
        const CHUNK_LEN: usize = 2 * 1024 * 1024;
        let backing = vec![0x41_u8; CHUNK_LEN];
        let chunk = ChunkReference {
            start: 0,
            count: CHUNK_LEN as i64,
        };
        let mut children = Vec::with_capacity(NODES);
        for index in 0..NODES {
            let mut properties = vec![PropertyValue {
                property_id: 0x1C00_0001,
                property_type: 7,
                raw_data: chunk,
                ..PropertyValue::default()
            }];
            if index % 10 == 0 {
                properties.push(PropertyValue {
                    property_id: property::AUTHOR,
                    raw_data: chunk,
                    ..PropertyValue::default()
                });
            }
            children.push(FileNode {
                property_set: Some(properties),
                file_data: Some(chunk),
                ..FileNode::default()
            });
        }
        let root = FileNodeList {
            has_header: true,
            children,
        };
        let objects = HashMap::new();
        let mut file = FileAccess::new(&backing);
        let mut metadata = Metadata::new();
        let mut document = Document::new(&mut metadata, None);
        let options = Options {
            write_limit: None,
            charsets: &JdkCharsets,
        };
        let mut walker = Walker::new(&mut document, &mut file, &root, &objects, options);
        walker.walk().unwrap();
        assert_eq!(walker.collected.authors.as_slice().len(), 1);
        assert_eq!(walker.collected.authors.as_slice()[0].len(), CHUNK_LEN);
    }

    #[test]
    fn emitting_fifty_level_dag_hits_max_walk_visits() {
        use super::property;

        const LEVELS: usize = 50;
        let guid = |n: usize| ExtendedGuid {
            guid: [0; 16],
            number: n as i64,
        };
        let mut children = Vec::with_capacity(LEVELS);
        let mut objects = HashMap::new();
        for level in 0..LEVELS {
            objects.insert(guid(level), vec![level]);
            let mut node = FileNode::default();
            if level + 1 < LEVELS {
                node.property_set = Some(vec![PropertyValue {
                    property_type: 1,
                    compact_ids: vec![guid(level + 1), guid(level + 1)],
                    ..PropertyValue::default()
                }]);
            } else {
                node.property_set = Some(vec![PropertyValue {
                    property_id: property::TEXT_EXTENDED_ASCII,
                    raw_data: ChunkReference { start: 0, count: 1 },
                    ..PropertyValue::default()
                }]);
            }
            children.push(node);
        }
        let root = FileNodeList {
            has_header: true,
            children,
        };
        let backing = b"x";
        let mut file = FileAccess::new(backing);
        let mut metadata = Metadata::new();
        let mut document = Document::new(&mut metadata, None);
        document.bytes_read = 25_000;
        let options = Options {
            write_limit: None,
            charsets: &JdkCharsets,
        };
        let mut walker = Walker::new(&mut document, &mut file, &root, &objects, options);
        let err = walker.walk().unwrap_err();
        assert!(
            matches!(err, Fault::Undecidable(Undecidable::Hang, _)),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn distinct_overlapping_multi_mb_authors_hit_max_author_bytes() {
        use super::{MAX_AUTHOR_BYTES, property};

        const SLICE_LEN: usize = 4 << 20;
        const SLICES_NEEDED: usize = (MAX_AUTHOR_BYTES / SLICE_LEN) + 1;
        let mut backing = vec![0x41_u8; SLICE_LEN + SLICES_NEEDED];
        for (i, byte) in backing.iter_mut().take(SLICES_NEEDED).enumerate() {
            *byte = i as u8;
        }

        let mut properties = Vec::with_capacity(SLICES_NEEDED * 2);
        for index in 0..SLICES_NEEDED {
            match index % 3 {
                1 => properties.push(PropertyValue {
                    property_id: property::AUTHOR_MOST_RECENT,
                    ..PropertyValue::default()
                }),
                2 => properties.push(PropertyValue {
                    property_id: property::AUTHOR_ORIGINAL,
                    ..PropertyValue::default()
                }),
                _ => {}
            }
            properties.push(PropertyValue {
                property_id: property::AUTHOR,
                raw_data: ChunkReference {
                    start: index as i64,
                    count: SLICE_LEN as i64,
                },
                ..PropertyValue::default()
            });
        }

        let root = FileNodeList {
            has_header: true,
            children: vec![FileNode {
                property_set: Some(properties),
                ..FileNode::default()
            }],
        };
        let objects = HashMap::new();
        let mut file = FileAccess::new(&backing);
        let mut metadata = Metadata::new();
        let mut document = Document::new(&mut metadata, None);
        let options = Options {
            write_limit: None,
            charsets: &JdkCharsets,
        };
        let mut walker = Walker::new(&mut document, &mut file, &root, &objects, options);
        let err = walker.walk().unwrap_err();
        assert!(
            matches!(err, Fault::Undecidable(Undecidable::Heap, _)),
            "unexpected error: {err:?}"
        );
        assert!(walker.collected.author_bytes <= MAX_AUTHOR_BYTES);
    }
}
