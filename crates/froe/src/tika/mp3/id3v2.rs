//! ID3 v2 tags as Tika 1.28.5 reads them: `ID3v2Frame` (the tag header,
//! the extended header, the tag data), its `RawTagIterator` and `RawTag`
//! (the frames), and `ID3v22Handler`, `ID3v23Handler` and `ID3v24Handler`
//! (which frames become which field), with `getTagString`, `getComment` and
//! `extractGenre`.
//!
//! Quirks kept: bit 0x02 of the flags — not 0x40 — announces an extended
//! header, and a flags byte read at the end of the stream (-1) has it set;
//! frame sizes are plain big-endian integers in every version; a tag
//! shorter than its declared size is padded with zeros; a frame header that
//! runs past the tag's data throws; a comment's description, in the
//! double-byte encodings, keeps one byte of its terminator when three zero
//! bytes follow it.

use super::stream::Pushback;
use super::{Comment, Failure, Tags, decode};
use crate::tika::Options;
use crate::tika::jlang::{index_of, parse_int, trim};

/// `ID3v2Frame.MAX_RECORD_SIZE`.
const MAX_RECORD_SIZE: i64 = 1_000_000;

/// `ID3Tags.GENRES`: the ID3 v1 genres and the empty sentinel.
pub(super) const GENRES: [&str; 127] = [
    "Blues",
    "Classic Rock",
    "Country",
    "Dance",
    "Disco",
    "Funk",
    "Grunge",
    "Hip-Hop",
    "Jazz",
    "Metal",
    "New Age",
    "Oldies",
    "Other",
    "Pop",
    "R&B",
    "Rap",
    "Reggae",
    "Rock",
    "Techno",
    "Industrial",
    "Alternative",
    "Ska",
    "Death Metal",
    "Pranks",
    "Soundtrack",
    "Euro-Techno",
    "Ambient",
    "Trip-Hop",
    "Vocal",
    "Jazz+Funk",
    "Fusion",
    "Trance",
    "Classical",
    "Instrumental",
    "Acid",
    "House",
    "Game",
    "Sound Clip",
    "Gospel",
    "Noise",
    "AlternRock",
    "Bass",
    "Soul",
    "Punk",
    "Space",
    "Meditative",
    "Instrumental Pop",
    "Instrumental Rock",
    "Ethnic",
    "Gothic",
    "Darkwave",
    "Techno-Industrial",
    "Electronic",
    "Pop-Folk",
    "Eurodance",
    "Dream",
    "Southern Rock",
    "Comedy",
    "Cult",
    "Gangsta",
    "Top 40",
    "Christian Rap",
    "Pop/Funk",
    "Jungle",
    "Native American",
    "Cabaret",
    "New Wave",
    "Psychadelic",
    "Rave",
    "Showtunes",
    "Trailer",
    "Lo-Fi",
    "Tribal",
    "Acid Punk",
    "Acid Jazz",
    "Polka",
    "Retro",
    "Musical",
    "Rock & Roll",
    "Hard Rock",
    "Folk",
    "Folk-Rock",
    "National Folk",
    "Swing",
    "Fast Fusion",
    "Bebob",
    "Latin",
    "Revival",
    "Celtic",
    "Bluegrass",
    "Avantgarde",
    "Gothic Rock",
    "Progressive Rock",
    "Psychedelic Rock",
    "Symphonic Rock",
    "Slow Rock",
    "Big Band",
    "Chorus",
    "Easy Listening",
    "Acoustic",
    "Humour",
    "Speech",
    "Chanson",
    "Opera",
    "Chamber Music",
    "Sonata",
    "Symphony",
    "Booty Bass",
    "Primus",
    "Porn Groove",
    "Satire",
    "Slow Jam",
    "Club",
    "Tango",
    "Samba",
    "Folklore",
    "Ballad",
    "Power Ballad",
    "Rhythmic Soul",
    "Freestyle",
    "Duet",
    "Punk Rock",
    "Drum Solo",
    "A capella",
    "Euro-House",
    "Dance Hall",
    "",
];

/// `ID3v2Frame.encodings`: the charset of each encoding byte, and whether
/// it is double-byte.
const ENCODINGS: [(&str, bool); 4] = [
    ("ISO-8859-1", false),
    ("UTF-16", true),
    ("UTF-16BE", true),
    ("UTF-8", false),
];

/// An `ID3v2Frame`: its major version and its data.
pub(super) struct Frame {
    /// The major version (2, 3 and 4 have handlers).
    pub(super) major: i32,
    data: Vec<u8>,
}

/// `ID3v2Frame.createFrameIfPresent`: the next tag, or `None` after
/// pushing back what was read (a -1 pushed back as 0xFF).
pub(super) fn next_frame(stream: &mut Pushback<'_>) -> Result<Option<Frame>, Failure> {
    let h1 = stream.read_int();
    let h2 = stream.read_int();
    let h3 = stream.read_int();
    if (h1, h2, h3) != (i32::from(b'I'), i32::from(b'D'), i32::from(b'3')) {
        stream.unread(&[h1, h2, h3])?;
        return Ok(None);
    }
    let major = stream.read_int();
    let minor = stream.read_int();
    if major == -1 || minor == -1 {
        stream.unread(&[h1, h2, h3, major, minor])?;
        return Ok(None);
    }
    let flags = stream.read_int();
    let length = seven_bit_int(&read_fully(stream, 4, true)?);
    if flags & 0x02 == 0x02 {
        let size = int(&read_fully(stream, 4, true)?, 0);
        read_fully(stream, i64::from(size), true)?;
    }
    let data = read_fully(stream, i64::from(length), false)?;
    Ok(Some(Frame { major, data }))
}

/// `ID3v2Frame.readFully(inp, length, shortDataIsFatal)`: a short read is
/// padded with zeros, or throws.
fn read_fully(stream: &mut Pushback<'_>, length: i64, fatal: bool) -> Result<Vec<u8>, Failure> {
    if length > MAX_RECORD_SIZE {
        return Err(Failure::Failed(format!(
            "IOException: Record size ({length} bytes) is larger than the allowed record size: \
             {MAX_RECORD_SIZE}"
        )));
    }
    let Ok(length) = usize::try_from(length) else {
        return Err(Failure::Failed(format!(
            "NegativeArraySizeException: {length}"
        )));
    };
    let mut bytes = stream.read_up_to(length);
    if bytes.len() < length {
        if fatal {
            return Err(Failure::Failed(format!(
                "IOException: Tried to read {length} bytes, but only {} bytes present",
                bytes.len()
            )));
        }
        bytes.resize(length, 0);
    }
    Ok(bytes)
}

/// `getInt`: a big-endian `int`.
fn int(data: &[u8], offset: usize) -> i32 {
    i32::from_be_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

/// `get7BitsInt`.
fn seven_bit_int(data: &[u8]) -> i32 {
    data.iter()
        .fold(0, |value, &byte| (value << 7) + i32::from(byte & 0x7F))
}

/// The frame layout of a version: name, size and flag lengths.
struct Layout {
    name: usize,
    size: usize,
    flags: usize,
}

/// One `RawTag`: its name and data.
struct RawTag<'a> {
    name: &'a [u8],
    data: &'a [u8],
}

/// `RawTagIterator`: the frames of `data`, up to the end or a zero byte
/// where a frame would start. A header past the data throws.
fn raw_tags<'a>(data: &'a [u8], layout: &Layout) -> Result<Vec<RawTag<'a>>, Failure> {
    let mut tags = Vec::new();
    let mut offset = 0;
    while offset < data.len() && data[offset] != 0 {
        let header = layout.name + layout.size + layout.flags;
        if offset + header > data.len() {
            return Err(Failure::Failed(
                "ArrayIndexOutOfBoundsException: a frame header past the tag".to_owned(),
            ));
        }
        let name = &data[offset..offset + layout.name];
        let at = offset + layout.name;
        let raw_size = if layout.size == 3 {
            (i32::from(data[at]) << 16) + (i32::from(data[at + 1]) << 8) + i32::from(data[at + 2])
        } else {
            int(data, at)
        };
        let copy_from = offset + header;
        let available = i32::try_from(data.len() - copy_from).unwrap_or(i32::MAX);
        let size = usize::try_from(raw_size.min(available).max(0)).unwrap_or(0);
        tags.push(RawTag {
            name,
            data: &data[copy_from..copy_from + size],
        });
        offset += header + size;
    }
    Ok(tags)
}

/// The fields one version's handler reads from its frames.
pub(super) fn handler(frame: &Frame, options: Options<'_>) -> Result<Option<Tags>, Failure> {
    let (layout, names): (Layout, [&[u8]; 12]) = match frame.major {
        2 => (
            Layout {
                name: 3,
                size: 3,
                flags: 0,
            },
            [
                b"TT2", b"TP1", b"TP2", b"TAL", b"TYE", b"", b"TCM", b"COM", b"TRK", b"TPA", b"",
                b"TCO",
            ],
        ),
        3 | 4 => (
            Layout {
                name: 4,
                size: 4,
                flags: 2,
            },
            [
                b"TIT2",
                b"TPE1",
                b"TPE2",
                b"TALB",
                b"TYER",
                if frame.major == 4 { b"TDRC" } else { b"" },
                b"TCOM",
                b"COMM",
                b"TRCK",
                b"TPOS",
                b"TCMP",
                b"TCON",
            ],
        ),
        _ => return Ok(None),
    };
    let mut tags = Tags::default();
    for tag in raw_tags(&frame.data, &layout)? {
        let Some(field) = names
            .iter()
            .position(|name| !name.is_empty() && *name == tag.name)
        else {
            continue;
        };
        if field == 7 {
            tags.comments.push(comment(tag.data, options)?);
            continue;
        }
        if field == 5 && tags.year.is_some() {
            continue;
        }
        let value = tag_string(tag.data, options)?;
        let slot = match field {
            0 => &mut tags.title,
            1 => &mut tags.artist,
            2 => &mut tags.album_artist,
            3 => &mut tags.album,
            4 | 5 => &mut tags.year,
            6 => &mut tags.composer,
            8 => &mut tags.track_number,
            9 => &mut tags.disc,
            10 => &mut tags.compilation,
            _ => {
                tags.genre = extract_genre(&value)?;
                continue;
            }
        };
        *slot = Some(value);
    }
    tags.present = true;
    Ok(Some(tags))
}

/// `ID3v2Frame.getTagString(data, 0, data.length)`.
fn tag_string(data: &[u8], options: Options<'_>) -> Result<Vec<u16>, Failure> {
    if data.is_empty() || (data.len() == 1 && data[0] == 0) {
        return Ok(Vec::new());
    }
    let (mut bytes, (charset, double)) = match data[0] {
        flag @ 0..=3 => (&data[1..], ENCODINGS[usize::from(flag)]),
        _ => (data, ENCODINGS[0]),
    };
    if double {
        while bytes.len() >= 2 && bytes[bytes.len() - 1] == 0 && bytes[bytes.len() - 2] == 0 {
            bytes = &bytes[..bytes.len() - 2];
        }
    } else {
        while bytes.last() == Some(&0) {
            bytes = &bytes[..bytes.len() - 1];
        }
    }
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    // TIKA-1024: a naked byte-order mark is the empty string.
    if charset == "UTF-16" && (bytes == [0xFF, 0xFE] || bytes == [0xFE, 0xFF]) {
        return Ok(Vec::new());
    }
    decode(options, charset, bytes)
}

/// `ID3v2Frame.getComment(data, 0, data.length)`: `None` for an invalid
/// encoding byte (Java's `null`).
fn comment(data: &[u8], options: Options<'_>) -> Result<Option<Comment>, Failure> {
    let Some(&flag) = data.first() else {
        return Err(Failure::Failed(
            "ArrayIndexOutOfBoundsException: an empty comment frame".to_owned(),
        ));
    };
    if flag > 3 {
        return Ok(None);
    }
    let (charset, double) = ENCODINGS[usize::from(flag)];
    if data.len() < 4 {
        return Err(Failure::Failed(
            "StringIndexOutOfBoundsException: a comment frame without a language".to_owned(),
        ));
    }
    let language = decode(options, "ISO-8859-1", &data[1..4])?;
    let start = 4;
    let mut description = None;
    let mut text_start = None;
    let mut index = start;
    while index < data.len() {
        if double && data[index] == 0 {
            let Some(&next) = data.get(index + 1) else {
                return Err(Failure::Failed(
                    "ArrayIndexOutOfBoundsException: a comment ending in one zero byte".to_owned(),
                ));
            };
            if next == 0 {
                let mut end = index;
                if index + 2 < data.len() && data[index + 2] == 0 {
                    end += 1;
                }
                text_start = Some(end + 2);
                description = Some(decode(options, charset, &data[start..end])?);
                break;
            }
        }
        if !double && data[index] == 0 {
            text_start = Some(index + 1);
            description = Some(decode(options, charset, &data[start..index])?);
            break;
        }
        index += 1;
    }
    let text = decode(options, charset, &data[text_start.unwrap_or(start)..])?;
    Ok(Some(Comment {
        language: Some(language),
        description,
        text,
    }))
}

/// `ID3v22Handler.extractGenre`; `None` for Java's `null`.
fn extract_genre(raw: &[u16]) -> Result<Option<Vec<u16>>, Failure> {
    let open = index_of(raw, b'(');
    let close = index_of(raw, b')');
    match (open, close) {
        (None, None) => Ok(Some(raw.to_vec())),
        // `substring(0, -1)`.
        (None, Some(_)) => Err(Failure::Failed(
            "StringIndexOutOfBoundsException: a genre with ')' and no '('".to_owned(),
        )),
        (Some(open), Some(close)) if open < close => {
            let genre = trim(&raw[..open]).to_vec();
            let id = parse_int(&raw[open + 1..close]);
            Ok(Some(
                match id
                    .and_then(|id| usize::try_from(id).ok())
                    .and_then(|id| GENRES.get(id))
                {
                    Some(name) => name.encode_utf16().collect(),
                    None => genre,
                },
            ))
        }
        _ => Ok(None),
    }
}
