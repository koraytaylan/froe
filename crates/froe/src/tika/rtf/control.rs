//! `TextExtractor.processControlWord`, with and without a parameter.

use super::super::metadata::Property;
use super::super::sink::{Halt, Step};
use super::{Extractor, FontTable, ListDescriptor, ListTableKind, codepages};

/// `Office.PAGE_COUNT`, `WORD_COUNT` and `CHARACTER_COUNT`.
const PAGE_COUNT: Property = Property::text("meta:page-count");
const WORD_COUNT: Property = Property::text("meta:word-count");
const CHARACTER_COUNT: Property = Property::text("meta:character-count");

/// The `\info` destinations and the property each one sets.
const INFO_PROPERTIES: &[(&str, Property)] = &[
    (
        "author",
        Property::composite(
            Property::bag("dc:creator"),
            &[
                Property::bag("meta:author"),
                Property::bag("creator"),
                Property::bag("Author"),
            ],
        ),
    ),
    ("title", super::super::metadata::TITLE),
    (
        "subject",
        Property::composite(Property::text("cp:subject"), &[Property::text("subject")]),
    ),
    (
        "keywords",
        Property::composite(Property::bag("dc:subject"), &[Property::bag("Keywords")]),
    ),
    ("category", Property::text("cp:category")),
    (
        "comment",
        Property::composite(
            Property::bag("w:comments"),
            &[Property::bag("comment"), Property::bag("Comments")],
        ),
    ),
    ("company", Property::text("extended-properties:Company")),
    ("manager", Property::bag("extended-properties:Manager")),
    ("template", Property::text("extended-properties:Template")),
    ("creatim", CREATED),
];

/// `TikaCoreProperties.CREATED`.
pub(super) const CREATED: Property = Property::composite(
    Property::text("dcterms:created"),
    &[
        Property::text("meta:creation-date"),
        Property::text("Creation-Date"),
    ],
);

/// `EMB_OBJ_MAX_BYTES`: `RTFEmbObjHandler`'s memory limit.
pub(super) const EMBEDDED_MEMORY_LIMIT: usize = 20 * 1024 * 1024;
/// `TikaCoreProperties.TIKA_META_EXCEPTION_EMBEDDED_STREAM`.
const EMBEDDED_STREAM_EXCEPTION: &str = "X-TIKA:EXCEPTION:embedded_stream_exception";

impl Extractor<'_, '_, '_> {
    /// `processControlWord(int, PushbackInputStream)`.
    pub(super) fn process_control_word_with_parameter(&mut self, parameter: i32) -> Step {
        if self.in_header {
            self.header_word_with_parameter(parameter)?;
        } else {
            self.body_word_with_parameter(parameter)?;
        }
        if self.is("u") {
            if !self.group.ignore || self.group.shape_value || self.group.shape_name {
                // `(char) (param & 0xffff)`.
                self.add_output_char((parameter & 0xFFFF) as u16)?;
            }
            self.ansi_skip = self.group.unicode_skip;
        } else if self.is("uc") {
            self.group.unicode_skip = parameter;
        } else if self.is("bin") && parameter >= 0 {
            self.skip_binary(parameter)?;
        }
        Ok(())
    }

    /// `\binN`: the picture's data inside a picture, skipped elsewhere.
    fn skip_binary(&mut self, length: i32) -> Step {
        let count = length as usize;
        if self.group.picture_depth == 1 {
            // `embObjHandler.writeBytes`: a `TikaMemoryLimitException`
            // before reading anything, or the `EOFException` of
            // `IOUtils.readFully` once it read to the end, is recorded in
            // the metadata (`recordEmbeddedStreamException`, a stack trace
            // no later step reads) and the object reset; the parse goes on.
            let exception = if count > EMBEDDED_MEMORY_LIMIT {
                "org.apache.tika.exception.TikaMemoryLimitException"
            } else if let Some(bytes) = self.reader.read_fully(count) {
                self.embedded.write_bytes(&bytes);
                return Ok(());
            } else {
                "java.io.EOFException"
            };
            self.document
                .metadata
                .add_name(EMBEDDED_STREAM_EXCEPTION, exception);
            self.embedded.reset();
            return Ok(());
        }
        if self.reader.skip(count) {
            Ok(())
        } else {
            Err(Halt::failed("EOFException while skipping \\bin data"))
        }
    }

    /// The header's parameterized words: code page, default font, counts,
    /// creation date parts, the font table and the list table.
    fn header_word_with_parameter(&mut self, parameter: i32) -> Step {
        if self.is("ansicpg") {
            if let Some(charset) = codepages::ansi_code_page(parameter) {
                self.global_charset = charset;
            }
        } else if self.is("deff") {
            self.global_default_font = parameter;
        } else if self.is("nofpages") {
            self.add_metadata(&PAGE_COUNT, &parameter.to_string())?;
        } else if self.is("nofwords") {
            self.add_metadata(&WORD_COUNT, &parameter.to_string())?;
        } else if self.is("nofchars") {
            self.add_metadata(&CHARACTER_COUNT, &parameter.to_string())?;
        }
        if self.font_table == FontTable::Inside {
            if self.group.depth < self.font_table_depth {
                self.font_table = FontTable::Done;
            } else if self.is("f") {
                self.current_font = parameter;
            } else if self.is("fcharset")
                && let Some(charset) = codepages::font_charset(parameter)
            {
                self.font_charsets.insert(self.current_font, charset);
            }
        }
        if self.font_table == FontTable::Done && !self.group.ignore && self.is("f") {
            self.in_header = false;
        }
        if let Some(list) = self.current_list {
            self.list_word(list, parameter);
        }
        Ok(())
    }

    /// `\listid`, `\listtemplateid` and `\levelnfc` of the list being read.
    fn list_word(&mut self, list: usize, parameter: i32) {
        if self.is("listid") {
            match self.current_list_table {
                Some(ListTableKind::Lists) => {
                    self.list_table.insert(parameter, list);
                }
                Some(ListTableKind::Overrides) => {
                    self.list_override_table.insert(parameter, list);
                }
                None => {}
            }
        } else if (self.is("levelnfc") || self.is("levelnfcn"))
            && let Ok(level) = usize::try_from(self.list_table_level)
            && level < 9
        {
            self.lists[list].number_type[level] = parameter;
        }
    }

    /// The body's parameterized words: `\b0`, `\i0`, `\f`, `\ls`, `\lslvl`.
    fn body_word_with_parameter(&mut self, parameter: i32) -> Step {
        if self.is("b") {
            // Any parameter ends bold, `\b1` included.
            if self.group.bold {
                self.push_text()?;
                if self.group.italic {
                    self.document.end("i")?;
                }
                self.document.end("b")?;
                if self.group.italic {
                    self.document.start("i")?;
                }
                self.group.bold = false;
            }
        } else if self.is("i") {
            if self.group.italic {
                self.push_text()?;
                self.document.end("i")?;
                self.group.italic = false;
            }
        } else if self.is("f") {
            let charset = self.font_charsets.get(&parameter).copied();
            self.push_text()?;
            self.group.font_charset = charset;
        } else if self.is("ls") {
            self.group.list = parameter;
        } else if self.is("lslvl") {
            self.group.list_level = parameter;
        }
        Ok(())
    }

    /// `processControlWord()`.
    pub(super) fn process_control_word(&mut self) -> Step {
        if self.in_header {
            self.header_word();
        } else {
            self.body_style_word()?;
        }
        let ignored = self.group.ignore;
        if self.is("pard") {
            self.reset_styles()?;
            if self.in_list() {
                self.pending_list_end();
            }
            return Ok(());
        }
        if self.is("plain") {
            if self.group.italic || self.group.bold {
                self.reset_styles()?;
            }
            return Ok(());
        }
        if self.is("par") {
            if !ignored {
                self.end_paragraph(true)?;
                if self.in_list() {
                    self.pending_list_end();
                }
            }
            return Ok(());
        }
        if self.destination_word()? {
            return Ok(());
        }
        if !ignored && let Some(unit) = special_character(&self.control_word) {
            return self.add_output_char(unit);
        }
        self.field_word()
    }

    /// The header's words without parameter: charsets, ignored tables,
    /// list tables, `\info` destinations, the font table, and the words
    /// that end the header.
    fn header_word(&mut self) {
        if self.is("ansi") {
            self.global_charset = codepages::WINDOWS_1252;
        } else if self.is("pca") {
            self.global_charset = codepages::IBM850;
        } else if self.is("pc") {
            self.global_charset = codepages::IBM437;
        } else if self.is("mac") {
            self.global_charset = codepages::MAC_ROMAN;
        }
        if self.is("colortbl") || self.is("stylesheet") || self.is("fonttbl") {
            self.group.ignore = true;
        } else if self.is("listtable") {
            self.current_list_table = Some(ListTableKind::Lists);
        } else if self.is("listoverridetable") {
            self.current_list_table = Some(ListTableKind::Overrides);
        }
        if self.upr_state == -1
            && let Some((_, property)) = INFO_PROPERTIES.iter().find(|(name, _)| self.is(name))
        {
            self.next_metadata = Some(*property);
        }
        match self.font_table {
            FontTable::NotSeen if self.is("fonttbl") => {
                self.font_table = FontTable::Inside;
                self.font_table_depth = self.group.depth;
            }
            FontTable::Inside if self.group.depth < self.font_table_depth => {
                self.font_table = FontTable::Done;
            }
            _ => {}
        }
        if self.current_list_table.is_some() {
            if self.is("list") || self.is("listoverride") {
                self.lists.push(ListDescriptor::default());
                self.current_list = Some(self.lists.len() - 1);
                self.list_table_level = -1;
            } else if self.current_list.is_some() && self.is("listlevel") {
                self.list_table_level = self.list_table_level.wrapping_add(1);
            }
        }
        if !self.group.ignore
            && [
                "par", "pard", "sect", "sectd", "plain", "ltrch", "rtlch", "htmlrtf", "line",
            ]
            .iter()
            .any(|name| self.is(name))
        {
            self.in_header = false;
        }
    }

    /// `\b` and `\i` in the body.
    fn body_style_word(&mut self) -> Step {
        if self.is("b") {
            if !self.group.bold {
                self.push_text()?;
                self.lazy_start_paragraph()?;
                if self.group.italic {
                    self.document.end("i")?;
                }
                self.group.bold = true;
                self.document.start("b")?;
                if self.group.italic {
                    self.document.start("i")?;
                }
            }
        } else if self.is("i") && !self.group.italic {
            self.push_text()?;
            self.lazy_start_paragraph()?;
            self.group.italic = true;
            self.document.start("i")?;
        }
        Ok(())
    }

    /// Ends italic and bold, as `\pard` and `\plain` do.
    fn reset_styles(&mut self) -> Step {
        self.push_text()?;
        if self.group.italic {
            self.document.end("i")?;
            self.group.italic = false;
        }
        if self.group.bold {
            self.document.end("b")?;
            self.group.bold = false;
        }
        Ok(())
    }

    /// Words that switch a group's role: shapes, annotations, list text,
    /// cells, picture properties, objects and pictures, `\upr`. Answers
    /// whether the word was one of them.
    fn destination_word(&mut self) -> Step<bool> {
        if self.is("shptxt") {
            self.push_text()?;
            self.group.ignore = false;
        } else if self.is("chatn") || self.is("atnid") || self.is("atnauthor") {
            self.add_output_char(u16::from(b' '))?;
            self.push_text()?;
            self.group.ignore = false;
        } else if self.is("annotation") {
            self.group.annotation = true;
            self.push_text()?;
            self.group.ignore = false;
        } else if self.is("listtext") {
            self.group.ignore = true;
        } else if self.is("cell") {
            self.end_paragraph(true)?;
        } else if self.is("sp") {
            self.group.shape_property = true;
        } else if self.is("sn") {
            self.embedded.start_shape_text();
            self.group.shape_name = true;
        } else if self.is("sv") {
            self.embedded.start_shape_text();
            self.group.shape_value = true;
        } else if self.is("object") {
            self.push_text()?;
            self.embedded.set_in_object(true);
            self.group.object = true;
        } else if self.is("objdata") {
            self.group.object_data = true;
            self.embedded.start_object_data();
        } else if self.is("pict") {
            self.push_text()?;
            self.group.picture_depth = 1;
            self.embedded.start_picture();
        } else if self.is("upr") {
            self.upr_state = 0;
        } else if self.is("ud") && self.upr_state == 1 {
            self.upr_state = -1;
            self.group.ignore = false;
        } else {
            return Ok(false);
        }
        Ok(true)
    }

    /// `\fldinst` and `\fldrslt`.
    fn field_word(&mut self) -> Step {
        if self.is("fldinst") {
            self.field_state = 1;
            self.group.ignore = false;
        } else if self.is("fldrslt") && self.field_state == 2 {
            self.lazy_start_paragraph()?;
            self.document.start("a")?;
            self.field_state = 3;
            self.group.ignore = false;
        }
        Ok(())
    }
}

/// The UTF-16 unit a special-character word writes.
fn special_character(word: &[u8]) -> Option<u16> {
    Some(match word {
        b"line" | b"page" | b"softline" | b"softpage" => 0x0A,
        b"column" | b"softcolumn" => 0x20,
        b"tab" => 0x09,
        b"bullet" => 0x2022,
        b"endash" => 0x2013,
        b"emdash" => 0x2014,
        b"enspace" => 0x2002,
        b"qmspace" => 0x2005,
        b"emspace" => 0x2003,
        b"lquote" => 0x2018,
        b"rquote" => 0x2019,
        b"ldblquote" => 0x201C,
        b"rdblquote" => 0x201D,
        _ => return None,
    })
}
