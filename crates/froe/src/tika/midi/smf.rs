//! The JDK 21.0.10 `MidiSystem.getSequence(InputStream)` as the image runs
//! it: its only `MidiFileReader` provider, `StandardMidiFileReader` with
//! its `SMFParser`, building a `Sequence` whose `Track`s keep events in
//! tick order (`javax.sound.midi.Track.add`).
//!
//! The reader is given the stream the parser hands it, which decides how a
//! skip behaves: `MidiParser` passes Tika's `TikaInputStream`, whose
//! `skip` stops short at the end, `AudioParser` its `SkipFullyInputStream`,
//! whose `skip` throws `EOFException` there. Both throw
//! `IllegalArgumentException` for a negative skip — a header shorter than 6
//! bytes.

/// The tick type of a MIDI event (`long`).
type Tick = i64;

/// `'MThd'`.
const MTHD: i32 = 0x4d54_6864;
/// `'MTrk'`.
const MTRK: i32 = 0x4d54_726b;
/// The meta type of an end-of-track event.
const END_OF_TRACK: u8 = 0x2F;
/// The largest track `SMFParser.nextTrack` is taken to allocate beyond the
/// input's end: what happens past it (an `OutOfMemoryError`, rethrown as
/// an `IOException`, or a short read) depends on the JVM's heap.
const ALLOCATION_LIMIT: usize = 64 << 20;

/// How the stream under the reader skips.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Skip {
    /// `TikaInputStream.skip`: up to the end, without complaint.
    Tika,
    /// `AudioParser`'s `SkipFullyInputStream.skip` (`IOUtils.skipFully`):
    /// `EOFException` when the stream ends first.
    Fully,
}

/// Why `getSequence` did not return a sequence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SmfError {
    /// `InvalidMidiDataException`.
    Invalid,
    /// `EOFException`.
    Eof,
    /// Any other throwable, which no caller catches.
    Failed(String),
    /// A parse whose outcome depends on the JVM's heap.
    HeapDependent(String),
}

/// A MIDI message, as far as the parsers look at it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Message {
    /// A channel message or a system-exclusive one.
    Other,
    /// A `MetaMessage`: its type and data.
    Meta(u8, Vec<u8>),
}

/// One event of a track.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Event {
    /// Its tick.
    pub(crate) tick: Tick,
    /// Its message.
    pub(crate) message: Message,
}

/// A `Track`: its events in order, then its end-of-track event.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Track {
    /// Every event but the final end of track.
    pub(crate) events: Vec<Event>,
    end_tick: Tick,
}

impl Track {
    /// `Track.add`: an end-of-track message only moves the final event's
    /// tick; any other event goes after every event whose tick is not
    /// greater.
    fn add(&mut self, event: Event) {
        if matches!(&event.message, Message::Meta(END_OF_TRACK, data) if data.is_empty()) {
            if event.tick > self.end_tick {
                self.end_tick = event.tick;
            }
            return;
        }
        let count = self.events.len() + 1;
        let mut index = count;
        while index > 0 {
            let tick = if index - 1 == self.events.len() {
                self.end_tick
            } else {
                self.events[index - 1].tick
            };
            if event.tick >= tick {
                break;
            }
            index -= 1;
        }
        if index == count {
            if self.end_tick < event.tick {
                self.end_tick = event.tick;
            }
            self.events.push(event);
        } else {
            self.events.insert(index, event);
        }
    }
}

/// `Sequence`'s division types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Division {
    /// `Sequence.PPQ`.
    Ppq,
    /// `Sequence.SMPTE_24`.
    Smpte24,
    /// `Sequence.SMPTE_25`.
    Smpte25,
    /// `Sequence.SMPTE_30DROP`.
    Smpte30Drop,
    /// `Sequence.SMPTE_30`.
    Smpte30,
}

/// A `Sequence`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Sequence {
    /// Its division type.
    pub(crate) division: Division,
    /// Its tracks, in the file's order.
    pub(crate) tracks: Vec<Track>,
}

/// The stream the reader reads.
struct Input<'a> {
    data: &'a [u8],
    position: usize,
    skip: Skip,
    /// Whether a read asked past the end of the data.
    asked_past: bool,
}

impl Input<'_> {
    fn byte(&mut self) -> Result<u8, SmfError> {
        let Some(&byte) = self.data.get(self.position) else {
            self.asked_past = true;
            return Err(SmfError::Eof);
        };
        self.position += 1;
        Ok(byte)
    }

    /// `DataInputStream.readInt`.
    fn int(&mut self) -> Result<i32, SmfError> {
        let mut bytes = [0; 4];
        for byte in &mut bytes {
            *byte = self.byte()?;
        }
        Ok(i32::from_be_bytes(bytes))
    }

    /// `DataInputStream.readShort`.
    fn short(&mut self) -> Result<i32, SmfError> {
        let high = self.byte()?;
        let low = self.byte()?;
        Ok(i32::from(i16::from_be_bytes([high, low])))
    }

    fn remaining(&self) -> usize {
        self.data.len() - self.position
    }

    /// `InputStream.skip(count)` on the stream under the reader.
    fn skip(&mut self, count: i64) -> Result<i64, SmfError> {
        let Ok(wanted) = usize::try_from(count) else {
            return Err(SmfError::Failed(format!(
                "IllegalArgumentException: Skip count must be non-negative, actual: {count}"
            )));
        };
        let skipped = wanted.min(self.remaining());
        self.position += skipped;
        self.asked_past |= skipped < wanted;
        if self.skip == Skip::Fully && skipped < wanted {
            return Err(SmfError::Eof);
        }
        Ok(i64::try_from(skipped).unwrap_or(i64::MAX))
    }

    /// `DataInputStream.skipBytes(count)`.
    fn skip_bytes(&mut self, count: i32) -> Result<i32, SmfError> {
        let mut total: i32 = 0;
        while total < count {
            // `(int) in.skip(n - total)`; never more than asked.
            let skipped = self.skip(i64::from(count - total))?;
            let skipped = i32::try_from(skipped).unwrap_or(0);
            if skipped <= 0 {
                break;
            }
            total += skipped;
        }
        Ok(total)
    }
}

/// `MidiSystem.getSequence(stream)` over `content` from its start;
/// answers the sequence, how many bytes it consumed, and whether a read
/// asked past the end of `content`.
pub(crate) fn read(content: &[u8], skip: Skip) -> Result<(Sequence, usize, bool), SmfError> {
    let mut input = Input {
        data: content,
        position: 0,
        skip,
        asked_past: false,
    };
    let sequence = read_sequence(&mut input)?;
    Ok((sequence, input.position, input.asked_past))
}

fn read_sequence(input: &mut Input<'_>) -> Result<Sequence, SmfError> {
    // `getMidiFileFormatFromStream`.
    if input.int()? != MTHD {
        return Err(SmfError::Invalid);
    }
    let bytes_remaining = input.int()?.wrapping_sub(6);
    let file_type = input.short()?;
    let track_count = input.short()?;
    let timing = input.short()?;
    let division = if timing > 0 {
        Division::Ppq
    } else {
        match -(timing >> 8) {
            24 => Division::Smpte24,
            25 => Division::Smpte25,
            29 => Division::Smpte30Drop,
            30 => Division::Smpte30,
            _ => return Err(SmfError::Invalid),
        }
    };
    input.skip(i64::from(bytes_remaining))?;
    // `getSequence`.
    if file_type != 0 && file_type != 1 {
        return Err(SmfError::Invalid);
    }
    let mut sequence = Sequence {
        division,
        tracks: Vec::new(),
    };
    for _ in 0..track_count.max(0) {
        let Some(data) = next_track(input)? else {
            break;
        };
        sequence.tracks.push(read_track(data)?);
    }
    Ok(sequence)
}

/// `SMFParser.nextTrack`: the next `MTrk` chunk's data, skipping other
/// chunks; `None` where the parser gives up quietly.
fn next_track<'a>(input: &mut Input<'a>) -> Result<Option<&'a [u8]>, SmfError> {
    let mut track_length: i32 = 0;
    loop {
        if input.skip_bytes(track_length)? != track_length {
            return Ok(None);
        }
        let magic = input.int()?;
        track_length = input.int()?;
        if magic == MTRK {
            break;
        }
    }
    let Ok(length) = usize::try_from(track_length) else {
        return Ok(None);
    };
    if length > input.remaining() {
        if length > ALLOCATION_LIMIT {
            return Err(SmfError::HeapDependent(format!(
                "a MIDI track of {length} bytes past the end, whose allocation depends on the \
                 JVM's heap"
            )));
        }
        // `readFully` meets the end.
        input.position = input.data.len();
        input.asked_past = true;
        return Ok(None);
    }
    let data = &input.data[input.position..input.position + length];
    input.position += length;
    Ok(Some(data))
}

/// The track data `SMFParser.readTrack` reads.
struct TrackData<'a> {
    data: &'a [u8],
    position: usize,
}

impl TrackData<'_> {
    /// `readUnsigned`; past the end the `ArrayIndexOutOfBoundsException`
    /// `readTrack` turns into an `EOFException`.
    fn unsigned(&mut self) -> Result<u8, SmfError> {
        let byte = *self.data.get(self.position).ok_or(SmfError::Eof)?;
        self.position += 1;
        Ok(byte)
    }

    /// `readVarInt`, overflowing as a Java `long` does.
    fn var_int(&mut self) -> Result<i64, SmfError> {
        let mut value: i64 = 0;
        loop {
            let byte = self.unsigned()?;
            value = (value << 7).wrapping_add(i64::from(byte & 0x7F));
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
    }

    /// A message's data of `length` (an `int` cast of a `long`), checked as
    /// `readTrack` checks it.
    fn bytes(&mut self, length: i64) -> Result<Vec<u8>, SmfError> {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "Java's (int) cast of the variable-length quantity"
        )]
        let length = length as i32;
        let available = self.data.len() - self.position;
        let Ok(length) = usize::try_from(length) else {
            return Err(SmfError::Invalid);
        };
        if length > available {
            return Err(SmfError::Invalid);
        }
        let bytes = self.data[self.position..self.position + length].to_vec();
        self.position += length;
        Ok(bytes)
    }
}

/// `SMFParser.readTrack`.
fn read_track(data: &[u8]) -> Result<Track, SmfError> {
    let mut track = Track::default();
    let mut input = TrackData { data, position: 0 };
    let mut tick: Tick = 0;
    let mut running_status: u8 = 0;
    let mut end_of_track = false;
    while input.position < data.len() && !end_of_track {
        tick = tick.wrapping_add(input.var_int()?);
        let byte = input.unsigned()?;
        // A data byte in place of a status byte reuses the running status
        // and is the message's first data byte.
        let (status, data1_read) = if byte >= 0x80 {
            if byte & 0xF0 != 0xF0 {
                running_status = byte;
            }
            (byte, false)
        } else {
            (running_status, true)
        };
        let message = match status & 0xF0 {
            0x80 | 0x90 | 0xA0 | 0xB0 | 0xE0 => {
                if !data1_read {
                    input.unsigned()?;
                }
                input.unsigned()?;
                Message::Other
            }
            0xC0 | 0xD0 => {
                if !data1_read {
                    input.unsigned()?;
                }
                Message::Other
            }
            0xF0 => match status {
                0xF0 | 0xF7 => {
                    let length = input.var_int()?;
                    input.bytes(length)?;
                    Message::Other
                }
                0xFF => {
                    let meta_type = input.unsigned()?;
                    let length = input.var_int()?;
                    let bytes = input.bytes(length)?;
                    // `MetaMessage.setMessage`.
                    if meta_type >= 128 {
                        return Err(SmfError::Invalid);
                    }
                    if meta_type == END_OF_TRACK {
                        end_of_track = true;
                    }
                    Message::Meta(meta_type, bytes)
                }
                _ => return Err(SmfError::Invalid),
            },
            _ => return Err(SmfError::Invalid),
        };
        track.add(Event { tick, message });
    }
    Ok(track)
}

#[cfg(test)]
mod tests {
    use super::{Event, Message, Track};

    #[test]
    fn events_keep_tick_order() {
        let mut track = Track::default();
        for (tick, kind) in [(10, 1), (5, 2), (10, 3), (-1, 4)] {
            track.add(Event {
                tick,
                message: Message::Meta(kind, Vec::new()),
            });
        }
        let kinds: Vec<u8> = track
            .events
            .iter()
            .map(|event| match event.message {
                Message::Meta(kind, _) => kind,
                Message::Other => 0,
            })
            .collect();
        assert_eq!(kinds, [4, 2, 1, 3]);
    }
}
