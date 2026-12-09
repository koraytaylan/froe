//! The `read` methods of `FontBox`'s TrueType tables: what each reads and
//! where it throws, keeping only the values the `PDFont` port uses.

use super::Loader;
use super::names::MAC_GLYPH_NAMES;
use super::stream::DataStream;
use crate::tika::pdf::cos::{PdfError, PdfResult};
use crate::tika::pdf::font::java::float_equals;

/// `HeaderTable` (`head`): the values the port reads.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Header {
    /// `unitsPerEm`.
    pub(crate) units_per_em: i32,
    /// `xMin`.
    pub(crate) x_min: i16,
    /// `yMin`.
    pub(crate) y_min: i16,
    /// `xMax`.
    pub(crate) x_max: i16,
    /// `yMax`.
    pub(crate) y_max: i16,
    /// `indexToLocFormat`.
    pub(crate) index_to_location_format: i16,
}

/// `HeaderTable.read`.
pub(super) fn read_header(data: &mut DataStream<'_>) -> PdfResult<Header> {
    data.read_32_fixed()?;
    data.read_32_fixed()?;
    data.read_unsigned_int()?;
    data.read_unsigned_int()?;
    data.read_unsigned_short()?;
    let units_per_em = data.read_unsigned_short()?;
    data.skip_long()?;
    data.skip_long()?;
    let x_min = data.read_signed_short()?;
    let y_min = data.read_signed_short()?;
    let x_max = data.read_signed_short()?;
    let y_max = data.read_signed_short()?;
    data.read_unsigned_short()?;
    data.read_unsigned_short()?;
    data.read_signed_short()?;
    let index_to_location_format = data.read_signed_short()?;
    data.read_signed_short()?;
    Ok(Header {
        units_per_em,
        x_min,
        y_min,
        x_max,
        y_max,
        index_to_location_format,
    })
}

/// `HorizontalHeaderTable.read` and `VerticalHeaderTable.read` (the same
/// layout): the metrics count, the last field.
pub(super) fn read_metrics_header(data: &mut DataStream<'_>) -> PdfResult<i32> {
    data.read_32_fixed()?;
    for _ in 0..15 {
        data.read_signed_short()?;
    }
    data.read_unsigned_short()
}

/// `MaximumProfileTable.read`: `numGlyphs`.
pub(super) fn read_maximum_profile(data: &mut DataStream<'_>) -> PdfResult<i32> {
    let version = data.read_32_fixed()?;
    let glyphs = data.read_unsigned_short()?;
    if version >= 1.0 {
        for _ in 0..13 {
            data.read_unsigned_short()?;
        }
    }
    Ok(glyphs)
}

/// `HorizontalMetricsTable.read`: the advance widths.
pub(super) fn read_horizontal_metrics(loader: &mut Loader<'_>) -> PdfResult<Vec<i32>> {
    let Some(metrics) = loader.horizontal_header()? else {
        return Err(PdfError::Io("Could not get hmtx table".to_owned()));
    };
    let glyphs = loader.number_of_glyphs()?;
    let length = loader.length("hmtx");
    let mut data = loader.stream("hmtx");
    let mut advances = Vec::with_capacity(metrics as usize);
    let mut bytes_read = 0_i64;
    for _ in 0..metrics {
        advances.push(data.read_unsigned_short()?);
        data.read_signed_short()?;
        bytes_read += 4;
    }
    let mut others = glyphs - metrics;
    if others < 0 {
        others = glyphs;
    }
    if bytes_read < length {
        for _ in 0..others {
            if bytes_read < length {
                data.read_signed_short()?;
                bytes_read += 2;
            }
        }
    }
    Ok(advances)
}

/// `VerticalMetricsTable.read`.
pub(super) fn read_vertical_metrics(loader: &mut Loader<'_>) -> PdfResult<()> {
    let Some(metrics) = loader.vertical_header()? else {
        return Err(PdfError::Io("Could not get vhea table".to_owned()));
    };
    let glyphs = loader.number_of_glyphs()?;
    let length = loader.length("vmtx");
    let mut data = loader.stream("vmtx");
    let mut bytes_read = 0_i64;
    for _ in 0..metrics {
        data.read_unsigned_short()?;
        data.read_signed_short()?;
        bytes_read += 4;
    }
    if bytes_read < length {
        let mut others = glyphs - metrics;
        if others < 0 {
            others = glyphs;
        }
        for _ in 0..others {
            if bytes_read < length {
                data.read_signed_short()?;
                bytes_read += 2;
            }
        }
    }
    Ok(())
}

/// `IndexToLocationTable.read`.
pub(super) fn read_index_to_location(loader: &mut Loader<'_>) -> PdfResult<()> {
    let Some(header) = loader.header()? else {
        return Err(PdfError::Io("Could not get head table".to_owned()));
    };
    let glyphs = loader.number_of_glyphs()?;
    let mut data = loader.stream("loca");
    let mut first = [0_i64; 2];
    for index in 0..=glyphs {
        let offset = match header.index_to_location_format {
            0 => i64::from(data.read_unsigned_short()?) * 2,
            1 => data.read_unsigned_int()?,
            _ => {
                return Err(PdfError::Io(
                    "Error:TTF.loca unknown offset format.".to_owned(),
                ));
            }
        };
        if index < 2 {
            first[index as usize] = offset;
        }
    }
    if glyphs == 1 && first == [0, 0] {
        return Err(PdfError::Io("The font has no glyphs".to_owned()));
    }
    Ok(())
}

/// `GlyphTable.read`: no bytes, but the tables it refers to.
pub(super) fn read_glyph_table(loader: &mut Loader<'_>) -> PdfResult<()> {
    loader.index_to_location()?;
    loader.number_of_glyphs()?;
    loader.horizontal_metrics()?;
    loader.maximum_profile()?;
    Ok(())
}

/// The fixed part of `PostScriptTable.read`.
fn read_post_script_header(data: &mut DataStream<'_>) -> PdfResult<f32> {
    let format = data.read_32_fixed()?;
    data.read_32_fixed()?;
    data.read_signed_short()?;
    data.read_signed_short()?;
    for _ in 0..5 {
        data.read_unsigned_int()?;
    }
    Ok(format)
}

/// `PostScriptTable.read`: the glyph names, `None` where the table has
/// none (formats 3 and unknown); an entry is `None` where format 2.5
/// leaves it `null`.
pub(super) fn read_post_script(loader: &mut Loader<'_>) -> PdfResult<Option<Vec<Option<String>>>> {
    let mut data = loader.stream("post");
    let format = read_post_script_header(&mut data)?;
    if data.position() == data.size() {
        return Ok(None);
    }
    if float_equals(format, 1.0) {
        return Ok(Some(
            MAC_GLYPH_NAMES
                .iter()
                .map(|name| Some((*name).to_owned()))
                .collect(),
        ));
    }
    if float_equals(format, 2.0) {
        return read_post_script_format_2(&mut data).map(Some);
    }
    if float_equals(format, 2.5) {
        let glyphs = loader.number_of_glyphs()?;
        let mut names = Vec::with_capacity(glyphs as usize);
        for index in 0..glyphs {
            let offset = data.read_signed_byte();
            let name_index = index + 1 + offset;
            names.push(
                usize::try_from(name_index)
                    .ok()
                    .and_then(|name_index| MAC_GLYPH_NAMES.get(name_index))
                    .map(|name| (*name).to_owned()),
            );
        }
        return Ok(Some(names));
    }
    Ok(None)
}

/// Format 2 of `PostScriptTable.read`.
fn read_post_script_format_2(data: &mut DataStream<'_>) -> PdfResult<Vec<Option<String>>> {
    let glyphs = data.read_unsigned_short()?;
    let mut indices = Vec::with_capacity(glyphs as usize);
    let mut max_index = i32::MIN;
    for _ in 0..glyphs {
        let index = data.read_unsigned_short()?;
        indices.push(index);
        if index <= 32767 {
            max_index = max_index.max(index);
        }
    }
    let mut extra = Vec::new();
    if max_index >= 258 {
        let count = (max_index - 258 + 1) as usize;
        while extra.len() < count {
            let characters = data.read_unsigned_byte()? as usize;
            match data.read_bytes(characters) {
                Ok(bytes) => extra.push(bytes.iter().map(|&byte| char::from(byte)).collect()),
                Err(_) => extra.resize(count, ".notdef".to_owned()),
            }
        }
    }
    Ok(indices
        .into_iter()
        .map(|index| {
            Some(if index < 258 {
                MAC_GLYPH_NAMES[index as usize].to_owned()
            } else if index <= 32767 {
                extra[(index - 258) as usize].clone()
            } else {
                ".undefined".to_owned()
            })
        })
        .collect())
}

/// `NamingTable.read`: the reads and seeks; the strings are decoded with
/// charsets that never throw, and nothing the port answers uses them.
pub(super) fn read_naming(loader: &Loader<'_>) -> PdfResult<()> {
    let length = loader.length("name");
    let offset = loader.offset("name");
    let mut data = loader.stream("name");
    data.read_unsigned_short()?;
    let count = data.read_unsigned_short()?;
    data.read_unsigned_short()?;
    let mut records = Vec::with_capacity(count as usize);
    for _ in 0..count {
        for _ in 0..4 {
            data.read_unsigned_short()?;
        }
        let string_length = data.read_unsigned_short()?;
        let string_offset = data.read_unsigned_short()?;
        records.push((string_length, string_offset));
    }
    for (string_length, string_offset) in records {
        if i64::from(string_offset) > length {
            continue;
        }
        data.seek(offset + 6 + i64::from(count) * 12 + i64::from(string_offset))?;
        data.read_bytes(string_length as usize)?;
    }
    Ok(())
}

/// `OS2WindowsMetricsTable.read`: an `EOFException` in the later fields
/// ends the table quietly; other ends of data throw.
pub(super) fn read_os2(data: &mut DataStream<'_>) -> PdfResult<()> {
    let version = data.read_unsigned_short()?;
    for _ in 0..15 {
        data.read_signed_short()?;
    }
    data.read_bytes(10)?;
    for _ in 0..4 {
        data.read_unsigned_int()?;
    }
    data.read_bytes(4)?;
    for _ in 0..3 {
        data.read_unsigned_short()?;
    }
    let mut optional =
        |count: usize| -> bool { (0..count).all(|_| data.read_unsigned_short().is_ok()) };
    if !optional(5) {
        return Ok(());
    }
    if version >= 1 && !optional(4) {
        return Ok(());
    }
    if version >= 2 {
        optional(5);
    }
    Ok(())
}

/// The most kerning subtables the port lets Java allocate: more could
/// exhaust the image's heap, an `OutOfMemoryError` the port cannot place.
const MAXIMUM_KERNING_SUBTABLES: i32 = 1 << 20;

/// `KerningTable.read` and `KerningSubtable.read`.
pub(super) fn read_kerning(data: &mut DataStream<'_>) -> PdfResult<()> {
    let mut version = data.read_unsigned_short()?;
    if version != 0 {
        version = (version << 16) | data.read_unsigned_short()?;
    }
    let subtables = match version {
        0 => data.read_unsigned_short()?,
        1 => data.read_unsigned_int()? as i32,
        _ => 0,
    };
    if subtables > MAXIMUM_KERNING_SUBTABLES {
        return Err(PdfError::Undecidable(
            crate::tika::Undecidable::Heap,
            "a kern table with too many subtables".to_owned(),
        ));
    }
    for _ in 0..subtables.max(0) {
        if version == 0 {
            read_kerning_subtable(data)?;
        }
    }
    Ok(())
}

/// `KerningSubtable.readSubtable0`: it does not skip to the subtable's
/// end, so the next subtable starts where this one stopped reading.
fn read_kerning_subtable(data: &mut DataStream<'_>) -> PdfResult<()> {
    if data.read_unsigned_short()? != 0 {
        return Ok(());
    }
    if data.read_unsigned_short()? < 6 {
        return Ok(());
    }
    let coverage = data.read_unsigned_short()?;
    if (coverage & 0xff00) >> 8 == 0 {
        let pairs = data.read_unsigned_short()?;
        for _ in 0..3 {
            data.read_unsigned_short()?;
        }
        for _ in 0..pairs * 3 {
            data.read_unsigned_short()?;
        }
    }
    Ok(())
}

/// `VerticalOriginTable.read`.
pub(super) fn read_vertical_origin(data: &mut DataStream<'_>) -> PdfResult<()> {
    data.read_32_fixed()?;
    data.read_signed_short()?;
    let count = data.read_unsigned_short()?;
    for _ in 0..count * 2 {
        data.read_unsigned_short()?;
    }
    Ok(())
}
