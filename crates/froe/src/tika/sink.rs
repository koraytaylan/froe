//! The handler chain a parser writes into, as far as the text depends on it.
//!
//! A parser writes SAX events to Tika 1.28.5's `XHTMLContentHandler`
//! (`org.apache.tika.sax`), a `SafeContentHandler`; they pass through
//! `CompositeParser`'s `TaggedContentHandler` and `AutoDetectParser`'s
//! `SecureContentHandler` to Oak's `WriteOutContentHandler`, which keeps
//! the characters and ignorable whitespace and nothing else:
//!
//! * `XHTMLContentHandler` opens `html` and `head` lazily, writes a `meta`
//!   element per metadata value and the `dc:title` value as the title when
//!   the first body content arrives, a tab before `li`, `dd`, `dt`, `td`,
//!   `th` and `frame`, and a newline after each block element it ends;
//! * `SafeContentHandler` replaces, within each `characters` call, every
//!   code point XML 1.0 cannot carry — and `C1` controls — with U+FFFD; a
//!   surrogate pair split across two calls is two replacements;
//! * `SecureContentHandler` throws once 100 elements nest, or once it has
//!   passed more than a million characters and more than a hundred per
//!   input byte read;
//! * `WriteOutContentHandler` keeps whole chunks while they fit its limit,
//!   then the part of the chunk that fits, and throws to stop the parse.

use super::ExtractionError;
use super::metadata::{Metadata, TITLE};
use std::cell::Cell;
use std::rc::Rc;

/// How the stream a parser reads ends, as its reads meet the end.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum InputEnd {
    /// A read past the data gets what remains, then `-1`
    /// (`ByteArrayInputStream`, or a zip entry whose `-1` the detector
    /// already met).
    #[default]
    Ends,
    /// A zip entry's `TikaInputStream` whose `-1` is still to come:
    /// `available()` counts one byte more until a read meets the end.
    EntryEnds,
    /// A zip entry's `TikaInputStream` whose next read of the zip stream
    /// throws: a read asking for more than the data delivered throws, and
    /// loses what it had.
    Throws,
}

/// The stream a parser reads, as its streams need to know it: how it ends,
/// and a flag its reads raise once one asked past the data.
#[derive(Clone, Debug, Default)]
pub(crate) struct Input {
    /// How the stream ends.
    pub(crate) end: InputEnd,
    /// Raised once a read asked for more than the data holds.
    pub(crate) past_end: Rc<Cell<bool>>,
}

/// Why a parse stopped early.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Halt {
    /// `WriteOutContentHandler`'s limit: Oak keeps what was written.
    WriteLimit,
    /// The parse ends as [`ExtractionError`] says.
    Error(ExtractionError),
}

impl Halt {
    /// The image's parse throws.
    pub(crate) fn failed(reason: impl Into<String>) -> Self {
        Self::Error(ExtractionError::failed(reason))
    }

    /// A parse whose outcome depends on `cause`.
    pub(crate) fn undecidable(cause: super::Undecidable, reason: impl Into<String>) -> Self {
        Self::Error(ExtractionError::undecidable(cause, reason))
    }

    /// Whether the parse ends in a decided refusal
    /// ([`ExtractionError::Undecidable`]), which no Java `catch` the port
    /// models may swallow or replace: it reaches the caller as it is.
    pub(crate) const fn is_refusal(&self) -> bool {
        matches!(self, Self::Error(ExtractionError::Undecidable { .. }))
    }
}

/// What a step of a parse returns.
pub(crate) type Step<T = ()> = Result<T, Halt>;

/// Elements `XHTMLContentHandler` drops (`AUTO`): it writes them itself.
/// `html` and `body` are not among them, so a nested handler's pass, and
/// end the head as any body element does.
const AUTO: &[&str] = &["head", "frameset"];
/// Head elements (`HEAD`), which open the head instead of ending it.
const HEAD: &[&str] = &["title", "link", "base", "meta", "script"];
/// Elements preceded by a tab (`INDENT`).
const INDENT: &[&str] = &["li", "dd", "dt", "td", "th", "frame"];
/// Elements followed by a newline (`ENDLINE`).
const ENDLINE: &[&str] = &[
    "p",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "div",
    "ul",
    "ol",
    "dl",
    "pre",
    "hr",
    "blockquote",
    "address",
    "fieldset",
    "table",
    "form",
    "noscript",
    "li",
    "dt",
    "dd",
    "noframes",
    "br",
    "tr",
    "select",
    "option",
    "link",
    "script",
];
/// `SecureContentHandler`'s defaults.
const MAXIMUM_DEPTH: usize = 100;
const OUTPUT_THRESHOLD: u64 = 1_000_000;
const MAXIMUM_RATIO: u64 = 100;
const MAXIMUM_PACKAGE_ENTRY_DEPTH: usize = 10;
/// Maximum number of body events buffered in one [`Recording`].
const MAX_RECORDED_EVENTS: usize = 2_000_000;

/// An event an embedded parse's `XHTMLContentHandler` sends on from
/// inside its body, as `EmbeddedContentHandler(BodyContentHandler(..))`
/// passes it to the container's handler: after the embedded
/// `SafeContentHandler` and `SecureContentHandler`, before any
/// `WriteOutContentHandler` (the embedded chain has none).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BodyEvent {
    /// `startElement`: the element and its `class` attribute.
    Start(String, Option<String>),
    /// `endElement`.
    End(String),
    /// `characters`.
    Characters(Vec<u16>),
    /// `ignorableWhitespace`: the tabs and newlines `XHTMLContentHandler`
    /// adds.
    Whitespace(Vec<u16>),
}

/// The state of a [`Document::recording_for`].
#[derive(Debug, Default)]
struct Recording {
    /// The body events recorded so far.
    events: Vec<BodyEvent>,
    /// Where the parser's reads stood at each event: bytes read, and
    /// whether a read had asked past the data.
    read_at: Vec<(u64, bool)>,
    /// Whether the body has started: the head's events never pass
    /// `BodyContentHandler`.
    in_body: bool,
    /// Whether the characters being passed are ignorable whitespace.
    passing_whitespace: bool,
    /// Remaining UTF-16 character headroom from the parent document's
    /// `write_limit`, if any.
    char_limit: Option<usize>,
    /// UTF-16 characters recorded in `events` so far (only while `in_body`).
    recorded_chars: usize,
    /// Whether `char_limit` has been exceeded so later calls halt without
    /// growing `events`.
    limit_reached: bool,
}

/// One parse's output: the handler chain and the metadata it reads.
pub(crate) struct Document<'m> {
    /// The parse's `Metadata`.
    pub(crate) metadata: &'m mut Metadata,
    text: Vec<u16>,
    write_limit: Option<usize>,
    head_started: bool,
    head_ended: bool,
    depth: usize,
    package_entry_depths: Vec<usize>,
    passed_characters: u64,
    /// The input bytes the parser has read so far, which
    /// `SecureContentHandler` weighs the output against.
    pub(crate) bytes_read: u64,
    /// For an embedded parse ([`Document::recording_for`]), what it records
    /// instead of writing.
    recording: Option<Recording>,
    /// Current recursive embedded-document dispatch depth.
    pub(crate) embedded_depth: usize,
    /// The stream the parser reads.
    pub(crate) input: Input,
}

impl<'m> Document<'m> {
    /// An empty output.
    pub(crate) fn new(metadata: &'m mut Metadata, write_limit: Option<usize>) -> Self {
        Self {
            metadata,
            text: Vec::new(),
            write_limit,
            head_started: false,
            head_ended: false,
            depth: 0,
            package_entry_depths: Vec::new(),
            passed_characters: 0,
            bytes_read: 0,
            recording: None,
            embedded_depth: 0,
            input: Input::default(),
        }
    }

    /// Test-only un-bounded [`Self::recording_for`].
    #[cfg(test)]
    pub(crate) fn recording(metadata: &'m mut Metadata) -> Self {
        Self::recording_with_limit(metadata, None)
    }

    /// The output of an embedded parse, whose handler is
    /// `EmbeddedContentHandler(BodyContentHandler(container's handler))`:
    /// its `XHTMLContentHandler`, `SafeContentHandler` and
    /// `SecureContentHandler` (with its own depth and character counts) run
    /// as for any parse, bounded by `parent`'s remaining `write_limit`
    /// headroom so an embedded parse cannot record unbounded text or events
    /// past what the container will accept; the events from inside the body
    /// are recorded for [`Document::replay`] on the container's document
    /// instead of written; `startDocument`, `endDocument` and everything in
    /// the head are dropped.
    pub(crate) fn recording_for(metadata: &'m mut Metadata, parent: &Document<'_>) -> Self {
        Self::recording_with_limit(metadata, parent.remaining_write_limit())
    }

    fn recording_with_limit(metadata: &'m mut Metadata, char_limit: Option<usize>) -> Self {
        let mut document = Self::new(metadata, None);
        document.recording = Some(Recording {
            char_limit,
            ..Recording::default()
        });
        document
    }

    /// Remaining UTF-16 character headroom under `write_limit`, if any.
    fn remaining_write_limit(&self) -> Option<usize> {
        match &self.recording {
            Some(recording) => recording
                .char_limit
                .map(|limit| limit.saturating_sub(recording.recorded_chars)),
            None => self
                .write_limit
                .map(|limit| limit.saturating_sub(self.text.len())),
        }
    }

    /// The body events a [`Document::recording_for`] has recorded so far.
    pub(crate) fn take_body_events(&mut self) -> Vec<BodyEvent> {
        self.recording
            .as_mut()
            .map(|recording| std::mem::take(&mut recording.events))
            .unwrap_or_default()
    }

    /// The body events a [`Document::recording_for`] has recorded so far, each
    /// with where the parser's reads stood when it came: the bytes read
    /// and whether a read had asked past the data.
    pub(crate) fn take_body_events_read_at(&mut self) -> (Vec<BodyEvent>, Vec<(u64, bool)>) {
        self.recording
            .as_mut()
            .map_or_else(Default::default, |recording| {
                (
                    std::mem::take(&mut recording.events),
                    std::mem::take(&mut recording.read_at),
                )
            })
    }

    /// [`Document::replay`] where `SecureContentHandler` weighs each event
    /// against the position `position` gives for where the embedded
    /// parser's reads stood (`read_at`, as
    /// [`Document::take_body_events_read_at`] gives it).
    pub(crate) fn replay_read_at(
        &mut self,
        events: &[BodyEvent],
        read_at: &[(u64, bool)],
        position: &dyn Fn(u64, bool) -> u64,
    ) -> Step {
        for (event, &(consumed, past_end)) in events.iter().zip(read_at) {
            self.bytes_read = position(consumed, past_end);
            self.replay(std::slice::from_ref(event))?;
        }
        Ok(())
    }

    /// Sends an embedded parse's body events to this document's handler
    /// chain, as the embedded chain's last handler calls it: each element
    /// goes through `XHTMLContentHandler` again (so block elements get a
    /// second newline and indented ones a second tab), and everything
    /// through this parse's `SecureContentHandler` and write limit.
    pub(crate) fn replay(&mut self, events: &[BodyEvent]) -> Step {
        for event in events {
            match event {
                BodyEvent::Start(name, class) => self.start_with_class(name, class.as_deref())?,
                BodyEvent::End(name) => self.end(name)?,
                BodyEvent::Characters(units) => self.characters(units)?,
                BodyEvent::Whitespace(units) => self.ignorable_whitespace(units)?,
            }
        }
        Ok(())
    }

    /// Records `event` when recording and inside the body.
    fn record(&mut self, event: BodyEvent) -> Step {
        let read_at = (self.bytes_read, self.input.past_end.get());
        if let Some(recording) = self.recording.as_mut()
            && recording.in_body
        {
            if recording.limit_reached {
                return Err(Halt::WriteLimit);
            }
            if recording.events.len() >= MAX_RECORDED_EVENTS {
                return Err(Halt::undecidable(
                    super::Undecidable::Heap,
                    "embedded document body events exceed froe's recording limit",
                ));
            }
            recording.events.push(event);
            recording.read_at.push(read_at);
        }
        Ok(())
    }

    /// What Oak indexes once the parser returned `outcome`, as the Java
    /// `String` (see [`Self::finish_units`]).
    pub(crate) fn finish(self, outcome: Step) -> Result<super::JavaString, ExtractionError> {
        self.finish_units(outcome)
            .map(super::JavaString::from_units)
    }

    /// What Oak indexes once the parser returned `outcome`: the Java
    /// `String`'s UTF-16 units, which hold a lone high surrogate where the
    /// write limit split a pair.
    pub(crate) fn finish_units(self, outcome: Step) -> Result<Vec<u16>, ExtractionError> {
        match outcome {
            Ok(()) | Err(Halt::WriteLimit) => Ok(self.text),
            Err(Halt::Error(error)) => Err(error),
        }
    }

    /// `characters` of a Java `String`.
    pub(crate) fn characters_str(&mut self, text: &str) -> Step {
        let units: Vec<u16> = text.encode_utf16().collect();
        self.characters(&units)
    }

    /// `startElement` of an element with no attributes that matter.
    pub(crate) fn start(&mut self, name: &str) -> Step {
        self.start_with_class(name, None)
    }

    /// `startElement`, with the element's `class` attribute.
    pub(crate) fn start_with_class(&mut self, name: &str, class: Option<&str>) -> Step {
        if name == "frameset" {
            // `lazyEndHead(true)`: a `frameset` element instead of `body`.
            return self.lazy_end_head();
        }
        if AUTO.contains(&name) {
            return Ok(());
        }
        if HEAD.contains(&name) {
            self.lazy_start_head()?;
        } else {
            self.lazy_end_head()?;
        }
        if INDENT.contains(&name) {
            self.ignorable_whitespace(&[u16::from(b'\t')])?;
        }
        self.enter(name == "div" && class == Some("package-entry"))?;
        self.record(BodyEvent::Start(name.to_owned(), class.map(str::to_owned)))?;
        Ok(())
    }

    /// `endElement`.
    pub(crate) fn end(&mut self, name: &str) -> Step {
        if AUTO.contains(&name) {
            return Ok(());
        }
        self.leave();
        self.record(BodyEvent::End(name.to_owned()))?;
        if ENDLINE.contains(&name) {
            self.newline()?;
        }
        Ok(())
    }

    /// `characters`: one SAX call's worth of UTF-16 units.
    pub(crate) fn characters(&mut self, units: &[u16]) -> Step {
        self.lazy_end_head()?;
        self.filtered(units)
    }

    /// `characters` to the handler below `XHTMLContentHandler` — what
    /// `TextContentHandler` (`XMLParser`), `BinaryElementsDataHandler`
    /// (`FictionBookParser`) and `DIFContentHandler` write to: no
    /// `SafeContentHandler` filter and no head, but `SecureContentHandler`
    /// and the write limit as for any text.
    pub(crate) fn characters_raw(&mut self, units: &[u16]) -> Step {
        self.pass(units)
    }

    /// `ignorableWhitespace` to the handler below `XHTMLContentHandler`
    /// (see [`Document::characters_raw`]).
    pub(crate) fn ignorable_whitespace_raw(&mut self, units: &[u16]) -> Step {
        self.set_passing_whitespace(true);
        let step = self.pass(units);
        self.set_passing_whitespace(false);
        step
    }

    /// `startElement` to the handler below `XHTMLContentHandler`: only
    /// `SecureContentHandler` sees it.
    pub(crate) fn start_raw(&mut self, name: &str, class: Option<&str>) -> Step {
        self.enter(name == "div" && class == Some("package-entry"))?;
        self.record(BodyEvent::Start(name.to_owned(), class.map(str::to_owned)))?;
        Ok(())
    }

    /// `endElement` to the handler below `XHTMLContentHandler`.
    pub(crate) fn end_raw(&mut self, name: &str) {
        self.leave();
        let _ = self.record(BodyEvent::End(name.to_owned()));
    }

    /// [`Document::replay`] into the handler below `XHTMLContentHandler`:
    /// the events reach `SecureContentHandler` and the write limit as they
    /// are, with no formatting and no filter.
    pub(crate) fn replay_raw(&mut self, events: &[BodyEvent]) -> Step {
        for event in events {
            match event {
                BodyEvent::Start(name, class) => self.start_raw(name, class.as_deref())?,
                BodyEvent::End(name) => self.end_raw(name),
                BodyEvent::Characters(units) => self.characters_raw(units)?,
                BodyEvent::Whitespace(units) => self.ignorable_whitespace_raw(units)?,
            }
        }
        Ok(())
    }

    /// `endDocument`: ends the head if nothing did.
    pub(crate) fn end_document(&mut self) -> Step {
        self.lazy_end_head()
    }

    /// `XHTMLContentHandler.newline`.
    pub(crate) fn newline(&mut self) -> Step {
        self.ignorable_whitespace(&[u16::from(b'\n')])
    }

    /// `XHTMLContentHandler.ignorableWhitespace`, which it inherits from
    /// `SafeContentHandler`: filtered, and no lazy head.
    pub(crate) fn ignorable_whitespace(&mut self, units: &[u16]) -> Step {
        self.set_passing_whitespace(true);
        let step = self.filtered(units);
        self.set_passing_whitespace(false);
        step
    }

    /// Notes, when recording, whether ignorable whitespace is being
    /// passed.
    fn set_passing_whitespace(&mut self, whitespace: bool) {
        if let Some(recording) = self.recording.as_mut() {
            recording.passing_whitespace = whitespace;
        }
    }

    fn lazy_start_head(&mut self) -> Step {
        if !self.head_started {
            self.head_started = true;
            self.enter(false)?;
            self.newline()?;
            self.enter(false)?;
            self.newline()?;
        }
        Ok(())
    }

    /// Writes the head: a `meta` per metadata value, then the title.
    fn lazy_end_head(&mut self) -> Step {
        self.lazy_start_head()?;
        if self.head_ended {
            return Ok(());
        }
        self.head_ended = true;
        for _ in 0..self.metadata.head_value_count() {
            self.enter(false)?;
            self.leave();
            self.newline()?;
        }
        self.enter(false)?;
        let title: Vec<u16> = self
            .metadata
            .get(TITLE.name)
            .map(|title| title.encode_utf16().collect())
            .unwrap_or_default();
        self.filtered(&title)?;
        self.leave();
        self.newline()?;
        self.leave();
        self.newline()?;
        self.enter(false)?;
        if let Some(recording) = self.recording.as_mut() {
            recording.in_body = true;
        }
        Ok(())
    }

    /// `SecureContentHandler.startElement`.
    fn enter(&mut self, package_entry: bool) -> Step {
        self.depth += 1;
        if self.depth >= MAXIMUM_DEPTH {
            return Err(Halt::failed(format!(
                "Suspected zip bomb: {} levels of XML element nesting",
                self.depth
            )));
        }
        if package_entry {
            self.package_entry_depths.push(self.depth);
            if self.package_entry_depths.len() >= MAXIMUM_PACKAGE_ENTRY_DEPTH {
                return Err(Halt::failed("Suspected zip bomb: package entry nesting"));
            }
        }
        Ok(())
    }

    /// `SecureContentHandler.endElement`.
    fn leave(&mut self) {
        if self.package_entry_depths.last() == Some(&self.depth) {
            self.package_entry_depths.pop();
        }
        self.depth = self.depth.saturating_sub(1);
    }

    /// `SafeContentHandler.filter`: valid runs pass as they are, each
    /// invalid code point as one U+FFFD.
    fn filtered(&mut self, units: &[u16]) -> Step {
        let mut run_start = 0;
        let mut index = 0;
        while index < units.len() {
            let (code_point, width) = code_point_at(units, index);
            if is_invalid(code_point) {
                if index > run_start {
                    self.pass(&units[run_start..index])?;
                }
                self.pass(&[0xFFFD])?;
                run_start = index + width;
            }
            index += width;
        }
        self.pass(&units[run_start..])
    }

    /// `SecureContentHandler.advance`, then `WriteOutContentHandler`.
    fn pass(&mut self, units: &[u16]) -> Step {
        self.passed_characters += units.len() as u64;
        if self.passed_characters > OUTPUT_THRESHOLD
            && self.passed_characters > self.bytes_read.saturating_mul(MAXIMUM_RATIO)
        {
            return Err(Halt::failed("Zip bomb detected!"));
        }
        if self.recording.is_some() {
            return self.pass_recording(units);
        }
        match self.write_limit {
            Some(limit) if self.text.len() + units.len() > limit => {
                let room = limit - self.text.len();
                self.text.extend_from_slice(&units[..room]);
                Err(Halt::WriteLimit)
            }
            _ => {
                self.text.extend_from_slice(units);
                Ok(())
            }
        }
    }

    /// Records `units` up to the parent's remaining `write_limit` headroom
    /// (plus one unit so replay still hits `Halt::WriteLimit` with exact
    /// parity) and caps total buffered events.
    fn pass_recording(&mut self, units: &[u16]) -> Step {
        let Some(recording) = self.recording.as_ref() else {
            return Ok(());
        };
        if !recording.in_body {
            return Ok(());
        }
        if recording.limit_reached {
            return Err(Halt::WriteLimit);
        }
        let passing_whitespace = recording.passing_whitespace;
        let (kept, hit_limit) = match recording.char_limit {
            Some(limit) if recording.recorded_chars.saturating_add(units.len()) > limit => {
                let room = limit.saturating_sub(recording.recorded_chars);
                let take = room.saturating_add(1).min(units.len());
                (&units[..take], true)
            }
            _ => (units, false),
        };
        let kept_len = kept.len();
        let event = if passing_whitespace {
            BodyEvent::Whitespace(kept.to_vec())
        } else {
            BodyEvent::Characters(kept.to_vec())
        };
        self.record(event)?;
        if let Some(recording) = self.recording.as_mut() {
            recording.recorded_chars = recording.recorded_chars.saturating_add(kept_len);
            if hit_limit {
                recording.limit_reached = true;
            }
        }
        if hit_limit {
            return Err(Halt::WriteLimit);
        }
        Ok(())
    }
}

/// `Character.codePointAt(char[], int, int)`: a pair only within the call.
fn code_point_at(units: &[u16], index: usize) -> (u32, usize) {
    let high = units[index];
    if (0xD800..0xDC00).contains(&high)
        && let Some(&low) = units.get(index + 1)
        && (0xDC00..0xE000).contains(&low)
    {
        let code_point = 0x10000 + ((u32::from(high) - 0xD800) << 10) + (u32::from(low) - 0xDC00);
        return (code_point, 2);
    }
    (u32::from(high), 1)
}

/// `XHTMLContentHandler.isInvalid`.
fn is_invalid(code_point: u32) -> bool {
    match code_point {
        0..0x20 => !matches!(code_point, 0x09 | 0x0A | 0x0D),
        0x7F..=0x9F | 0xD800..=0xDFFF | 0xFFFE..=0xFFFF => true,
        _ => code_point > 0x10_FFFF,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `text` as UTF-16 units.
    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    /// An embedded paragraph and list item, as a recording records them.
    fn embedded_events() -> Vec<BodyEvent> {
        let mut metadata = Metadata::new();
        metadata.set_name(TITLE.name, "dropped with the head");
        let mut inner = Document::recording(&mut metadata);
        inner.start("p").unwrap();
        inner.characters(&units("a\u{1}b")).unwrap();
        inner.end("p").unwrap();
        inner.start("li").unwrap();
        inner.end("li").unwrap();
        inner.end_document().unwrap();
        let events = inner.take_body_events();
        assert_eq!(inner.take_body_events(), Vec::new());
        events
    }

    /// A recording keeps the body events after the embedded handlers, not the head.
    #[test]
    fn recording_keeps_only_the_body() {
        assert_eq!(
            embedded_events(),
            vec![
                BodyEvent::Start("p".into(), None),
                BodyEvent::Characters(units("a")),
                BodyEvent::Characters(vec![0xFFFD]),
                BodyEvent::Characters(units("b")),
                BodyEvent::End("p".into()),
                BodyEvent::Whitespace(units("\n")),
                BodyEvent::Whitespace(units("\t")),
                BodyEvent::Start("li".into(), None),
                BodyEvent::End("li".into()),
                BodyEvent::Whitespace(units("\n")),
            ]
        );
    }

    /// Replayed events are formatted again by the container's handler.
    #[test]
    fn replay_formats_again() {
        let events = embedded_events();
        let mut metadata = Metadata::new();
        let mut outer = Document::new(&mut metadata, None);
        outer.start("p").unwrap();
        outer.replay(&events).unwrap();
        outer.end("p").unwrap();
        let text = outer.finish(Ok(())).unwrap();
        assert_eq!(text, "\n\n\n\na\u{FFFD}b\n\n\t\t\n\n\n");
    }

    /// The container's write limit stops a replay.
    #[test]
    fn replay_meets_the_containers_write_limit() {
        let events = embedded_events();
        let mut metadata = Metadata::new();
        let mut outer = Document::new(&mut metadata, Some(6));
        assert_eq!(outer.replay(&events), Err(Halt::WriteLimit));
        let text = outer.finish(Err(Halt::WriteLimit)).unwrap();
        assert_eq!(text, "\n\n\n\na\u{FFFD}");
    }

    /// Raw characters skip the filter but not the write limit, and a raw
    /// replay adds no formatting.
    #[test]
    fn raw_characters_are_unfiltered_and_limited() {
        let mut metadata = Metadata::new();
        let mut outer = Document::new(&mut metadata, Some(3));
        outer.characters_raw(&units("a\u{85}")).unwrap();
        assert_eq!(
            outer.replay_raw(&[
                BodyEvent::Start("p".into(), None),
                BodyEvent::Characters(units("\u{1}b")),
            ]),
            Err(Halt::WriteLimit)
        );
        let text = outer.finish(Err(Halt::WriteLimit)).unwrap();
        assert_eq!(text, "a\u{85}\u{1}");
    }

    /// A recording's `SecureContentHandler` counts its own depth.
    #[test]
    fn recording_has_its_own_nesting_limit() {
        let mut metadata = Metadata::new();
        let mut inner = Document::recording(&mut metadata);
        let mut outcome = Ok(());
        for _ in 0..MAXIMUM_DEPTH {
            outcome = inner.start("div");
            if outcome.is_err() {
                break;
            }
        }
        assert!(matches!(outcome, Err(Halt::Error(_))));
    }

    /// `Document::recording_for` caps recorded characters and `Recording::events`
    /// under a small `write_limit` while preserving exact replay parity.
    #[test]
    fn recording_for_bounds_events_under_write_limit() {
        let mut outer_meta = Metadata::new();
        let mut outer = Document::new(&mut outer_meta, Some(10));
        outer.start("p").unwrap();
        outer.characters(&units("ab")).unwrap();

        let mut inner_meta = Metadata::new();
        let mut inner = Document::recording_for(&mut inner_meta, &outer);
        inner.start("p").unwrap();
        let huge = vec![u16::from(b'x'); 100_000];
        let step = inner.characters(&huge);
        assert_eq!(step, Err(Halt::WriteLimit));
        // Subsequent calls after `limit_reached` also halt without growing `events`.
        assert_eq!(inner.start("span"), Err(Halt::WriteLimit));
        assert_eq!(inner.characters(&units("tail")), Err(Halt::WriteLimit));

        let rec = inner.recording.as_ref().unwrap();
        assert_eq!(rec.events.len(), 2);
        assert!(rec.recorded_chars <= 5);

        let events = inner.take_body_events();
        assert_eq!(outer.replay(&events), Err(Halt::WriteLimit));
        assert_eq!(
            outer.finish(Err(Halt::WriteLimit)).unwrap(),
            "\n\n\n\nabxxxx"
        );
    }

    /// `Recording::events` is capped at `MAX_RECORDED_EVENTS` even without a `write_limit`.
    #[test]
    fn recording_caps_events_at_max_recorded_events() {
        let mut metadata = Metadata::new();
        let mut inner = Document::recording(&mut metadata);
        inner.start("div").unwrap();
        let mut outcome = Ok(());
        for _ in 0..=MAX_RECORDED_EVENTS {
            outcome = inner.start("span");
            if outcome.is_err() {
                break;
            }
            outcome = inner.end("span");
            if outcome.is_err() {
                break;
            }
        }
        assert!(matches!(
            outcome,
            Err(Halt::Error(ExtractionError::Undecidable {
                cause: super::super::Undecidable::Heap,
                ..
            }))
        ));
        assert_eq!(
            inner.recording.as_ref().unwrap().events.len(),
            MAX_RECORDED_EVENTS
        );
    }
}
