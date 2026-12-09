//! The data `PDFBox` 2.0.35 and `FontBox` 2.0.35 ship for fonts and text,
//! with the code that reads it, as the pinned image runs them:
//!
//! - [`afm`]: `Standard14Fonts` (names, aliases) and the standard 14 fonts'
//!   AFM `FontMetrics`;
//! - [`encoding`]: the built-in encodings, `Type1Encoding` and
//!   `DictionaryEncoding`;
//! - [`glyph_list`]: the glyph lists and `GlyphList.toUnicode`;
//! - [`cmap`]: `CMap`, `CMapParser` and the predefined `CMap`s
//!   (`CMapManager`);
//! - [`unicode`]: the JDK 21 Unicode tables the text code consults.
//!
//! Every table is derived from the image itself by
//! `tests/fixtures/tika/generator/PdfFontDataTables.java`; the vectors in
//! `tests/fixtures/tika/pdf-font-data/` (written by `PdfFontDataVectors.java`
//! against the image's own classes) check the port.

pub(crate) mod afm;
pub(crate) mod cmap;
pub(crate) mod encoding;
pub(crate) mod glyph_list;
#[cfg(test)]
mod test_support;
pub(crate) mod unicode;
