//! fontbox's `TrueTypeFont` and the table readers `TTFParser.parseTables`
//! runs: every table of the directory is read (dependencies on demand), and
//! any read that throws fails the parse. Only what a later read or Tika
//! needs is kept; the rest is checked for the reads that would fail.

use std::collections::HashMap;

use super::data::{Data, OBJECT, array, fail};
use super::{cmap, gsub};
use crate::tika::Options;
use crate::tika::sink::{Halt, Step};

/// A table directory entry.
#[derive(Clone, Copy)]
pub(super) struct Entry {
    pub(super) offset: u64,
    pub(super) length: u64,
}

/// The `head` values that matter.
#[derive(Clone, Copy)]
pub(super) struct Head {
    pub(super) version: f32,
    pub(super) created: i64,
    pub(super) modified: i64,
    index_to_loc_format: i16,
}

/// A name record: its id and its string (`None` for null).
pub(super) struct Name {
    pub(super) id: u32,
    pub(super) string: Option<Vec<u16>>,
}

/// The font as parsed so far.
pub(super) struct Font<'a, 'o> {
    pub(super) data: Data<'a>,
    /// `tables`: the last directory entry of each tag.
    pub(super) tables: HashMap<[u8; 4], Entry>,
    options: Options<'o>,
    head: Option<Head>,
    hhea: Option<u32>,
    vhea: Option<u32>,
    maxp: Option<u32>,
    /// `numberOfGlyphs`, once asked.
    glyphs: Option<u32>,
    pub(super) names: Option<Vec<Name>>,
    /// The tags read (`getInitialized`).
    done: Vec<[u8; 4]>,
}

impl<'a, 'o> Font<'a, 'o> {
    /// A font over `bytes` with its directory.
    pub(super) fn new(
        data: Data<'a>,
        tables: HashMap<[u8; 4], Entry>,
        options: Options<'o>,
    ) -> Self {
        Self {
            data,
            tables,
            options,
            head: None,
            hhea: None,
            vhea: None,
            maxp: None,
            glyphs: None,
            names: None,
            done: Vec::new(),
        }
    }

    /// `getTable(tag)` for its side effect: reads the table unless read;
    /// whether the font has it.
    pub(super) fn table(&mut self, tag: [u8; 4]) -> Step<bool> {
        let Some(entry) = self.tables.get(&tag).copied() else {
            return Ok(false);
        };
        if !self.done.contains(&tag) {
            // `readTable`: seek, read, seek back.
            let back = self.data.position;
            self.data.seek(entry.offset as i64)?;
            self.read(tag, entry)?;
            self.data.position = back;
            self.done.push(tag);
        }
        Ok(true)
    }

    /// `getHeader()`.
    pub(super) fn head(&mut self) -> Step<Option<Head>> {
        self.table(*b"head")?;
        Ok(self.head)
    }

    /// `getNumberOfGlyphs()`.
    fn number_of_glyphs(&mut self) -> Step<u32> {
        if let Some(glyphs) = self.glyphs {
            return Ok(glyphs);
        }
        let glyphs = if self.table(*b"maxp")? {
            self.maxp.unwrap_or(0)
        } else {
            0
        };
        self.glyphs = Some(glyphs);
        Ok(glyphs)
    }

    /// `table.read(font, data)` for the table at the stream position.
    fn read(&mut self, tag: [u8; 4], entry: Entry) -> Step {
        match &tag {
            b"head" => self.read_head(),
            b"hhea" => {
                self.data.take(34)?;
                self.hhea = Some(self.data.u16()?);
                Ok(())
            }
            b"vhea" => {
                self.data.take(34)?;
                self.vhea = Some(self.data.u16()?);
                Ok(())
            }
            b"maxp" => {
                let version = self.data.fixed()?;
                self.maxp = Some(self.data.u16()?);
                if version >= 1.0 {
                    self.data.take(26)?;
                }
                Ok(())
            }
            b"hmtx" => self.read_metrics(entry, *b"hhea"),
            b"vmtx" => self.read_metrics(entry, *b"vhea"),
            b"loca" => self.read_loca(),
            b"glyf" => {
                // `GlyphTable.read` reads nothing itself, but asks for these.
                self.table(*b"loca")?;
                self.number_of_glyphs()?;
                self.table(*b"hmtx")?;
                self.table(*b"maxp")?;
                Ok(())
            }
            b"post" => self.read_post(),
            b"name" => self.read_name(entry),
            b"OS/2" => self.data.take(68).map(|_| ()),
            b"kern" => self.read_kern(),
            b"VORG" => {
                self.data.take(6)?;
                let count = self.data.u16()?;
                self.data.take(4 * u64::from(count)).map(|_| ())
            }
            b"cmap" => cmap::read(self, entry),
            b"GSUB" => gsub::read(&mut self.data),
            // `DSIG`, `CFF ` and unknown tables read nothing.
            _ => Ok(()),
        }
    }

    /// `HeaderTable.read`: 54 bytes.
    fn read_head(&mut self) -> Step {
        let version = self.data.fixed()?;
        self.data.take(16)?;
        let created = self.data.i64()?;
        let modified = self.data.i64()?;
        self.data.take(14)?;
        let index_to_loc_format = self.data.i16()?;
        self.data.take(2)?;
        self.head = Some(Head {
            version,
            created,
            modified,
            index_to_loc_format,
        });
        Ok(())
    }

    /// `HorizontalMetricsTable.read` / `VerticalMetricsTable.read`.
    fn read_metrics(&mut self, entry: Entry, header: [u8; 4]) -> Step {
        let horizontal = &header == b"hhea";
        if !self.table(header)? {
            return fail("Could not get the metrics header");
        }
        let metrics = if horizontal { self.hhea } else { self.vhea }.unwrap_or(0);
        let glyphs = i64::from(self.number_of_glyphs()?);
        self.data.take(4 * u64::from(metrics))?;
        let read = 4 * u64::from(metrics);
        if read < entry.length {
            let mut others = glyphs - i64::from(metrics);
            if others < 0 {
                others = glyphs;
            }
            let shorts = (entry.length - read).div_ceil(2).min(others as u64);
            self.data.take(2 * shorts)?;
        }
        Ok(())
    }

    /// `IndexToLocationTable.read`.
    fn read_loca(&mut self) -> Step {
        let Some(head) = self.head()? else {
            return fail("Could not get head table");
        };
        let glyphs = u64::from(self.number_of_glyphs()?);
        let width = match head.index_to_loc_format {
            0 => 2,
            1 => 4,
            _ => return fail("Error:TTF.loca unknown offset format."),
        };
        let offsets = self.data.take((glyphs + 1) * width)?;
        if glyphs == 1 && offsets.iter().all(|&byte| byte == 0) {
            return fail("The font has no glyphs");
        }
        Ok(())
    }

    /// `PostScriptTable.read`.
    #[expect(
        clippy::float_cmp,
        reason = "fontbox compares the fixed-point format exactly"
    )]
    fn read_post(&mut self) -> Step {
        let format = self.data.fixed()?;
        self.data.take(28)?;
        if self.data.position == self.data.size() {
            return Ok(());
        }
        if format == 2.0 {
            let glyphs = self.data.u16()?;
            let mut max = None::<u32>;
            for _ in 0..glyphs {
                let index = self.data.u16()?;
                if index <= 32767 {
                    max = Some(max.map_or(index, |max| max.max(index)));
                }
            }
            if let Some(max) = max.filter(|&max| max >= 258) {
                for _ in 0..=max - 258 {
                    let Some(length) = self.data.byte() else {
                        return fail("premature EOF");
                    };
                    // `readString` failures are caught: `.notdef` from here.
                    if self.data.take(u64::from(length)).is_err() {
                        break;
                    }
                }
            }
        } else if format == 2.5 {
            self.number_of_glyphs()?;
        }
        Ok(())
    }

    /// `NamingTable.read`: the records and their strings.
    fn read_name(&mut self, entry: Entry) -> Step {
        self.data.u16()?;
        let count = self.data.u16()?;
        self.data.u16()?;
        let mut records = Vec::new();
        for _ in 0..count {
            let platform = self.data.u16()?;
            let encoding = self.data.u16()?;
            self.data.u16()?;
            let id = self.data.u16()?;
            let length = self.data.u16()?;
            let offset = self.data.u16()?;
            records.push((platform, encoding, id, length, offset));
        }
        // A `NameRecord` each, then each string (at least a byte per two of
        // its bytes).
        self.data.retain(u64::from(count) * OBJECT)?;
        let mut names = Vec::new();
        for (platform, encoding, id, length, offset) in records {
            if u64::from(offset) > entry.length {
                names.push(Name { id, string: None });
                continue;
            }
            let at = entry.offset + 6 + u64::from(count) * 12 + u64::from(offset);
            self.data.seek(at as i64)?;
            let bytes = self.data.take(u64::from(length))?;
            self.data.retain(OBJECT + array(u64::from(length) / 2, 1))?;
            let string = self.decode(platform, encoding, bytes)?;
            names.push(Name {
                id,
                string: Some(string),
            });
        }
        self.names = Some(names);
        Ok(())
    }

    /// `new String(bytes, getCharset(record))`.
    fn decode(&self, platform: u32, encoding: u32, bytes: &[u8]) -> Step<Vec<u16>> {
        let name = match (platform, encoding) {
            (0, _) | (3, 0 | 1) => "UTF-16",
            (2, 0) => "US-ASCII",
            // `ISO-10646-UCS-2`, which the image's JDK resolves to UTF-16BE.
            (2, 1) => "UTF-16BE",
            _ => "ISO-8859-1",
        };
        self.charset(name, bytes)
    }

    /// A JDK decode through the options' charsets.
    fn charset(&self, name: &str, bytes: &[u8]) -> Step<Vec<u16>> {
        self.options
            .charsets
            .decode(name, bytes)
            .ok_or_else(|| Halt::unsupported(format!("the {name} decoder is not available")))
    }

    /// `KerningTable.read` and its subtables, read one after another.
    fn read_kern(&mut self) -> Step {
        let version = self.data.u16()?;
        if version != 0 {
            // A version-1 header (`version << 16 | minor`) is never 0 or 1.
            self.data.u16()?;
            return Ok(());
        }
        let subtables = self.data.u16()?;
        for _ in 0..subtables {
            if self.data.u16()? != 0 {
                continue;
            }
            if self.data.u16()? < 6 {
                continue;
            }
            let coverage = self.data.u16()?;
            if (coverage & 0xFF00) >> 8 == 0 {
                let pairs = self.data.u16()?;
                self.data.take(6)?;
                self.data.take(6 * u64::from(pairs))?;
            }
        }
        Ok(())
    }

    /// `getNumberOfGlyphs` for the cmap reader.
    pub(super) fn glyph_count(&mut self) -> Step<u32> {
        self.number_of_glyphs()
    }
}
