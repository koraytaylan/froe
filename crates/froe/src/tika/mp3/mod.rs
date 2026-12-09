//! Tika 1.28.5's `Mp3Parser` (`org.apache.tika.parser.mp3`): ID3 tags and
//! Lyrics3 blocks of `audio/mpeg` files.
//!
//! The parser sets `Content-Type` and `xmpDM:audioCompressor`, reads every
//! ID3 v2 tag at the start of the stream (`id3v2`: the last tag of each of
//! the versions 2.2, 2.3 and 2.4 gets a handler), then looks for MPEG audio
//! frames (`MpegStream`). In the image a frame is fatal: the first one
//! found makes `MpegStream.skipFrame` call `org.apache.poi.util.IOUtils`,
//! and POI is not in the image, so every file with audio — every real MP3 —
//! fails with `NoClassDefFoundError`. Without a frame the whole input has
//! been read, the duration is 0, and `LyricsHandler` reads the last
//! 10 368 bytes for a Lyrics3 v2 block and an ID3 v1 tag (`tail`).
//!
//! With any tag present, `CompositeTagHandler` answers each field from the
//! first tag — v2.4, v2.3, v2.2, v1 — that has it, and the parser sets the
//! title, creator, artist, album artist, composer, album, compilation,
//! release date and genre (a missing value removes the name), adds one
//! `xmpDM:logComment` per comment of the first tag that has comments, and
//! sets the track and disc numbers. The body is the title as `h1`; the
//! artist, the album with ", track N" and ", disc D", the year and the
//! genre as `p`s; the duration `0.0` (`Float.toString`) as a `p`; each
//! comment as a `p`; the lyrics as a `p class="lyrics"`. Empty values write
//! no element.
//!
//! Text is decoded by the encoding byte (ISO-8859-1, UTF-16 with a
//! byte-order mark, UTF-16BE, UTF-8) through [`crate::tika::JavaCharsets`].

mod id3v2;
mod stream;
mod tail;

use super::metadata::Metadata;
use super::sink::{Document, Halt, Step};
use super::{ExtractionError, Options};
use stream::Pushback;

/// `Mp3Parser`'s class name.
const CLASS: &str = "org.apache.tika.parser.mp3.Mp3Parser";
/// The size of `Mp3Parser`'s `TailStream` (`10240 + 128`).
const TAIL_SIZE: usize = 10_240 + 128;

/// Why the parse stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Failure {
    /// The image's parse throws.
    Failed(String),
    /// froe does not reproduce the parse.
    Unsupported(String),
}

impl From<Failure> for Halt {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Failed(reason) => Halt::failed(reason),
            Failure::Unsupported(reason) => Halt::unsupported(reason),
        }
    }
}

/// An `ID3Comment`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Comment {
    language: Option<Vec<u16>>,
    description: Option<Vec<u16>>,
    text: Vec<u16>,
}

/// One `ID3Tags` handler's fields (`None` for Java's `null`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Tags {
    /// `getTagsPresent`.
    present: bool,
    title: Option<Vec<u16>>,
    artist: Option<Vec<u16>>,
    album_artist: Option<Vec<u16>>,
    album: Option<Vec<u16>>,
    year: Option<Vec<u16>>,
    composer: Option<Vec<u16>>,
    genre: Option<Vec<u16>>,
    track_number: Option<Vec<u16>>,
    disc: Option<Vec<u16>>,
    compilation: Option<Vec<u16>>,
    /// The comments; `None` for an invalid one (Java's `null`).
    comments: Vec<Option<Comment>>,
}

/// `new String(bytes, charset)` through the caller's JDK charsets.
pub(super) fn decode(
    options: Options<'_>,
    charset: &str,
    bytes: &[u8],
) -> Result<Vec<u16>, Failure> {
    options.charsets.decode(charset, bytes).ok_or_else(|| {
        Failure::Unsupported(format!("Mp3Parser decodes {charset}, which froe lacks"))
    })
}

/// The text the image's Tika writes for an MP3 file parsed as
/// `media_type` (`audio/mpeg`), with `metadata` changed as Tika changes it.
///
/// # Errors
///
/// [`ExtractionError::Failed`] when the image's parse throws: an MPEG audio
/// frame anywhere after the ID3 v2 tags (`NoClassDefFoundError`), a tag or
/// frame that runs past its data, an oversized record, an empty or
/// language-less comment frame, an invalid comment encoding in the comments
/// chosen, a genre with `)` and no `(`, a malformed Lyrics3 block;
/// [`ExtractionError::Unsupported`] when a charset the caller's
/// [`crate::tika::JavaCharsets`] lacks is needed.
pub fn parse_mp3(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<String, ExtractionError> {
    super::embedded::parse_leaf(content, media_type, metadata, options, CLASS, parse)
}

/// The leaf parser's `parse`, for `registry::run`.
pub(crate) fn parse(content: &[u8], document: &mut Document<'_>, options: Options<'_>) -> Step {
    document.metadata.set_name("Content-Type", "audio/mpeg");
    document.metadata.set_name("xmpDM:audioCompressor", "MP3");
    // `getAllTagHandlers`.
    let mut stream = Pushback::new(content);
    let mut handlers: [Option<Tags>; 3] = [None, None, None];
    while let Some(frame) = id3v2::next_frame(&mut stream)? {
        let slot = match frame.major {
            4 => 0,
            3 => 1,
            2 => 2,
            _ => continue,
        };
        handlers[slot] = id3v2::handler(&frame, options)?;
    }
    if tail::has_audio_frame(&mut stream)? {
        return Err(Halt::failed(
            "NoClassDefFoundError: org/apache/poi/util/IOUtils",
        ));
    }
    document.bytes_read = stream.consumed() as u64;
    let lyrics = tail::lyrics(stream.tail(TAIL_SIZE), options)?;
    let tags: Vec<Tags> = handlers
        .into_iter()
        .chain(std::iter::once(lyrics.id3v1))
        .flatten()
        .filter(|tags| tags.present)
        .collect();
    let mut comments = Vec::new();
    if !tags.is_empty() {
        write_tags(&tags, document, &mut comments)?;
    }
    element(document, "p", &units("0.0"))?;
    for comment in &comments {
        element(document, "p", comment)?;
    }
    if let Some(text) = lyrics.text.filter(|text| !text.is_empty()) {
        document.start_with_class("p", Some("lyrics"))?;
        document.characters(&text)?;
        document.end("p")?;
    }
    document.end_document()
}

/// The `CompositeTagHandler` part of `Mp3Parser.parse`: the metadata, the
/// comments' texts, and the tag elements.
fn write_tags(tags: &[Tags], document: &mut Document<'_>, comments: &mut Vec<Vec<u16>>) -> Step {
    let first = |field: fn(&Tags) -> &Option<Vec<u16>>| -> Option<Vec<u16>> {
        tags.iter().find_map(|tags| field(tags).clone())
    };
    let title = first(|tags| &tags.title);
    let artist = first(|tags| &tags.artist);
    let album = first(|tags| &tags.album);
    let year = first(|tags| &tags.year);
    let genre = first(|tags| &tags.genre);
    let track = first(|tags| &tags.track_number);
    let disc = first(|tags| &tags.disc);
    let metadata = &mut *document.metadata;
    set(metadata, &["dc:title", "title"], title.as_ref());
    set(
        metadata,
        &["dc:creator", "meta:author", "creator", "Author"],
        artist.as_ref(),
    );
    set(metadata, &["xmpDM:artist"], artist.as_ref());
    set(
        metadata,
        &["xmpDM:albumArtist"],
        first(|tags| &tags.album_artist).as_ref(),
    );
    set(
        metadata,
        &["xmpDM:composer"],
        first(|tags| &tags.composer).as_ref(),
    );
    set(metadata, &["xmpDM:album"], album.as_ref());
    set(
        metadata,
        &["xmpDM:compilation"],
        first(|tags| &tags.compilation).as_ref(),
    );
    set(metadata, &["xmpDM:releaseDate"], year.as_ref());
    set(metadata, &["xmpDM:genre"], genre.as_ref());
    let chosen = tags
        .iter()
        .map(|tags| &tags.comments)
        .find(|comments| !comments.is_empty());
    for comment in chosen.into_iter().flatten() {
        let Some(comment) = comment else {
            return Err(Halt::failed(
                "NullPointerException: a comment frame with an invalid encoding",
            ));
        };
        let mut text = Vec::new();
        if let Some(language) = &comment.language {
            text.extend_from_slice(language);
            text.extend(" - ".encode_utf16());
        }
        if let Some(description) = &comment.description {
            text.extend_from_slice(description);
            text.push(u16::from(b'\n'));
        }
        text.extend_from_slice(&comment.text);
        metadata.add_name("xmpDM:logComment", &String::from_utf16_lossy(&text));
        comments.push(text);
    }
    let mut line = album.unwrap_or_else(|| units("null"));
    if let Some(track) = &track {
        line.extend(", track ".encode_utf16());
        line.extend_from_slice(track);
        set(metadata, &["xmpDM:trackNumber"], Some(track));
    }
    if let Some(disc) = &disc {
        line.extend(", disc ".encode_utf16());
        line.extend_from_slice(disc);
        set(metadata, &["xmpDM:discNumber"], Some(disc));
    }
    element(document, "h1", title.as_deref().unwrap_or_default())?;
    element(document, "p", artist.as_deref().unwrap_or_default())?;
    element(document, "p", &line)?;
    element(document, "p", year.as_deref().unwrap_or_default())?;
    element(document, "p", genre.as_deref().unwrap_or_default())
}

/// `Metadata.set(Property, String)` of a property whose names are `names`:
/// `null` removes them.
fn set(metadata: &mut Metadata, names: &[&str], value: Option<&Vec<u16>>) {
    for name in names {
        match value {
            Some(value) => metadata.set_name(name, &String::from_utf16_lossy(value)),
            None => metadata.remove(name),
        }
    }
}

/// `XHTMLContentHandler.element(name, value)`: nothing for an empty value.
fn element(document: &mut Document<'_>, name: &str, value: &[u16]) -> Step {
    if value.is_empty() {
        return Ok(());
    }
    document.start(name)?;
    document.characters(value)?;
    document.end(name)
}

/// A string's UTF-16 units.
fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}
