//! What `Mp3Parser` reads after the ID3 v2 tags: the MPEG audio frame search
//! (`MpegStream.nextFrame`), and in the last 10 368 bytes the Lyrics3 v2
//! block (`LyricsHandler`) and the ID3 v1 tag (`ID3v1Handler`).

use super::id3v2::GENRES;
use super::stream::Pushback;
use super::{Comment, Failure, Tags, decode};
use crate::tika::Options;
use crate::tika::jlang::parse_int;

/// `MpegStream.nextFrame`: whether the rest of the stream holds a frame
/// sync byte followed by a valid MPEG audio header. Without one the whole
/// input has been read.
pub(super) fn has_audio_frame(stream: &mut Pushback<'_>) -> Result<bool, Failure> {
    let mut end = false;
    let next_byte = |stream: &mut Pushback<'_>, end: &mut bool| -> i32 {
        if *end {
            return 0;
        }
        if let Some(byte) = stream.read() {
            i32::from(byte)
        } else {
            *end = true;
            0
        }
    };
    loop {
        // `findFrameSyncByte`.
        loop {
            let byte = next_byte(stream, &mut end);
            if end {
                return Ok(false);
            }
            if byte == 0xFF {
                break;
            }
        }
        let header = [
            next_byte(stream, &mut end),
            next_byte(stream, &mut end),
            next_byte(stream, &mut end),
        ];
        if end {
            return Ok(false);
        }
        if is_valid_header(header) {
            return Ok(true);
        }
        stream.unread(&header)?;
    }
}

/// `MpegStream.createHeader` answering a frame.
fn is_valid_header(header: [i32; 3]) -> bool {
    let value = (header[0] << 16) | (header[1] << 8) | header[2];
    let bits = |from: i32, to: i32| (value >> from) & ((1 << (to - from + 1)) - 1);
    bits(21, 23) == 7
        && bits(19, 20) != 1
        && bits(17, 18) != 0
        && !matches!(bits(12, 15), 0 | 15)
        && bits(10, 11) != 3
}

/// What `LyricsHandler` found.
pub(super) struct Lyrics {
    /// The ID3 v1 tag, when the tail is at least 128 bytes.
    pub(super) id3v1: Option<Tags>,
    /// The `LYR` field's text.
    pub(super) text: Option<Vec<u16>>,
}

/// `new LyricsHandler(tail)`.
pub(super) fn lyrics(tail: &[u8], options: Options<'_>) -> Result<Lyrics, Failure> {
    let mut lyrics = Lyrics {
        id3v1: None,
        text: None,
    };
    if tail.len() < 128 {
        return Ok(lyrics);
    }
    let id3v1 = id3v1(&tail[tail.len() - 128..], options)?;
    let found = id3v1.present;
    lyrics.id3v1 = Some(id3v1);
    if tail.len() < 137 {
        return Ok(lyrics);
    }
    let mut look_at = tail.len() - 9;
    if found {
        look_at -= 128;
    }
    if &tail[look_at..look_at + 9] != b"LYRICS200" {
        return Ok(lyrics);
    }
    let out_of_bounds = || {
        Failure::Failed("StringIndexOutOfBoundsException: a Lyrics3 block out of bounds".to_owned())
    };
    let number_format =
        || Failure::Failed("NumberFormatException: a Lyrics3 size that is not a number".to_owned());
    let size_start = look_at.checked_sub(6).ok_or_else(out_of_bounds)?;
    let size_text = decode(options, "UTF-8", &tail[size_start..look_at])?;
    let length = i64::from(parse_int(&size_text).ok_or_else(number_format)?);
    // `new String(tagData, lookat - length + 5, length - 11, US_ASCII)`.
    let start = i64::try_from(look_at).unwrap_or(i64::MAX) - length + 5;
    let count = length - 11;
    let total = i64::try_from(tail.len()).unwrap_or(i64::MAX);
    if start < 0 || count < 0 || start > total - count {
        return Err(out_of_bounds());
    }
    let start = usize::try_from(start).map_err(|_| out_of_bounds())?;
    let count = usize::try_from(count).map_err(|_| out_of_bounds())?;
    let fields = decode(options, "US-ASCII", &tail[start..start + count])?;
    let mut position = 0;
    while fields.len() >= 9 && position < fields.len() - 8 {
        let name = &fields[position..position + 3];
        let field_length =
            parse_int(&fields[position + 3..position + 8]).ok_or_else(number_format)?;
        let Ok(field_length) = usize::try_from(field_length) else {
            break;
        };
        if field_length < 1 || field_length > fields.len() {
            break;
        }
        let start = position + 8;
        let end = start + field_length;
        if name == [u16::from(b'L'), u16::from(b'Y'), u16::from(b'R')] {
            lyrics.text = Some(fields.get(start..end).ok_or_else(out_of_bounds)?.to_vec());
        }
        position = end;
    }
    Ok(lyrics)
}

/// `new ID3v1Handler(last128)`.
fn id3v1(tag: &[u8], options: Options<'_>) -> Result<Tags, Failure> {
    let mut tags = Tags::default();
    if &tag[..3] != b"TAG" {
        return Ok(tags);
    }
    tags.present = true;
    tags.title = Some(field(tag, 3, 33, options)?);
    tags.artist = Some(field(tag, 33, 63, options)?);
    tags.album = Some(field(tag, 63, 93, options)?);
    tags.year = Some(field(tag, 93, 97, options)?);
    let comment = field(tag, 97, 127, options)?;
    tags.comments.push(Some(Comment {
        language: None,
        description: None,
        text: comment,
    }));
    let genre = usize::from(tag[127]).min(GENRES.len() - 1);
    tags.genre = Some(GENRES[genre].encode_utf16().collect());
    if tag[125] == 0 && tag[126] != 0 {
        tags.track_number = Some(tag[126].to_string().encode_utf16().collect());
    }
    Ok(tags)
}

/// `ID3v1Handler.getString`: up to the first zero, trimmed of bytes that
/// compare, as Java's signed bytes, at most `' '` — every byte from 0x80
/// on included.
fn field(tag: &[u8], start: usize, end: usize, options: Options<'_>) -> Result<Vec<u16>, Failure> {
    let mut end = tag[start..end]
        .iter()
        .position(|&byte| byte == 0)
        .map_or(end, |zero| start + zero);
    let mut start = start;
    let blank = |byte: u8| byte.cast_signed() <= b' '.cast_signed();
    while start < end && blank(tag[end - 1]) {
        end -= 1;
    }
    while start < end && blank(tag[start]) {
        start += 1;
    }
    decode(options, "ISO-8859-1", &tag[start..end])
}
