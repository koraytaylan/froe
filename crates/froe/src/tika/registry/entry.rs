//! An embedded document read from a zip entry's `TikaInputStream`, as
//! `OpenDocumentParser` hands on a picture: the parser's reads, as the
//! entry delivered its data, decide which of its events come before the
//! entry ends or throws, and the reads the stream made of the zip stream
//! by then decide the position the container's `SecureContentHandler`
//! weighs each event against.

use super::text_and_csv;
use super::{LeafParser, choose_parser, is_java_error, run};
use crate::tika::metadata::Metadata;
use crate::tika::oakstream::BlobStream;
use crate::tika::sink::{Document, Halt, Input, InputEnd, Step};
use crate::tika::zip::DataEnd;
use crate::tika::{ExtractionError, Options, Undecidable, anpa, detect, mif};
use std::cell::Cell;
use std::rc::Rc;

/// How the entry's `TikaInputStream` delivers the parser its data.
pub(crate) struct EntryStream<'p> {
    /// How its reads meet the end of the data: [`InputEnd::Ends`] where
    /// the detector already met the `-1`.
    pub(crate) end: InputEnd,
    /// The position beneath the zip stream once the parser has taken that
    /// many bytes, and whether one of its reads asked past the data.
    pub(crate) position: &'p dyn Fn(u64, bool) -> u64,
    /// The entry's output so far at each fill of its inflater's input,
    /// which bounds what one read of the zip stream delivers.
    pub(crate) fills: &'p [u64],
    /// Where the entry throws: whether every later read throws again (the
    /// entry stays open) rather than returning -1 after the first throw
    /// (a STORED entry whose CRC check fails is closed by it).
    pub(crate) throws_again: bool,
    /// Where the entry throws once: the bytes its throwing read took and
    /// lost, which a reader asking in other sizes would have had.
    pub(crate) lost: &'p [u8],
}

/// How froe's port of a parser follows the entry's stream.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Follows {
    /// It reads through a stream that ends or throws as the entry's does
    /// ([`Document::input`]): `TextAndCSVParser`'s and `MIFParser`'s
    /// readers, Xerces, `IptcAnpaParser`'s sections, which catch the
    /// throw, and `ChmExtractor`'s `IOUtils.toByteArray`, which catches
    /// it and leaves `ChmParser` to throw `NoClassDefFoundError`.
    Natively,
    /// Its reader raises [`Document::input`]'s `past_end` at the read
    /// that asks past the data, after which Java writes nothing more:
    /// `RTFParser`'s byte reads, `MboxParser`'s line reader, the
    /// `readFully` and `skipFully` reads of `DBFParser` and
    /// `AppleSingleFileParser`, `WPInputStream`'s and `AFMParser`'s byte
    /// reads, the JDK's MIDI file reader, `Mp3Parser`'s frame scan, and
    /// the `ZipInputStream` of a zip-based parser.
    Flags,
    /// It reads its input whole, to the `-1`, before it writes anything
    /// (`TikaInputStream.getFile`, `IOUtils.toByteArray`, `ClassReader`,
    /// `TTFParser`), or writes nothing but its document's frame: it
    /// reports the end of the data read, which is taken to follow a read
    /// that asked past it.
    Whole,
}

/// How froe's port of `parser` follows the entry's stream.
fn follows(parser: LeafParser) -> Follows {
    match parser {
        LeafParser::TextAndCsv
        | LeafParser::Mif
        | LeafParser::IptcAnpa
        | LeafParser::DcXml
        | LeafParser::WordMl
        | LeafParser::Xliff
        | LeafParser::Dif
        | LeafParser::SpreadsheetMl
        | LeafParser::FictionBook
        | LeafParser::FlatOpenDocument
        | LeafParser::Chm => Follows::Natively,
        LeafParser::Rtf
        | LeafParser::Mbox
        | LeafParser::Dbf
        | LeafParser::AppleSingle
        | LeafParser::WordPerfect
        | LeafParser::AdobeFontMetric
        | LeafParser::Midi
        | LeafParser::Mp3
        | LeafParser::OpenDocument
        | LeafParser::Idml
        | LeafParser::Xlz => Follows::Flags,
        _ => Follows::Whole,
    }
}

/// Runs `parser` over `content`, an embedded document's bytes held in
/// memory: its `TikaInputStream` is over a `ByteArrayInputStream`, whose
/// `available()` is what remains — which the parsers that ask it see.
pub(super) fn run_over_bytes(
    parser: LeafParser,
    content: &[u8],
    document: &mut Document<'_>,
    options: Options<'_>,
) -> Step {
    match parser {
        LeafParser::TextAndCsv => text_and_csv::parse(content, document, BlobStream::Remaining),
        LeafParser::Mif => mif::parse_from(content, document, options, BlobStream::Remaining),
        LeafParser::IptcAnpa => anpa::parse_as(content, document, None, BlobStream::Remaining),
        _ => run(parser, content, document, options),
    }
}

/// [`super::parse_embedded_body`] over a zip entry's data (`content`, all
/// the entry delivered) as `stream` hands it out.
///
/// Where the entry throws, the parser meets the throw at its first read
/// asking past `content`: what it wrote before reaches the container, its
/// `IOException` is swallowed as any embedded failure — unless a Java
/// `Error` came first — and the caller fails the container at the next
/// entry.
pub(crate) fn parse_embedded_entry(
    document: &mut Document<'_>,
    content: &[u8],
    metadata: &mut Metadata,
    options: Options<'_>,
    stream: &EntryStream<'_>,
) -> Step {
    if document.embedded_depth >= super::MAX_EMBEDDED_DEPTH {
        return Err(Halt::undecidable(
            Undecidable::StackDepth,
            "embedded document nesting exceeds parser stack depth limit",
        ));
    }
    let media_type = metadata
        .get("Content-Type")
        .unwrap_or(detect::OCTET_STREAM)
        .to_owned();
    metadata.set_name("Content-Type", &media_type);
    if content.is_empty() {
        return Ok(());
    }
    let parser = choose_parser(metadata, &media_type);
    let follows = follows(parser);
    let length = content.len() as u64;
    let (outcome, mut events, mut read_at, asked_past) = {
        let mut embedded = Document::recording_for(metadata, document);
        embedded.embedded_depth = document.embedded_depth + 1;
        embedded.input = Input {
            end: stream.end,
            past_end: Rc::new(Cell::new(stream.end == InputEnd::Ends)),
        };
        if follows == Follows::Whole {
            // A parser that never reports its reads read the whole input.
            embedded.bytes_read = length;
        }
        let embedded_options = Options {
            write_limit: None,
            ..options
        };
        let outcome = match parser {
            LeafParser::TextAndCsv => {
                text_and_csv::parse(content, &mut embedded, BlobStream::Remaining)
            }
            LeafParser::Mif => mif::parse_from(
                content,
                &mut embedded,
                embedded_options,
                BlobStream::Remaining,
            ),
            LeafParser::IptcAnpa => match stream.end {
                InputEnd::Throws if stream.throws_again => {
                    anpa::parse_entry(content, &mut embedded, stream.fills, DataEnd::Throws)
                }
                // The sections' reads ask in their own sizes: the one that
                // reaches the end of a STORED entry loses what it took.
                InputEnd::Throws => anpa::parse_entry(
                    &[content, stream.lost].concat(),
                    &mut embedded,
                    stream.fills,
                    DataEnd::ThrowsOnce,
                ),
                _ => anpa::parse_entry(content, &mut embedded, stream.fills, DataEnd::Ends),
            },
            _ => run(parser, content, &mut embedded, embedded_options),
        };
        let asked_past = match follows {
            Follows::Whole => embedded.bytes_read >= length,
            _ => embedded.input.past_end.get(),
        };
        let (events, read_at) = embedded.take_body_events_read_at();
        (outcome, events, read_at, asked_past)
    };
    if follows == Follows::Whole {
        for read in &mut read_at {
            read.1 |= read.0 >= length;
        }
    }
    let natively = follows == Follows::Natively;
    if stream.end == InputEnd::Throws && !natively {
        let kept = read_at.iter().take_while(|read| !read.1).count();
        events.truncate(kept);
        read_at.truncate(kept);
    }
    document.replay_read_at(&events, &read_at, stream.position)?;
    match outcome {
        // A Java `Error` escapes, unless the read that throws came first.
        Err(Halt::Error(ExtractionError::Failed { reason }))
            if is_java_error(&reason)
                && (natively || stream.end != InputEnd::Throws || !asked_past) =>
        {
            Err(Halt::failed(reason))
        }
        Err(halt) if halt.is_refusal() => Err(halt),
        _ => Ok(()),
    }
}
