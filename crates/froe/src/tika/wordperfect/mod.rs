//! Tika 1.28.5's `WordPerfectParser` (`org.apache.tika.parser.wordperfect`):
//! `WordPerfect` 5.x and 6+ documents.
//!
//! The parser reads the prefix area (`WPPrefixAreaExtractor`: the file id,
//! the document-area pointer, product and file type, major and minor
//! version, the encryption word, and for 6+ the file size of the index
//! header), refuses major versions other than 0 (5.x) and 2 (6+) and
//! encrypted documents, records the prefix as metadata, reads its way to
//! the document area, and walks that area byte by byte
//! (`WP5DocumentAreaExtractor`, `WP6DocumentAreaExtractor`): printable
//! ASCII is text, a few codes are spaces, hyphens or tabs, the paragraph
//! codes end a `p`, extended characters map through `WP5Charsets` and
//! `WP6Charsets`, and every other function is skipped by its length.
//!
//! The port keeps the extractors' quirks: in a 6+ document area the codes
//! 1–32 — the space and the tab included — are the international
//! characters of `DEFAULT_EXTENDED_INTL_CHARS`, so a space comes out as
//! `ß`; text gathered outside a paragraph is flushed in 4096-character
//! chunks that bypass the `p` element; a variable-length function's length
//! is trusted, and a stream that ends inside a function throws
//! (`EOFException`, which `CompositeParser` wraps in a `TikaException`).

mod charsets;

use super::metadata::Metadata;
use super::sink::{Document, Halt, Step};
use super::{ExtractionError, Options};
use std::cell::Cell;
use std::rc::Rc;

/// `WordPerfectParser`'s class name.
const CLASS: &str = "org.apache.tika.parser.wordperfect.WordPerfectParser";

/// `WPDocumentAreaExtractor.extract`'s flush size.
const CHUNK: usize = 4096;

/// The text the image's Tika writes for a `WordPerfect` document parsed as
/// `media_type` (one of the three `application/vnd.wordperfect` versions
/// `WordPerfectParser` takes), with `metadata` changed as Tika changes it.
///
/// # Errors
///
/// [`ExtractionError::Failed`] when the image's parse throws: an empty
/// input, a prefix area shorter than 16 bytes, a major version other than
/// 5.x or 6+, an encrypted document, a document-area pointer past the end,
/// or a stream that ends inside a function.
pub fn parse_wordperfect(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<super::JavaString, ExtractionError> {
    super::embedded::parse_leaf(content, media_type, metadata, options, CLASS, parse)
}

/// The leaf parser's `parse`, for `registry::run`.
pub(crate) fn parse(content: &[u8], document: &mut Document<'_>, _options: Options<'_>) -> Step {
    let prefix = Prefix::read(content)?;
    // `ensureFileSupport`.
    if prefix.major_version != WP5_MAJOR_VERSION && prefix.major_version != WP6_MAJOR_VERSION {
        // It also sets Content-Type to `version=unknown`, which nothing
        // reads before the throw.
        return Err(Halt::failed(format!(
            "UnsupportedFormatException: Parser doesn't recognize this major version: {}",
            prefix.major_version
        )));
    }
    if prefix.encrypted {
        return Err(Halt::failed("EncryptedDocumentException"));
    }
    prefix.apply_metadata(document.metadata);
    // `extractDocumentArea`: read up to the document area from the start
    // (`WPPrefixAreaExtractor` reset the stream).
    let mut input = Input {
        content,
        position: 0,
        past_end: Rc::clone(&document.input.past_end),
    };
    for _ in 0..prefix.doc_area_pointer.max(0) {
        input.read_wp()?;
    }
    let mut extractor = Extractor {
        input,
        out: Vec::with_capacity(CHUNK),
        wp6: prefix.major_version == WP6_MAJOR_VERSION,
    };
    extractor.extract(document)?;
    document.end_document()
}

/// `WPPrefixArea.WP5_MAJOR_VERSION`.
const WP5_MAJOR_VERSION: u8 = 0;
/// `WPPrefixArea.WP6_MAJOR_VERSION`.
const WP6_MAJOR_VERSION: u8 = 2;

/// `WPPrefixArea`, as far as the parse reads it.
struct Prefix {
    /// The first four bytes as Latin-1 characters.
    file_id: String,
    /// `readWPLong`: a little-endian Java `int`, so it may be negative.
    doc_area_pointer: i64,
    product_type: u8,
    file_type: u8,
    major_version: u8,
    minor_version: u8,
    encrypted: bool,
    /// The 6+ index header's file size, -1 when absent.
    file_size: i64,
}

impl Prefix {
    /// `WPPrefixAreaExtractor.extract`.
    fn read(content: &[u8]) -> Step<Self> {
        let Some(head) = content.get(..16) else {
            return Err(Halt::failed("EOFException: in the prefix area"));
        };
        let major_version = head[10];
        let mut file_size = -1;
        // 6+: four reserved bytes, then the file size; a stream that ends
        // before it leaves -1 (the `IOException` is caught).
        if major_version == WP6_MAJOR_VERSION
            && let Some(bytes) = content.get(20..24)
        {
            file_size = i64::from(i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]));
        }
        Ok(Self {
            file_id: head[..4].iter().copied().map(char::from).collect(),
            doc_area_pointer: i64::from(i32::from_le_bytes([head[4], head[5], head[6], head[7]])),
            product_type: head[8],
            file_type: head[9],
            major_version,
            minor_version: head[11],
            encrypted: u16::from_le_bytes([head[12], head[13]]) != 0,
            file_size,
        })
    }

    /// `WordPerfectParser.applyMetadata`. `Content-Type` is always set by
    /// then (`AutoDetectParser`), so only the prefix fields are added.
    fn apply_metadata(&self, metadata: &mut Metadata) {
        metadata.set_name("wordperfect:FileId", &self.file_id);
        metadata.set_name("wordperfect:ProductType", &self.product_type.to_string());
        metadata.set_name("wordperfect:FileType", &self.file_type.to_string());
        metadata.set_name("wordperfect:MajorVersion", &self.major_version.to_string());
        metadata.set_name("wordperfect:MinorVersion", &self.minor_version.to_string());
        metadata.set_name("wordperfect:Encrypted", &self.encrypted.to_string());
        if self.file_size > -1 {
            metadata.set_name("wordperfect:FileSize", &self.file_size.to_string());
        }
    }
}

/// `WPInputStream` over the whole input.
struct Input<'a> {
    content: &'a [u8],
    position: usize,
    /// Raised by the read that asks past the end (`Document::input`).
    past_end: Rc<Cell<bool>>,
}

impl Input<'_> {
    /// `read()`: the next byte, `None` at the end.
    fn read(&mut self) -> Option<u8> {
        let Some(&byte) = self.content.get(self.position) else {
            self.past_end.set(true);
            return None;
        };
        self.position += 1;
        Some(byte)
    }

    /// `readWP` / `readWPByte`: the next byte, or `EOFException`.
    fn read_wp(&mut self) -> Step<u8> {
        self.read()
            .ok_or_else(|| Halt::failed("EOFException: in the document area"))
    }

    /// `readWPShort`: two bytes, little-endian. Both are read before the
    /// end is checked, which changes nothing since an end stays an end.
    fn read_wp_short(&mut self) -> Step<usize> {
        let low = self.read();
        let high = self.read();
        match (low, high) {
            (Some(low), Some(high)) => Ok(usize::from(u16::from_le_bytes([low, high]))),
            _ => Err(Halt::failed("EOFException: in the document area")),
        }
    }

    /// `skipWPByte`.
    fn skip_wp(&mut self, count: usize) -> Step {
        for _ in 0..count {
            self.read_wp()?;
        }
        Ok(())
    }

    /// `skipUntilChar`: up to and including `target`, or to the end.
    fn skip_until(&mut self, target: u8) {
        while let Some(byte) = self.read() {
            if byte == target {
                return;
            }
        }
    }
}

/// `WPDocumentAreaExtractor` with its 5.x or 6+ `extract(int, …)`.
struct Extractor<'a> {
    input: Input<'a>,
    /// The `StringBuilder` text accumulates in.
    out: Vec<u16>,
    wp6: bool,
}

impl Extractor<'_> {
    /// `extract(WPInputStream, XHTMLContentHandler)`.
    fn extract(&mut self, document: &mut Document<'_>) -> Step {
        while let Some(code) = self.input.read() {
            if self.wp6 {
                self.wp6_code(code, document)?;
            } else {
                self.wp5_code(code, document)?;
            }
            if self.out.len() >= CHUNK {
                document.bytes_read = self.input.position as u64;
                document.characters(&self.out)?;
                self.out.clear();
            }
        }
        self.end_paragraph(document)
    }

    /// `endParagraph`: the buffered text as one paragraph (an empty one if
    /// nothing is buffered).
    fn end_paragraph(&mut self, document: &mut Document<'_>) -> Step {
        document.bytes_read = self.input.position as u64;
        document.start("p")?;
        if !self.out.is_empty() {
            document.characters(&self.out)?;
        }
        self.out.clear();
        document.end("p")
    }

    /// `WP5DocumentAreaExtractor.extract(int, …)`.
    fn wp5_code(&mut self, code: u8, document: &mut Document<'_>) -> Step {
        match code {
            10 | 12 | 140 | 153 => self.end_paragraph(document)?,
            11 | 13 | 144..=149 => self.out.push(u16::from(b' ')),
            32..=126 => self.out.push(u16::from(code)),
            160 => self.out.push(0x00A0),
            169..=171 => self.out.push(u16::from(b'-')),
            192 => {
                let charval = self.input.read_wp()?;
                let charset = self.input.read_wp()?;
                self.input.read_wp()?;
                self.out.push(extended(&charsets::WP5, charset, charval));
            }
            193..=207 => self.input.skip_wp(wp5_fixed_length(code) - 1)?,
            208..=255 => {
                self.input.read_wp()?;
                let size = self.input.read_wp_short()?;
                self.input.skip_wp(size)?;
            }
            _ => {}
        }
        Ok(())
    }

    /// `WP6DocumentAreaExtractor.extract(int, …)`, deleted content
    /// included (the parser's default).
    fn wp6_code(&mut self, code: u8, document: &mut Document<'_>) -> Step {
        match code {
            // Undo/insert: the kind byte, then the rest of the function.
            241 => {
                self.input.read_wp()?;
                self.input.skip_wp(wp6_fixed_length(code) - 2)?;
            }
            1..=32 => self.out.push(charsets::INTL[usize::from(code)]),
            33..=126 => self.out.push(u16::from(code)),
            128 => self.out.push(u16::from(b' ')),
            129 => self.out.push(0x00A0),
            132 => self.out.push(u16::from(b'-')),
            138 => self.input.skip_until(139),
            198 => self.out.push(u16::from(b'\t')),
            135 | 137 | 180..=207 => self.end_paragraph(document)?,
            208..=239 => {
                let subgroup = self.input.read_wp()?;
                let size = self.input.read_wp_short()?;
                self.input.skip_wp(size.saturating_sub(4))?;
                match (code, subgroup) {
                    (208, 1..=3 | 20..=22) | (213, _) => self.out.push(u16::from(b' ')),
                    (208, 10) | (224, _) => self.out.push(u16::from(b'\t')),
                    (208, 4..=19 | 23..=28) => self.end_paragraph(document)?,
                    _ => {}
                }
            }
            240 => {
                let charval = self.input.read_wp()?;
                let charset = self.input.read_wp()?;
                self.input.read_wp()?;
                self.out.push(extended(&charsets::WP6, charset, charval));
            }
            242..=254 => self.input.skip_wp(wp6_fixed_length(code) - 1)?,
            255 => self.input.skip_until(255),
            _ => {}
        }
        Ok(())
    }
}

/// `WP5Charsets.append` / `WP6Charsets.append`: a space for a character
/// set or value the table does not have.
fn extended(tables: &[&[u16]], charset: u8, charval: u8) -> u16 {
    tables
        .get(usize::from(charset))
        .and_then(|table| table.get(usize::from(charval)))
        .copied()
        .unwrap_or(u16::from(b' '))
}

/// `WP5DocumentAreaExtractor.FIXED_LENGTH_FUNCTION_SIZES` (193–207).
fn wp5_fixed_length(code: u8) -> usize {
    match code {
        193 => 9,
        194 => 11,
        195 | 196 => 3,
        197 | 201 => 5,
        198 | 202 | 203 => 6,
        199 => 7,
        204 => 8,
        205 | 206 => 10,
        207 => 12,
        // 200 (and 192, handled as an extended character)
        _ => 4,
    }
}

/// `WP6DocumentAreaExtractor.FIXED_LENGTH_FUNCTION_SIZES` (241–254).
fn wp6_fixed_length(code: u8) -> usize {
    match code {
        241 | 249 | 250 => 5,
        242..=245 => 3,
        251 | 252 => 6,
        253 | 254 => 8,
        // 246–248 (and 240, handled as an extended character)
        _ => 4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_lengths_match_the_tables() {
        let wp5: Vec<usize> = (193..=207).map(wp5_fixed_length).collect();
        assert_eq!(wp5, [9, 11, 3, 3, 5, 6, 7, 4, 5, 6, 6, 8, 10, 10, 12]);
        let wp6: Vec<usize> = (241..=254).map(wp6_fixed_length).collect();
        assert_eq!(wp6, [5, 3, 3, 3, 3, 4, 4, 4, 5, 5, 6, 6, 8, 8]);
    }

    #[test]
    fn extended_characters_fall_back_to_a_space() {
        assert_eq!(extended(&charsets::WP6, 15, 0), u16::from(b' '));
        assert_eq!(extended(&charsets::WP5, 2, 28), u16::from(b' '));
        assert_eq!(extended(&charsets::WP6, 0, 33), u16::from(b'A'));
    }
}
