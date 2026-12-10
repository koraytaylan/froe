//! Tika 1.28.5's `MidiParser` (`org.apache.tika.parser.audio`): Standard
//! MIDI files, through the image's JDK 21.0.10 `MidiSystem.getSequence`.
//!
//! The parser sets `Content-Type` to `audio/midi`, starts the XHTML
//! document and asks `MidiSystem` for the sequence (`smf`). An
//! `InvalidMidiDataException` — not `MThd`, an unknown SMPTE frame code, a
//! file type other than 0 and 1, an invalid status byte or meta type, a
//! message longer than its track — is swallowed: the document is the head
//! alone. Any other throwable fails the parse: an `EOFException` (the
//! header or a chunk header cut short, a track whose events run past its
//! end) or an `IllegalArgumentException` (a header length under 6, which
//! makes the reader skip a negative count).
//!
//! On success the parser records `tracks`, `patches` (always 0: the JDK's
//! `Sequence.getPatchList` is unimplemented) and `divisionType` before the
//! body, then writes one `p` per track holding the data of every meta event
//! of types 1–15, in the track's tick order, decoded as ISO-8859-1.

pub(crate) mod smf;

use super::metadata::Metadata;
use super::sink::{Document, Halt, Step};
use super::{ExtractionError, Options, Undecidable};
use smf::{Division, Message, Skip, SmfError};

/// `MidiParser`'s class name.
const CLASS: &str = "org.apache.tika.parser.audio.MidiParser";

/// The text the image's Tika writes for a MIDI file parsed as `media_type`
/// (`audio/midi` or `application/x-midi`), with `metadata` changed as Tika
/// changes it.
///
/// # Errors
///
/// [`ExtractionError::Failed`] when the image's parse throws (see the
/// module documentation); [`ExtractionError::Undecidable`] for a track
/// length past the end of the input so large that the JVM's heap decides
/// the outcome.
pub fn parse_midi(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<super::JavaString, ExtractionError> {
    super::embedded::parse_leaf(content, media_type, metadata, options, CLASS, parse)
}

/// The leaf parser's `parse`, for `registry::run`.
pub(crate) fn parse(content: &[u8], document: &mut Document<'_>, _options: Options<'_>) -> Step {
    document.metadata.set_name("Content-Type", "audio/midi");
    let sequence = match smf::read(content, Skip::Tika) {
        Ok((sequence, consumed, asked_past)) => {
            document.bytes_read = consumed as u64;
            if asked_past {
                document.input.past_end.set(true);
            }
            sequence
        }
        Err(SmfError::Invalid) => return document.end_document(),
        Err(SmfError::Eof) => {
            return Err(Halt::failed("EOFException: invalid MIDI file"));
        }
        Err(SmfError::Failed(reason)) => return Err(Halt::failed(reason)),
        Err(SmfError::HeapDependent(reason)) => {
            return Err(Halt::undecidable(Undecidable::Heap, reason));
        }
    };
    let metadata = &mut *document.metadata;
    metadata.set_name("tracks", &sequence.tracks.len().to_string());
    metadata.set_name("patches", "0");
    metadata.set_name(
        "divisionType",
        match sequence.division {
            Division::Ppq => "PPQ",
            Division::Smpte24 => "SMPTE_24",
            Division::Smpte25 => "SMPTE_25",
            Division::Smpte30 => "SMPTE_30",
            Division::Smpte30Drop => "SMPTE_30DROP",
        },
    );
    for track in &sequence.tracks {
        document.start("p")?;
        for event in &track.events {
            if let Message::Meta(1..=15, data) = &event.message {
                // `xhtml.characters(new String(data, ISO_8859_1))`, which
                // writes nothing for an empty string.
                if !data.is_empty() {
                    let units: Vec<u16> = data.iter().map(|&byte| u16::from(byte)).collect();
                    document.characters(&units)?;
                }
            }
        }
        document.end("p")?;
    }
    document.end_document()
}
