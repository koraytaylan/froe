//! The image's `MidiSystem.getSequence(InputStream)` for a Standard MIDI
//! File, as Tika's `MidiParser` and the audio chain's MIDI reader see it:
//! the division type, the tracks with their events in tick order, how
//! many bytes the read took from the stream and whether a read asked past
//! its end — or why it failed.
//!
//! Written clean-room from `docs/clean-room/spec-java-sound.md` §2.1, the
//! MMA "Standard MIDI Files 1.0" description and the `javax.sound.midi`
//! Javadoc (`MidiSystem`, `Sequence`, `Track.add`, `MetaMessage`), checked
//! against black-box probes of the pinned image
//! (`tests/fixtures/clean-room/wp17-sound/SoundProbe.java`). No JDK or
//! prior-port source consulted.

#[cfg(test)]
mod tests;

/// The largest track length froe models when the track runs past the
/// input: the JVM allocates the declared length before reading it, so a
/// longer one succeeds or throws `OutOfMemoryError` as the heap allows.
const HEAP_LIMIT: usize = 64 << 20;

/// The meta type that ends a track.
const END_OF_TRACK: u8 = 0x2F;

/// How the stream's `skip` behaves when it runs out of data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Skip {
    /// Tika's `TikaInputStream`: a short skip stops at the end silently.
    Tika,
    /// `AudioParser`'s skip-fully wrapper: a short skip throws
    /// `EOFException`.
    Fully,
}

/// Why no sequence was read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SmfError {
    /// `InvalidMidiDataException`.
    Invalid,
    /// `EOFException`.
    Eof,
    /// Another throwable, which fails the parse (`Class: message`).
    Failed(String),
    /// A parse whose outcome depends on the JVM's heap.
    HeapDependent(String),
}

/// `Sequence.getDivisionType()`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Division {
    Ppq,
    Smpte24,
    Smpte25,
    Smpte30Drop,
    Smpte30,
}

/// One event's message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Message {
    /// A channel message: the status byte and its data bytes.
    Channel(Vec<u8>),
    /// A system-exclusive message: status (`0xF0` or `0xF7`) and data.
    SysEx(u8, Vec<u8>),
    /// A meta event: its type and data.
    Meta(u8, Vec<u8>),
}

/// A `MidiEvent`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Event {
    pub(crate) tick: i64,
    pub(crate) message: Message,
}

/// A `Track`: its events in tick order, without the end-of-track event the
/// track keeps last, whose tick is `end`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Track {
    pub(crate) events: Vec<Event>,
    pub(crate) end: i64,
}

impl Track {
    /// Appends an event during track parsing: an empty end-of-track meta
    /// event only moves `end`; any other event is pushed and `end` is
    /// updated. Callers must stably sort `events` by `tick` once all
    /// events have been added.
    fn add(&mut self, event: Event) {
        self.end = self.end.max(event.tick);
        if matches!(&event.message, Message::Meta(END_OF_TRACK, data) if data.is_empty()) {
            return;
        }
        self.events.push(event);
    }
}

/// A `Sequence`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Sequence {
    pub(crate) division: Division,
    pub(crate) tracks: Vec<Track>,
}

/// Reads `content` as `MidiSystem.getSequence` does over a stream whose
/// `skip` behaves as `skip` says: the sequence, the bytes the stream gave
/// up, and whether any read or skip asked for more than remained.
///
/// # Errors
///
/// See [`SmfError`].
pub(crate) fn read(content: &[u8], skip: Skip) -> Result<(Sequence, usize, bool), SmfError> {
    let (outcome, consumed, asked_past) = read_counted(content, skip);
    outcome.map(|sequence| (sequence, consumed, asked_past))
}

/// [`read`], with the stream's position and past-the-end flag whatever the
/// outcome.
pub(crate) fn read_counted(
    content: &[u8],
    skip: Skip,
) -> (Result<Sequence, SmfError>, usize, bool) {
    let mut input = Input {
        data: content,
        position: 0,
        past: false,
        skip,
    };
    let outcome = sequence(&mut input);
    (outcome, input.position, input.past)
}

/// The stream the reader pulls from.
struct Input<'a> {
    data: &'a [u8],
    position: usize,
    past: bool,
    skip: Skip,
}

impl Input<'_> {
    fn remaining(&self) -> usize {
        self.data.len() - self.position
    }

    /// Reads exactly `count` bytes, or takes what is left and fails.
    fn exactly(&mut self, count: usize) -> Result<&[u8], SmfError> {
        if count > self.remaining() {
            self.past = true;
            self.position = self.data.len();
            return Err(SmfError::Eof);
        }
        let start = self.position;
        self.position += count;
        Ok(&self.data[start..self.position])
    }

    fn int(&mut self) -> Result<i32, SmfError> {
        let bytes = self.exactly(4)?;
        Ok(i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn short(&mut self) -> Result<i16, SmfError> {
        let bytes = self.exactly(2)?;
        Ok(i16::from_be_bytes([bytes[0], bytes[1]]))
    }

    /// One `skip(count)` call: how many bytes it skipped.
    fn skip(&mut self, count: i64) -> Result<usize, SmfError> {
        let Ok(wanted) = usize::try_from(count) else {
            return Err(SmfError::Failed(format!(
                "IllegalArgumentException: Skip count must be non-negative, actual: {count}"
            )));
        };
        let remaining = self.remaining();
        if wanted > remaining {
            self.past = true;
            self.position = self.data.len();
            return match self.skip {
                Skip::Tika => Ok(remaining),
                Skip::Fully => Err(SmfError::Eof),
            };
        }
        self.position += wanted;
        Ok(wanted)
    }

    /// Skips up to `count` bytes, calling `skip` until it makes no
    /// progress; nothing for a count that is not positive.
    fn skip_up_to(&mut self, count: i32) -> Result<usize, SmfError> {
        let Ok(wanted) = usize::try_from(count) else {
            return Ok(0);
        };
        let mut skipped = 0;
        while skipped < wanted {
            let step = self.skip((wanted - skipped) as i64)?;
            if step == 0 {
                break;
            }
            skipped += step;
        }
        Ok(skipped)
    }
}

/// The header and the tracks.
fn sequence(input: &mut Input<'_>) -> Result<Sequence, SmfError> {
    if input.exactly(4)? != b"MThd" {
        return Err(SmfError::Invalid);
    }
    let header_length = input.int()?;
    let format = input.short()?;
    let track_count = input.short()?;
    let division = division(input.short()?)?;
    input.skip(i64::from(header_length.wrapping_sub(6)))?;
    if format != 0 && format != 1 {
        return Err(SmfError::Invalid);
    }
    let mut tracks = Vec::new();
    for _ in 0..track_count.max(0) {
        let Some(body) = next_track(input)? else {
            break;
        };
        tracks.push(track(body)?);
    }
    Ok(Sequence { division, tracks })
}

/// The division type a header's division field names.
fn division(field: i16) -> Result<Division, SmfError> {
    if field > 0 {
        return Ok(Division::Ppq);
    }
    match -(field >> 8) {
        24 => Ok(Division::Smpte24),
        25 => Ok(Division::Smpte25),
        29 => Ok(Division::Smpte30Drop),
        30 => Ok(Division::Smpte30),
        _ => Err(SmfError::Invalid),
    }
}

/// The next `MTrk` chunk's bytes, skipping other chunks; `None` where the
/// track list stops quietly.
fn next_track<'a>(input: &mut Input<'a>) -> Result<Option<&'a [u8]>, SmfError> {
    let length = loop {
        let id = input.exactly(4)?;
        let is_track = id == b"MTrk";
        let length = input.int()?;
        if is_track {
            break length;
        }
        // A short skip, or a negative length (which skips nothing), ends
        // the track list.
        if i64::try_from(input.skip_up_to(length)?) != Ok(i64::from(length)) {
            return Ok(None);
        }
    };
    let Ok(length) = usize::try_from(length) else {
        return Ok(None);
    };
    if length > input.remaining() {
        if length > HEAP_LIMIT {
            return Err(SmfError::HeapDependent(format!(
                "a MIDI track of {length} bytes past the end of the input: the JVM's heap decides \
                 between OutOfMemoryError and an empty read"
            )));
        }
        input.past = true;
        input.position = input.data.len();
        return Ok(None);
    }
    let data = input.data;
    let start = input.position;
    input.position += length;
    Ok(Some(&data[start..start + length]))
}

/// The bytes of one track chunk.
struct Chunk<'a> {
    data: &'a [u8],
    position: usize,
}

impl Chunk<'_> {
    fn byte(&mut self) -> Result<u8, SmfError> {
        let byte = *self.data.get(self.position).ok_or(SmfError::Eof)?;
        self.position += 1;
        Ok(byte)
    }

    /// A variable-length quantity of any length, wrapping in 64 bits.
    fn quantity(&mut self) -> Result<i64, SmfError> {
        let mut value: i64 = 0;
        loop {
            let byte = self.byte()?;
            value = (value << 7).wrapping_add(i64::from(byte & 0x7F));
            if byte < 0x80 {
                return Ok(value);
            }
        }
    }

    /// A length: a quantity narrowed to `int`, which must fit what is left.
    fn length(&mut self) -> Result<usize, SmfError> {
        #[expect(clippy::cast_possible_truncation, reason = "Java's (int) narrowing")]
        let narrowed = self.quantity()? as i32;
        let length = usize::try_from(narrowed).map_err(|_| SmfError::Invalid)?;
        if length > self.data.len() - self.position {
            return Err(SmfError::Invalid);
        }
        Ok(length)
    }

    fn take(&mut self, length: usize) -> Vec<u8> {
        let bytes = self.data[self.position..self.position + length].to_vec();
        self.position += length;
        bytes
    }
}

/// Parses one track's events.
fn track(data: &[u8]) -> Result<Track, SmfError> {
    let mut chunk = Chunk { data, position: 0 };
    let mut track = Track::default();
    let mut tick: i64 = 0;
    let mut running: u8 = 0;
    while chunk.position < data.len() {
        tick = tick.wrapping_add(chunk.quantity()?);
        let first = chunk.byte()?;
        let (status, mut pending) = if first >= 0x80 {
            if first < 0xF0 {
                running = first;
            }
            (first, None)
        } else {
            (running, Some(first))
        };
        let message = match status {
            0x80..=0xEF => {
                let count = if (0xC0..=0xDF).contains(&status) {
                    1
                } else {
                    2
                };
                let mut bytes = vec![status];
                for _ in 0..count {
                    let byte = match pending.take() {
                        Some(byte) => byte,
                        None => chunk.byte()?,
                    };
                    bytes.push(byte);
                }
                Message::Channel(bytes)
            }
            0xF0 | 0xF7 => {
                let length = chunk.length()?;
                Message::SysEx(status, chunk.take(length))
            }
            0xFF => {
                let kind = chunk.byte()?;
                let length = chunk.length()?;
                let bytes = chunk.take(length);
                if kind >= 0x80 {
                    return Err(SmfError::Invalid);
                }
                Message::Meta(kind, bytes)
            }
            _ => return Err(SmfError::Invalid),
        };
        let ends = matches!(message, Message::Meta(END_OF_TRACK, _));
        track.add(Event { tick, message });
        if ends {
            break;
        }
    }
    track.events.sort_by_key(|event| event.tick);
    Ok(track)
}

#[cfg(test)]
mod regression_tests {
    use super::{Message, Skip, read};

    fn push_vlq(out: &mut Vec<u8>, value: u64) {
        let mut chunks = [0_u8; 10];
        let mut count = 0;
        let mut remaining = value;
        loop {
            chunks[count] = u8::try_from(remaining & 0x7F).expect("7-bit byte");
            count += 1;
            remaining >>= 7;
            if remaining == 0 {
                break;
            }
        }
        for index in (0..count).rev() {
            let continuation = if index > 0 { 0x80 } else { 0 };
            out.push(chunks[index] | continuation);
        }
    }

    #[test]
    fn negative_delta_events_sort_linearly_with_fifo_order() {
        const TICKS: usize = 10_000;
        let mut body = Vec::with_capacity(TICKS * 24);
        for step in 0..TICKS {
            if step == 0 {
                push_vlq(&mut body, TICKS as u64);
            } else {
                // -1 as u64: 10-byte VLQ wrapping tick backward by 1.
                push_vlq(&mut body, u64::MAX);
            }
            let [hi, lo] = u16::try_from(step).expect("fits u16").to_be_bytes();
            // First event at this tick.
            body.extend_from_slice(&[0xFF, 0x01, 0x03, hi, lo, b'a']);
            // Second event at the same tick (delta 0).
            body.extend_from_slice(&[0x00, 0xFF, 0x01, 0x03, hi, lo, b'b']);
        }

        let mut file = b"MThd\0\0\0\x06\0\0\0\x01\0\x60MTrk".to_vec();
        file.extend_from_slice(&u32::try_from(body.len()).expect("fits u32").to_be_bytes());
        file.extend_from_slice(&body);

        let (sequence, consumed, past) = read(&file, Skip::Tika).expect("valid sequence");
        assert_eq!((consumed, past), (file.len(), false));
        let track = &sequence.tracks[0];
        assert_eq!(track.events.len(), TICKS * 2);
        assert_eq!(track.end, i64::try_from(TICKS).expect("fits i64"));

        for rank in 0..TICKS {
            let step = TICKS - 1 - rank;
            let expected_tick = i64::try_from(rank + 1).expect("fits i64");
            let [hi, lo] = u16::try_from(step).expect("fits u16").to_be_bytes();

            let first = &track.events[rank * 2];
            let second = &track.events[rank * 2 + 1];
            assert_eq!(first.tick, expected_tick);
            assert_eq!(second.tick, expected_tick);
            assert_eq!(first.message, Message::Meta(0x01, vec![hi, lo, b'a']));
            assert_eq!(second.message, Message::Meta(0x01, vec![hi, lo, b'b']));
        }
    }
}
