//! Tika 1.28.5's `AudioParser` (`org.apache.tika.parser.audio`):
//! `audio/basic`, `audio/vnd.wave` and `audio/x-aiff`, through the image's
//! JDK 21.0.10 `AudioSystem.getAudioFileFormat(InputStream)`.
//!
//! The parser writes no text: its output is the XHTML head, one newline per
//! metadata value, so what matters is which metadata names it sets, and
//! whether the parse throws. `AudioSystem` asks each `AudioFileReader`
//! provider in turn — `JDK13Services.getProviders` reverses `java.desktop`'s
//! `provides` list, and the image adds none — until one answers:
//! `WaveExtensibleFileReader`, `WaveFloatFileReader`, `WaveFileReader`,
//! `SoftMidiAudioFileReader`, `AuFileReader`, `AiffFileReader`. Each starts
//! from the beginning of the stream; an `UnsupportedAudioFileException` (and
//! an `EOFException`, which `SunFileReader` turns into one) passes to the
//! next, anything else fails the parse (`CompositeParser` wraps it in a
//! `TikaException`): an `ArithmeticException` for an extensible WAVE whose
//! block align is 0, an `IllegalArgumentException` for a MIDI header
//! shorter than 6 bytes. When no reader answers, the parser swallows the
//! exception and writes the bare head.
//!
//! With a format, the parser sets `Content-Type` by its type, `channels`,
//! `samplerate` and `xmpDM:audioSampleRate` (both unless the rate is -1),
//! `bits`, `xmpDM:audioSampleType` for 8, 16 and 32 bits, `encoding`, and
//! the format's properties — `WaveExtensibleFileReader`'s `channelOrder`,
//! `channelMask` and `validBitsPerSample`; no reader sets file properties.
//! A MIDI file reads as 44.1 kHz 16-bit stereo PCM.

mod aiff;
mod au;
mod riff;
mod stream;
#[cfg(test)]
mod tests;
mod wave;

use super::jlang::float_to_string;
use super::metadata::Metadata;
use super::midi::smf::{self, Skip, SmfError};
use super::sink::{Document, Halt, Step};
use super::{ExtractionError, Options, Undecidable};
use stream::{Read, Stream, Thrown};

/// `AudioParser`'s class name.
const CLASS: &str = "org.apache.tika.parser.audio.AudioParser";

/// `AudioFormat.Encoding`s the readers use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Encoding {
    PcmSigned,
    PcmUnsigned,
    PcmFloat,
    Ulaw,
    Alaw,
}

impl Encoding {
    /// `Encoding.toString`.
    fn name(self) -> &'static str {
        match self {
            Self::PcmSigned => "PCM_SIGNED",
            Self::PcmUnsigned => "PCM_UNSIGNED",
            Self::PcmFloat => "PCM_FLOAT",
            Self::Ulaw => "ULAW",
            Self::Alaw => "ALAW",
        }
    }
}

/// The `AudioFileFormat` a reader answers, as far as `AudioParser` reads it.
#[derive(Clone, Debug, PartialEq)]
struct Format {
    /// The `Content-Type` the file type maps to (none for MIDI).
    content_type: Option<&'static str>,
    channels: i32,
    sample_rate: f32,
    bits: i32,
    encoding: Encoding,
    /// `AudioFormat.properties()`.
    properties: Vec<(&'static str, String)>,
}

/// `AudioSystem.NOT_SPECIFIED`.
const NOT_SPECIFIED: i32 = -1;

/// The text the image's Tika writes for a binary parsed as `media_type`
/// (`audio/basic`, `audio/vnd.wave` or `audio/x-aiff`), with `metadata`
/// changed as Tika changes it.
///
/// # Errors
///
/// [`ExtractionError::Failed`] when the image's parse throws (see the
/// module documentation); [`ExtractionError::Undecidable`] for a MIDI track
/// length past the end of the input so large that the JVM's heap decides
/// the outcome.
pub fn parse_audio(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<super::JavaString, ExtractionError> {
    super::embedded::parse_leaf(content, media_type, metadata, options, CLASS, parse)
}

/// The leaf parser's `parse`, for `registry::run`.
pub(crate) fn parse(content: &[u8], document: &mut Document<'_>, _options: Options<'_>) -> Step {
    document.bytes_read = content.len() as u64;
    if let Some(format) = audio_file_format(content)? {
        let metadata = &mut *document.metadata;
        if let Some(content_type) = format.content_type {
            metadata.set_name("Content-Type", content_type);
        }
        if format.channels != NOT_SPECIFIED {
            metadata.set_name("channels", &format.channels.to_string());
        }
        #[expect(
            clippy::float_cmp,
            reason = "AudioParser compares with AudioSystem.NOT_SPECIFIED exactly"
        )]
        let rate_specified = format.sample_rate != -1.0;
        if rate_specified {
            metadata.set_name("samplerate", &float_to_string(format.sample_rate));
            #[expect(clippy::cast_possible_truncation, reason = "Java's (int) cast")]
            let rate = format.sample_rate as i32;
            metadata.set_name("xmpDM:audioSampleRate", &rate.to_string());
        }
        if format.bits != NOT_SPECIFIED {
            metadata.set_name("bits", &format.bits.to_string());
            let sample_type = match format.bits {
                8 => Some("8Int"),
                16 => Some("16Int"),
                32 => Some("32Int"),
                _ => None,
            };
            if let Some(sample_type) = sample_type {
                metadata.set_name("xmpDM:audioSampleType", sample_type);
            }
        }
        metadata.set_name("encoding", format.encoding.name());
        for (name, value) in &format.properties {
            metadata.set_name(name, value);
        }
    }
    document.end_document()
}

/// `AudioSystem.getAudioFileFormat`: the first reader's answer, `None` when
/// every reader declines.
fn audio_file_format(content: &[u8]) -> Step<Option<Format>> {
    let readers: [fn(&mut Stream<'_>) -> Read<Format>; 6] = [
        riff::wave_extensible,
        riff::wave_float,
        wave::wave,
        soft_midi,
        au::au,
        aiff::aiff,
    ];
    for reader in readers {
        match reader(&mut Stream::new(content)) {
            Ok(format) => return Ok(Some(format)),
            Err(Thrown::Unsupported | Thrown::Eof) => {}
            Err(Thrown::Failed(reason)) => return Err(Halt::failed(reason)),
            Err(Thrown::HeapDependent(reason)) => {
                return Err(Halt::undecidable(Undecidable::Heap, reason));
            }
        }
    }
    Ok(None)
}

/// `SoftMidiAudioFileReader.getAudioFileFormatImpl`: a sequence
/// `MidiSystem` reads is 44.1 kHz 16-bit stereo signed PCM.
fn soft_midi(stream: &mut Stream<'_>) -> Read<Format> {
    match smf::read(stream.data(), Skip::Fully) {
        Ok(_) => Ok(Format {
            content_type: None,
            channels: 2,
            sample_rate: 44_100.0,
            bits: 16,
            encoding: Encoding::PcmSigned,
            properties: Vec::new(),
        }),
        Err(SmfError::Invalid) => Err(Thrown::Unsupported),
        Err(SmfError::Eof) => Err(Thrown::Eof),
        Err(SmfError::Failed(reason)) => Err(Thrown::Failed(reason)),
        Err(SmfError::HeapDependent(reason)) => Err(Thrown::HeapDependent(reason)),
    }
}
