//! Tika 1.28.5's `dbf.DBFParser` (`DBFReader`, `DBFFileHeader`,
//! `DBFColumnHeader`, `DBFCell`, `DBFRow`): a dBASE table as an XHTML
//! table.
//!
//! The header's code page byte is not read. The column names and character
//! cells are ISO-8859-1 unless the first ten rows hold more than 20 bytes
//! of character data: then `getCharset` reads them with POI's `IOUtils`
//! (`DBFParser.getCharset`, line 139), absent from the image, so every
//! such parse throws `NoClassDefFoundError: org/apache/poi/util/IOUtils`
//! before the body starts (before the `Icu4jEncodingDetector` it would
//! construct, which needs the absent ICU4J too).
//! Other cells are US-ASCII, dates (`D`) `MM/DD/YYYY` when all three
//! parts parse as `int`s, date-times (`T`) the Julian day as
//! `yyyy-MM-dd'T'00:00:00'Z'` in the hybrid calendar.

use super::javanum::parse_int;
use super::javatime::{current_year, date_of_day, format_iso, gregorian_month_start};
use super::metadata::{Metadata, Property};
use super::sink::{Document, Halt, Step};
use super::{ExtractionError, Options};

/// The text the image's Tika writes for a dBASE table: `content` parsed as
/// `media_type` (`application/x-dbf`) by `DBFParser`, as [`super::parse`] does.
///
/// # Errors
///
/// As [`super::parse`].
pub fn parse_dbf(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<super::JavaString, ExtractionError> {
    super::embedded::parse_leaf(
        content,
        media_type,
        metadata,
        options,
        "org.apache.tika.parser.dbf.DBFParser",
        parse,
    )
}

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

/// `ROWS_TO_BUFFER_FOR_CHARSET_DETECTION`.
const BUFFERED_ROWS: usize = 10;

/// A column: `DBFColumnHeader`.
struct Column {
    name: [u8; 11],
    kind: u8,
    length: usize,
}

/// The stream, read as `DBFReader` reads it.
struct Stream<'a> {
    content: &'a [u8],
    position: usize,
    /// Raised once a read asks past the data.
    past_end: std::rc::Rc<std::cell::Cell<bool>>,
}

impl Stream<'_> {
    /// `is.read()`.
    fn read(&mut self) -> Option<u8> {
        let Some(byte) = self.content.get(self.position).copied() else {
            self.past_end.set(true);
            return None;
        };
        self.position += 1;
        Some(byte)
    }

    /// `IOUtils.readFully` / `skipFully`: `n` bytes or `EOFException`.
    fn take(&mut self, n: usize) -> Step<&[u8]> {
        if self.content.len() - self.position < n {
            self.past_end.set(true);
            self.position = self.content.len();
            return Err(Halt::failed("EOFException in DBFFileHeader"));
        }
        self.position += n;
        Ok(&self.content[self.position - n..self.position])
    }

    /// `IOUtils.read(is, bytes)`: up to `n` bytes.
    fn read_up_to(&mut self, n: usize) -> &[u8] {
        if n > self.content.len() - self.position {
            self.past_end.set(true);
        }
        let n = n.min(self.content.len() - self.position);
        self.position += n;
        &self.content[self.position - n..self.position]
    }

    /// `EndianUtils.readIntLE` / `readShortLE`.
    fn little_endian(&mut self, width: usize) -> Step<i64> {
        let Ok(bytes) = self.take(width) else {
            return Err(Halt::failed("BufferUnderrunException in DBFFileHeader"));
        };
        let value = bytes
            .iter()
            .rev()
            .fold(0i64, |value, &byte| value << 8 | i64::from(byte));
        // `readIntLE` is an `int`, `readShortLE` a `short`.
        Ok(if width == 4 {
            i64::from(value as u32 as i32)
        } else {
            i64::from(value as u16 as i16)
        })
    }
}

/// The leaf parser's `parse`, for `registry::run`.
pub(crate) fn parse(content: &[u8], document: &mut Document<'_>, _options: Options<'_>) -> Step {
    let mut stream = Stream {
        content,
        position: 0,
        past_end: std::rc::Rc::clone(&document.input.past_end),
    };
    let (version, modified, columns) = header(&mut stream)?;
    // The first rows, read before the charset is chosen.
    let mut rows: Vec<Vec<Vec<u8>>> = Vec::new();
    let mut pending = next_row(&mut stream, &columns)?;
    while let Some(row) = pending.take() {
        if rows.len() == BUFFERED_ROWS {
            pending = Some(row);
            break;
        }
        rows.push(row);
        pending = next_row(&mut stream, &columns)?;
    }
    let character_bytes: usize = rows
        .iter()
        .flat_map(|row| row.iter().zip(&columns))
        .filter(|(_, column)| column.kind == b'C')
        .map(|(cell, _)| cell.len())
        .sum();
    document.bytes_read = stream.position as u64;
    if character_bytes > 20 {
        return Err(Halt::failed(
            "java.lang.NoClassDefFoundError: org/apache/poi/util/IOUtils",
        ));
    }
    let metadata = &mut *document.metadata;
    metadata.set_name("Content-Type", &version);
    metadata.set(&MODIFIED, &modified);
    metadata.set_name("Content-Encoding", "ISO-8859-1");
    document.start("table")?;
    document.start("thead")?;
    for column in &columns {
        document.start("th")?;
        document.characters(&trimmed(column.name.iter().map(|&byte| u16::from(byte))))?;
        document.end("th")?;
    }
    document.end("thead")?;
    document.start("tbody")?;
    for row in &rows {
        write_row(document, row, &columns)?;
    }
    while let Some(row) = pending {
        write_row(document, &row, &columns)?;
        pending = next_row(&mut stream, &columns)?;
        document.bytes_read = stream.position as u64;
    }
    document.end("tbody")?;
    document.end("table")?;
    document.end_document()
}

/// `DBFFileHeader.parse`: the full MIME type, the last-modified date as
/// Tika formats it, and the columns.
fn header(stream: &mut Stream<'_>) -> Step<(String, String, Vec<Column>)> {
    let first = stream.read();
    let Some(version) = first.and_then(version) else {
        return Err(Halt::failed(
            "TikaException: Unrecognized first byte in DBFFile",
        ));
    };
    let mut date = [0i64; 3];
    for part in &mut date {
        *part = stream.read().map_or(-1, i64::from);
    }
    // The year is 19xx when 20xx would be in the future; the lenient
    // calendar carries any month and day over. Only the metadata value
    // depends on it (and on the clock).
    let year = date[0]
        + if date[0] + 2000 > current_year() {
            1900
        } else {
            2000
        };
    let day = gregorian_month_start(year, date[1] - 1) + date[2] - 1;
    let modified = format_iso(day * 86_400_000);
    stream.little_endian(4)?;
    let header_length = stream.little_endian(2)?;
    let record_length = stream.little_endian(2)?;
    stream.take(20)?;
    let mut columns = Vec::new();
    let mut accounted = 0i64;
    loop {
        let record = stream.take(32)?;
        let kind = record[11];
        if !b"CYDTBIGPFLMN+@O0".contains(&kind) {
            return Err(Halt::failed(
                "IllegalArgumentException: Unrecognized column type",
            ));
        }
        let mut name = [0u8; 11];
        name[..10].copy_from_slice(&record[..10]);
        let length = usize::from(record[16]);
        accounted += i64::from(record[16]);
        columns.push(Column { name, kind, length });
        if accounted >= record_length - 1 {
            break;
        }
    }
    if stream.read() != Some(13) {
        return Err(Halt::failed(
            "TikaException: Expected new line at end of header",
        ));
    }
    let read_so_far = 32 + 32 * columns.len() as i64 + 1;
    let extra = header_length - read_so_far;
    if extra < 0 {
        return Err(Halt::failed(
            "IllegalArgumentException: Bytes to skip must not be negative",
        ));
    }
    stream.take(usize::try_from(extra).unwrap_or(usize::MAX))?;
    Ok((version, modified, columns))
}

/// `DBFReader.Version.getFullMimeString` for a version byte.
fn version(byte: u8) -> Option<String> {
    let (format, kind) = match byte {
        0x02 | 0xFB => ("FoxBASE", ""),
        0x03 => ("FoxBASE_plus", ""),
        0x30 => ("Visual_FoxPro", ""),
        0x31 => ("Visual_FoxPro", "autoincrement"),
        0x32 => ("Visual_FoxPro", "Varchar_or_Varbinary"),
        0x43 => ("dBASE_IV_SQL", "table"),
        0x63 => ("dBASE_IV_SQL", "system"),
        0x83 => ("FoxBASE_plus", "memo"),
        0x8B => ("dBASE_IV", "memo"),
        0xCB => ("dBASE_IV_SQL", "table_with_memo"),
        0xF5 => ("FoxPro_2.x", "memo"),
        0xE5 => ("HiPer-Siz", "SMT_memo"),
        _ => return None,
    };
    Some(if kind.is_empty() {
        format!("application/x-dbf; format={format}")
    } else {
        format!("application/x-dbf; format={format}; type={kind}")
    })
}

/// `DBFReader.next`: a row's cells (the bytes each read), or `None` at the
/// end of the table.
fn next_row(stream: &mut Stream<'_>, columns: &[Column]) -> Step<Option<Vec<Vec<u8>>>> {
    match stream.read() {
        Some(b' ' | b'*') => {}
        // `0x1A` ends the table, as does the end of a truncated file.
        Some(0x1A) | None => return Ok(None),
        Some(_) => {
            return Err(Halt::failed(
                "TikaException: Expecting space or asterisk at beginning of record",
            ));
        }
    }
    let cells: Vec<Vec<u8>> = columns
        .iter()
        .map(|column| stream.read_up_to(column.length).to_vec())
        .collect();
    Ok(cells.iter().any(|cell| !cell.is_empty()).then_some(cells))
}

/// `writeRow`.
fn write_row(document: &mut Document<'_>, row: &[Vec<u8>], columns: &[Column]) -> Step {
    document.start("tr")?;
    for (cell, column) in row.iter().zip(columns) {
        document.start("td")?;
        document.characters(&cell_string(cell, column.kind))?;
        document.end("td")?;
    }
    document.end("tr")
}

/// `DBFCell.getString`.
fn cell_string(bytes: &[u8], kind: u8) -> Vec<u16> {
    match kind {
        b'C' => trimmed(bytes.iter().map(|&byte| u16::from(byte))),
        b'D' => formatted_date(bytes),
        b'T' => formatted_date_time(bytes),
        _ => trimmed(us_ascii(bytes)),
    }
}

/// `new String(bytes, US_ASCII)`: above 0x7F is U+FFFD.
fn us_ascii(bytes: &[u8]) -> impl Iterator<Item = u16> + '_ {
    bytes.iter().map(|&byte| {
        if byte.is_ascii() {
            u16::from(byte)
        } else {
            0xFFFD
        }
    })
}

/// `String.trim` of the units.
fn trimmed(units: impl Iterator<Item = u16>) -> Vec<u16> {
    let units: Vec<u16> = units.collect();
    let start = units
        .iter()
        .position(|&unit| unit > 0x20)
        .unwrap_or(units.len());
    let end = units
        .iter()
        .rposition(|&unit| unit > 0x20)
        .map_or(start, |end| end + 1);
    units[start..end.max(start)].to_vec()
}

/// `getFormattedDate`: `MM/DD/YYYY` of `YYYYMMDD` when each part is an
/// `int`, else empty.
fn formatted_date(bytes: &[u8]) -> Vec<u16> {
    if bytes.len() < 8 {
        return Vec::new();
    }
    let part = |range: std::ops::Range<usize>| us_ascii(&bytes[range]).collect::<Vec<u16>>();
    let (year, month, day) = (part(0..4), part(4..6), part(6..8));
    if [&year, &month, &day]
        .iter()
        .any(|text| parse_int(text, 10).is_none())
    {
        return Vec::new();
    }
    let mut out = month;
    out.push(u16::from(b'/'));
    out.extend(day);
    out.push(u16::from(b'/'));
    out.extend(year);
    out
}

/// `getFormattedDateTime`: the little-endian `int` Julian day number as
/// `yyyy-MM-dd'T'HH:mm:ss'Z'` (the time is always midnight: the base is
/// 1 January 4713 BC, 00:00 UTC, and whole days are added); empty when the
/// cell has fewer than eight bytes.
fn formatted_date_time(bytes: &[u8]) -> Vec<u16> {
    if bytes.len() < 8 {
        return Vec::new();
    }
    let julian = i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let date = date_of_day(-2_440_588 + i64::from(julian));
    format!(
        "{:04}-{:02}-{:02}T00:00:00Z",
        date.year_of_era(),
        date.month,
        date.day
    )
    .encode_utf16()
    .collect()
}
