//! Xerces' entity buffer and the reads it hands its reader.
//!
//! `XMLEntityScanner.load(offset, ...)` keeps `offset` characters at the
//! start of the entity's `char[8192]` buffer and asks the reader for
//! `ch.length - offset` more (28 until the declaration is read). How many
//! bytes a read takes follows from that: `UTF8Reader` and `ASCIIReader`
//! read that many bytes, `UTF16Reader` and `UCSReader` two or four a
//! character, all capped at their 8192-byte buffer. Those reads decide
//! where a reader's error surfaces (an eager one fails the read meeting
//! it, losing its characters; a lazy one the read after the last good
//! character), what a UCS-2 stream's odd last byte pairs with, and the
//! characters each scan method carries over when it reaches the buffer's
//! end. [`Model`] keeps the buffer's `count` and how many of the entity's
//! characters it has loaded, and replays each read on the decoded units:
//! the scanner calls [`Model::load`] with the carried count at the moments
//! Xerces does (`super::loads`).

use super::decode::{self, ByteOrder, CUT_DEPENDENT, Decoded, ReadPlan, Reader};
use super::jdk_reader::JdkReader;
use crate::java_charset::Charset;

/// `Entity.ScannedEntity.DEFAULT_BUFFER_SIZE`, the character buffer, and
/// the byte buffer every Xerces reader is given.
const BUFFER: usize = 8192;
/// `Entity.ScannedEntity.DEFAULT_XMLDECL_BUFFER_SIZE`: the longest read
/// until the declaration is read, and the stream's first read.
const DECLARATION_CHUNK: usize = 28;
/// An internal entity's character buffer (`fInternalBufferSize`), probed:
/// its replacement text is read through it in loads of at most
/// [`INTERNAL_LOAD`] characters, the reads of an entity that may not read
/// chunks (probe `reduced`, `c4/total/chunk/*`: the first check in a second
/// entity counts 64 characters).
const INTERNAL_BUFFER: usize = 1024;
/// The most one load of an internal entity reads.
const INTERNAL_LOAD: usize = 64;

/// The reader, as far as reads go.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Utf8,
    Utf16,
    Ucs2(ByteOrder),
    Ucs4,
    Ascii,
    /// The JDK's `InputStreamReader`.
    Java(Charset),
    /// An internal entity's replacement text, read from a `StringReader`.
    Text,
}

/// What a load gives.
pub(super) enum Loaded {
    /// More characters.
    More,
    /// The end of the entity.
    End,
    /// The reader's exception.
    Failed(String),
    /// What the named cause decides.
    Undecidable(crate::tika::Undecidable, String),
    /// A read past the bytes the image's data carries.
    Truncated,
    /// A cut-dependent JDK decoder whose reads gave other characters than
    /// the run decoded it with: all of them, for the parse to run again.
    Diverged {
        /// The reader's occurrence among the cut-dependent readers the run
        /// opened (`super::decode::open_occurrence`).
        occurrence: usize,
        /// The bytes its reader reads.
        bytes: Vec<u8>,
        /// The characters the reads give.
        units: Vec<u16>,
    },
}

/// `XMLEntityManager.RewindableInputStream` over the entity's bytes.
pub(super) struct Stream {
    length: usize,
    cursor: usize,
    /// The bytes the encoding sniffing buffered, returned first.
    buffered: usize,
    /// `xmlDeclChunkRead`.
    declaration_chunk_read: bool,
    /// The offset from which `mayReadChunks` holds.
    chunks_from: usize,
}

impl Stream {
    fn chunks(&self) -> bool {
        self.cursor >= self.chunks_from
    }

    /// The offset of the next byte read.
    pub(super) fn cursor(&self) -> usize {
        self.cursor
    }

    /// `available()`: the sniffed bytes left, then nothing until chunks
    /// may be read, then what the `ByteArrayInputStream` holds.
    pub(super) fn available(&self) -> usize {
        if self.buffered > 0 {
            self.buffered
        } else if self.chunks() {
            self.length.saturating_sub(self.cursor)
        } else {
            0
        }
    }

    /// `read(b, 0, wanted)`: how many bytes, 0 at the end.
    pub(super) fn read(&mut self, wanted: usize) -> usize {
        let got = if self.buffered > 0 {
            wanted.min(self.buffered)
        } else if self.cursor >= self.length {
            0
        } else if self.chunks() || !self.declaration_chunk_read {
            let wanted = if self.declaration_chunk_read {
                wanted
            } else {
                self.declaration_chunk_read = true;
                DECLARATION_CHUNK
            };
            wanted.min(self.length - self.cursor)
        } else {
            1
        };
        self.buffered -= got.min(self.buffered);
        self.cursor += got;
        got
    }

    /// `read()`: the offset of the byte read.
    fn read_byte(&mut self) -> Option<usize> {
        if self.cursor >= self.length {
            return None;
        }
        self.buffered = self.buffered.saturating_sub(1);
        self.cursor += 1;
        Some(self.cursor - 1)
    }
}

/// What `UTF8Reader` keeps from one read for the next (`fOffset`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stash {
    None,
    /// A malformed sequence, which the next read throws on.
    Failure,
    /// A four-byte sequence the buffer had no room for.
    Pair,
}

/// One reader over the entity's bytes from a unit on.
struct Reads {
    kind: Kind,
    /// The entity's unit index of this reader's first unit.
    base: usize,
    /// The offset of each unit's sequence, then the offset after the last.
    starts: Vec<usize>,
    units: usize,
    /// The reader's first error: offset, eagerness, message.
    error: Option<(usize, bool, String)>,
    /// Whether the bytes stop where the image's data stops.
    truncated: bool,
    stream: Stream,
    /// The units handed out.
    next: usize,
    stash: Stash,
    tail: Option<u16>,
    /// A JDK reader, its bytes, the characters the run decoded it with and,
    /// for a cut-dependent one, its occurrence.
    java: Option<JavaState>,
    /// A UCS-2 reader's byte buffer as far as this parse filled it.
    pairing: Option<Pairing>,
}

/// A UCS-2 reader's view of its byte buffer (spec-jdk-xml §4): the buffer
/// comes from the thread's pool uncleared, so past what this parse's reads
/// stored in it, it holds an earlier parse's bytes.
struct Pairing {
    /// The entity's bytes.
    bytes: Vec<u8>,
    /// The buffer's first bytes, as this parse's reads left them: the
    /// longest read decides how many are known.
    stored: Vec<u8>,
}

impl Pairing {
    /// A read stored the bytes from `from` on, `length` of them, at the
    /// buffer's start.
    fn store(&mut self, from: usize, length: usize) {
        let read = &self.bytes[from..from + length];
        if self.stored.len() < length {
            self.stored.resize(length, 0);
        }
        self.stored[..length].copy_from_slice(read);
    }

    /// The byte at `index` this parse stored there, if any.
    fn stored_at(&self, index: usize) -> Option<u8> {
        self.stored.get(index).copied()
    }
}

/// A JDK reader, its bytes, the characters the run decoded it with and,
/// for a cut-dependent one, its occurrence.
type JavaState = (JdkReader, Vec<u8>, Vec<u16>, Option<usize>);

/// The entity's buffer and its reader.
pub(super) struct Model {
    /// `fCurrentEntity.count`: the buffer's last unit is the entity's unit
    /// before [`Model::end`].
    count: usize,
    /// `ch.length`, doubled by a name filling it.
    capacity: usize,
    /// Whether a read found the end.
    ended: bool,
    /// A read's exception, raised at the next use.
    failure: Option<Loaded>,
    reads: Reads,
}

/// The reads' kind for `reader`; none for a stand-in charset's reader,
/// which has no image charset to follow.
fn kind_of(reader: &Reader) -> Option<Kind> {
    match reader {
        Reader::Utf8 => Some(Kind::Utf8),
        Reader::Utf16(_) => Some(Kind::Utf16),
        Reader::Ucs { four: false, order } => Some(Kind::Ucs2(*order)),
        Reader::Ucs { four: true, .. } => Some(Kind::Ucs4),
        Reader::Ascii => Some(Kind::Ascii),
        Reader::Java(_, charset) => charset.map(Kind::Java),
    }
}

impl Reads {
    fn new(bytes: &[u8], decoded: &Decoded, kind: Kind, stream: Stream, base: usize) -> Self {
        let truncated = stream.length == usize::MAX;
        // A UCS-2 stream's odd last byte decodes to a placeholder unit,
        // which only the last read makes (`Reads::read_ucs2`).
        let odd_tail = matches!(kind, Kind::Ucs2(_)) && bytes.len() % 2 == 1;
        let units = decoded.units.len() - usize::from(odd_tail);
        Self {
            kind,
            base,
            starts: decoded.starts.clone(),
            units,
            error: decoded
                .error
                .as_ref()
                .map(|error| (error.byte, error.eager, error.message.clone())),
            truncated,
            stream,
            next: 0,
            stash: Stash::None,
            tail: None,
            java: match kind {
                Kind::Java(charset) => Some((
                    JdkReader::new(charset),
                    bytes.to_vec(),
                    decoded.units.clone(),
                    (charset.name() == CUT_DEPENDENT).then(decode::open_occurrence),
                )),
                _ => None,
            },
            pairing: matches!(kind, Kind::Ucs2(_)).then(|| Pairing {
                bytes: bytes.to_vec(),
                stored: Vec::new(),
            }),
        }
    }

    fn failure(&self) -> Loaded {
        Loaded::Failed(
            self.error
                .as_ref()
                .map(|(_, _, message)| message.clone())
                .unwrap_or_default(),
        )
    }

    /// `read(ch, offset, length)` into a buffer of `capacity`: the units
    /// read, 0 at the end.
    fn read(&mut self, offset: usize, length: usize, capacity: usize) -> Result<usize, Loaded> {
        match self.kind {
            Kind::Utf8 => self.read_utf8(offset, length, capacity),
            Kind::Ascii => {
                let start = self.stream.cursor;
                let got = self.stream.read(length.min(BUFFER));
                if self
                    .error
                    .as_ref()
                    .is_some_and(|(byte, _, _)| (start..start + got).contains(byte))
                {
                    return Err(self.failure());
                }
                Ok(self.hand_out(got))
            }
            Kind::Utf16 => {
                let mut got = self.stream.read((length * 2).min(BUFFER));
                if got % 2 == 1 {
                    if self.stream.read_byte().is_none() {
                        return Err(self.failure());
                    }
                    got += 1;
                }
                Ok(self.hand_out(got / 2))
            }
            Kind::Ucs2(order) => self.read_ucs2(order, length),
            Kind::Ucs4 => {
                let got = self.stream.read((length * 4).min(BUFFER));
                for _ in 0..(4 - got % 4) % 4 {
                    self.stream.read_byte();
                }
                Ok(self.hand_out(got.div_ceil(4)))
            }
            Kind::Java(_) => self.read_java(length),
            Kind::Text => Ok(self.hand_out(length.min(INTERNAL_LOAD))),
        }
    }

    /// `InputStreamReader.read`: the units it gives, which must be the ones
    /// the run decoded the reader with; when a cut-dependent decoder gave
    /// others, the rest read on and all of them handed back.
    ///
    /// # Panics
    ///
    /// If a decoder other than `x-JISAutoDetect` gives other units, which
    /// cannot be: every other decoder of the image keeps its state across
    /// reads, so its reads give the whole-stream decode
    /// (`crate::java_charset`).
    fn read_java(&mut self, length: usize) -> Result<usize, Loaded> {
        let Some((reader, bytes, expected, occurrence)) = self.java.as_mut() else {
            return Ok(0);
        };
        let Some(units) = reader.read(&mut self.stream, bytes, length) else {
            return Ok(0);
        };
        let at = self.next;
        if expected.get(at..at + units.len()) != Some(&units[..]) {
            let mut all = expected[..at.min(expected.len())].to_vec();
            all.extend_from_slice(&units);
            while let Some(more) = reader.read(&mut self.stream, bytes, BUFFER) {
                all.extend(more);
            }
            return Err(Loaded::Diverged {
                occurrence: occurrence
                    .expect("only x-JISAutoDetect's decoding depends on where the reads cut"),
                bytes: bytes.clone(),
                units: all,
            });
        }
        Ok(self.hand_out(units.len()))
    }

    /// Hands out `count` units, no more than there are.
    fn hand_out(&mut self, count: usize) -> usize {
        // A UCS-2 stream's odd last byte gives one more once paired.
        let there = self.units + usize::from(self.tail.is_some());
        let count = count.min(there.saturating_sub(self.next));
        self.next += count;
        count
    }

    /// `UCSReader.read` for UCS-2: two bytes a character. An odd count
    /// takes one more byte; at the stream's end there is none, and the last
    /// character pairs the odd byte with the one the buffer holds after it:
    /// one an earlier read of this parse stored, else an earlier parse's
    /// (refused, spec-jdk-xml §4).
    fn read_ucs2(&mut self, order: ByteOrder, length: usize) -> Result<usize, Loaded> {
        let from = self.stream.cursor;
        let mut got = self.stream.read((length * 2).min(BUFFER));
        if got == 0 {
            return Ok(0);
        }
        let Some(pairing) = self.pairing.as_mut() else {
            return Ok(self.hand_out(got / 2));
        };
        pairing.store(from, got);
        if got % 2 == 1 {
            if let Some(at) = self.stream.read_byte() {
                pairing.store(from, at + 1 - from);
            } else {
                let Some(after) = pairing.stored_at(got) else {
                    let cause = crate::tika::Undecidable::JvmHistory;
                    return Err(Loaded::Undecidable(
                        cause,
                        format!(
                            "{}: a UCS-2 grammar of odd length whose last byte pairs with a \
                             byte an earlier parse on the thread left in the pooled reader \
                             buffer",
                            cause.describe()
                        ),
                    ));
                };
                let last = pairing.stored[got - 1];
                self.tail = Some(match order {
                    ByteOrder::Big => u16::from_be_bytes([last, after]),
                    ByteOrder::Little => u16::from_le_bytes([last, after]),
                });
            }
            got += 1;
        }
        Ok(self.hand_out(got / 2))
    }

    /// `UTF8Reader.read`: the sequences starting in the bytes read, the
    /// last completed from the stream; a four-byte one with no room left
    /// kept for the next read, as is a malformed one after good characters.
    fn read_utf8(
        &mut self,
        offset: usize,
        length: usize,
        capacity: usize,
    ) -> Result<usize, Loaded> {
        match self.stash {
            Stash::Failure => return Err(self.failure()),
            Stash::Pair => {
                self.stash = Stash::None;
                self.next += 2;
                return Ok(2);
            }
            Stash::None => {}
        }
        let got = self.stream.read(length.min(BUFFER));
        if got == 0 {
            return Ok(0);
        }
        let limit = self.stream.cursor;
        let mut out = offset;
        while self.next < self.units && self.starts[self.next] < limit {
            let start = self.starts[self.next];
            let width = if self.starts.get(self.next + 1) == Some(&start) {
                2
            } else {
                1
            };
            if width == 2 && out + 1 >= capacity {
                self.stream.cursor = self.stream.cursor.max(self.starts[self.next + 2]);
                self.stash = Stash::Pair;
                return Ok(out - offset);
            }
            out += width;
            self.next += width;
            self.stream.cursor = self.stream.cursor.max(self.starts[self.next]);
        }
        if self.next == self.units
            && let Some((byte, eager, _)) = &self.error
            && *byte < limit
        {
            if out > offset && (!*eager || out + 1 >= capacity) {
                self.stash = Stash::Failure;
                return Ok(out - offset);
            }
            return Err(self.failure());
        }
        if self.truncated && limit > self.starts[self.units] {
            return Err(Loaded::Truncated);
        }
        Ok(out - offset)
    }
}

impl Model {
    /// The model of an entity read with `reader` from its first byte, as
    /// `plan` says, its declaration (if any) ending at `declaration_end`;
    /// none for a stand-in charset's reader. A `truncated` entity's bytes stop where
    /// the image's data does: a read past them is refused.
    pub(super) fn new(
        bytes: &[u8],
        decoded: &Decoded,
        reader: &Reader,
        plan: ReadPlan,
        declaration_end: Option<usize>,
        truncated: bool,
    ) -> Option<Self> {
        let kind = kind_of(reader)?;
        let chunks_from = if plan.chunked && matches!(kind, Kind::Java(_)) {
            0
        } else if plan.opening {
            let first = plan.buffered + DECLARATION_CHUNK;
            declaration_end.map_or(first, |end| end.max(first))
        } else {
            0
        };
        let stream = Stream {
            length: if truncated { usize::MAX } else { bytes.len() },
            cursor: 0,
            buffered: plan.buffered,
            declaration_chunk_read: !plan.opening,
            chunks_from,
        };
        Some(Self {
            count: 0,
            capacity: BUFFER,
            ended: false,
            failure: None,
            reads: Reads::new(bytes, decoded, kind, stream, 0),
        })
    }

    /// The model of an internal entity's `units` replacement characters.
    pub(super) fn internal(units: usize) -> Self {
        let stream = Stream {
            length: 0,
            cursor: 0,
            buffered: 0,
            declaration_chunk_read: true,
            chunks_from: 0,
        };
        Self {
            count: 0,
            capacity: INTERNAL_BUFFER,
            ended: false,
            failure: None,
            reads: Reads {
                kind: Kind::Text,
                base: 0,
                starts: Vec::new(),
                units,
                error: None,
                truncated: false,
                stream,
                next: 0,
                stash: Stash::None,
                tail: None,
                java: None,
                pairing: None,
            },
        }
    }

    /// The model after `setEncoding` at unit `at`: the buffer kept, a new
    /// reader (in chunks: the declaration is read) over `bytes`, the rest.
    pub(super) fn switched(
        model: Option<&Self>,
        bytes: &[u8],
        decoded: &Decoded,
        reader: &Reader,
        at: usize,
    ) -> Option<Self> {
        let kind = kind_of(reader)?;
        let stream = Stream {
            length: bytes.len(),
            cursor: 0,
            buffered: 0,
            declaration_chunk_read: true,
            chunks_from: 0,
        };
        let (count, capacity) = model.map_or((0, BUFFER), |model| (model.count, model.capacity));
        Some(Self {
            count,
            capacity,
            ended: false,
            failure: None,
            reads: Reads::new(bytes, decoded, kind, stream, at),
        })
    }

    /// `load(offset, ...)`: `ch.length - offset` more characters asked
    /// for, 28 at most until chunks may be read.
    pub(super) fn load(&mut self, offset: usize) -> Loaded {
        if let Some(failure) = self.failure.take() {
            return failure;
        }
        if self.ended {
            self.count = offset;
            return Loaded::End;
        }
        let mut length = self.capacity - offset;
        if !self.reads.stream.chunks() {
            length = length.min(DECLARATION_CHUNK);
        }
        match self.reads.read(offset, length, self.capacity) {
            Ok(0) => {
                self.count = offset;
                self.ended = true;
                Loaded::End
            }
            Ok(count) => {
                self.count = offset + count;
                Loaded::More
            }
            Err(failure) => failure,
        }
    }

    /// Keeps a failed load's exception for the next use.
    pub(super) fn defer(&mut self, loaded: Loaded) {
        if !matches!(loaded, Loaded::More | Loaded::End) {
            self.failure = Some(loaded);
        }
    }

    /// The exception a load kept, if any.
    pub(super) fn take_failure(&mut self) -> Option<Loaded> {
        self.failure.take()
    }

    /// The entity's units loaded.
    pub(super) fn end(&self) -> usize {
        self.reads.base + self.reads.next
    }

    /// Whether a read found the end.
    pub(super) fn ended(&self) -> bool {
        self.ended
    }

    /// `fCurrentEntity.count`.
    pub(super) fn count(&self) -> usize {
        self.count
    }

    /// `ch.length`.
    pub(super) fn capacity(&self) -> usize {
        self.capacity
    }

    /// `checkBeforeLoad` with a name filling the buffer: twice the room.
    pub(super) fn grow(&mut self) {
        self.capacity *= 2;
    }

    /// `arrangeCapacity`'s copy: the units from `at` moved to the start.
    pub(super) fn shift(&mut self, at: usize) {
        self.count = self.end() - at;
    }

    /// The buffer read again from its start, `position = 0` at the
    /// entity's first unit.
    pub(super) fn rewound(&mut self) {
        self.count = self.end();
    }

    /// A UCS-2 stream's last character, which its odd last byte and the
    /// byte after it in the reader's buffer make: the entity's unit index
    /// and the unit, once the last read made it.
    pub(super) fn tail(&self) -> Option<(usize, u16)> {
        self.reads
            .tail
            .map(|unit| (self.reads.base + self.reads.units, unit))
    }
}
