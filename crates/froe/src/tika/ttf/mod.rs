//! Tika 1.28.5's `font.TrueTypeParser` over fontbox 2.0.35's `TTFParser`:
//! a TrueType font's header and naming metadata, and an empty body.
//!
//! `TTFParser.parse(InputStream)` reads the whole font, the table
//! directory (tables past the end of the file are skipped, empty ones but
//! `glyf` dropped, a repeated tag keeps its last entry), then every table
//! (`parseTables`) — any read that runs out of data or meets an invalid
//! value fails the parse — and requires `head`, `hhea`, `maxp`, `post`,
//! `loca` and `glyf` (a `CFF ` table is not supported), `name`, `hmtx` and
//! `cmap`. Tika then sets the dates and version of `head` and, record by
//! record, the family, subfamily, full, PostScript, copyright and trademark
//! names.

mod cmap;
mod data;
mod font;
mod gsub;

use std::collections::HashMap;

use super::javanum::float_to_string;
use super::javatime::format_iso;
use super::metadata::{Metadata, Property, TITLE};
use super::sink::{Document, Halt, Step};
use super::{ExtractionError, Options};
use data::{Data, fail};
use font::{Entry, Font};

/// The text the image's Tika writes for a TrueType font: `content` parsed
/// as `media_type` (`application/x-font-ttf`) by `TrueTypeParser`, as
/// [`super::parse`] does.
///
/// # Errors
///
/// As [`super::parse`].
pub fn parse_ttf(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<String, ExtractionError> {
    super::embedded::parse_leaf(
        content,
        media_type,
        metadata,
        options,
        "org.apache.tika.parser.font.TrueTypeParser",
        parse,
    )
}

/// `TikaCoreProperties.CREATED`.
const CREATED: Property = Property::composite(
    Property::text("dcterms:created"),
    &[
        Property::text("meta:creation-date"),
        Property::text("Creation-Date"),
    ],
);

/// `TikaCoreProperties.MODIFIED`.
const MODIFIED: Property = Property::composite(
    Property::text("dcterms:modified"),
    &[
        Property::text("date"),
        Property::text("meta:save-date"),
        Property::text("Last-Save-Date"),
        Property::text("modified"),
        Property::text("Last-Modified"),
    ],
);

/// Milliseconds from 1904-01-01 to the epoch, negated.
const EPOCH_1904: i64 = -2_082_844_800_000;

/// The leaf parser's `parse`, for `registry::run`.
pub(crate) fn parse(content: &[u8], document: &mut Document<'_>, options: Options<'_>) -> Step {
    document.bytes_read = content.len() as u64;
    let mut data = Data::new(content);
    data.fixed()?;
    let count = data.u16()?;
    data.take(6)?;
    let mut tables = HashMap::new();
    for _ in 0..count {
        let tag = data.tag()?;
        data.u32()?;
        let offset = data.u32()?;
        let length = data.u32()?;
        if length == 0 && &tag != b"glyf" {
            continue;
        }
        if offset + length <= data.size() {
            tables.insert(tag, Entry { offset, length });
        }
    }
    let mut font = Font::new(data, tables, options);
    let tags: Vec<[u8; 4]> = font.tables.keys().copied().collect();
    for &tag in &tags {
        font.table(tag)?;
    }
    let head = font.head()?;
    for (tag, missing) in [
        (b"hhea", "'hhea' table is mandatory"),
        (b"maxp", "'maxp' table is mandatory"),
        (b"post", "'post' table is mandatory"),
    ] {
        if !font.table(*tag)? {
            return fail(missing);
        }
    }
    let Some(head) = head else {
        return fail("'head' table is mandatory");
    };
    if font.tables.contains_key(b"CFF ") {
        return fail("True Type fonts using CFF outlines are not supported");
    }
    for (tag, missing) in [
        (b"loca", "'loca' table is mandatory"),
        (b"glyf", "'glyf' table is mandatory"),
        (b"name", "'name' table is mandatory"),
        (b"hmtx", "'hmtx' table is mandatory"),
        (b"cmap", "'cmap' table is mandatory"),
    ] {
        if !font.table(*tag)? {
            return fail(missing);
        }
    }
    let records = font.names.take().unwrap_or_default();
    let metadata = &mut *document.metadata;
    metadata.set_name("Content-Type", "application/x-font-ttf");
    let stamp = |seconds: i64| format_iso(EPOCH_1904.wrapping_add(seconds.wrapping_mul(1000)));
    metadata.set(&CREATED, &stamp(head.created));
    metadata.set(&MODIFIED, &stamp(head.modified));
    metadata.set_name("DocVersion", &float_to_string(head.version));
    for name in records {
        let string = match name.string {
            Some(units) => Some(String::from_utf16(&units).map_err(|_| {
                Halt::unsupported("a name with a lone surrogate, which froe's metadata cannot hold")
            })?),
            None => None,
        };
        let key = match name.id {
            1 => "FontFamilyName",
            2 => "FontSubFamilyName",
            4 => "FontName",
            6 => "PSName",
            0 => "Copyright",
            7 => "Trademark",
            _ => continue,
        };
        match &string {
            Some(value) => metadata.set_name(key, value),
            // `set(name, null)` removes the name.
            None => metadata.remove(key),
        }
        if name.id == 4 {
            if let Some(value) = &string {
                metadata.set(&TITLE, value);
            } else {
                metadata.remove("dc:title");
                metadata.remove("title");
            }
        }
    }
    document.end_document()
}
