//! Tika 1.28.5's `PDFParser` over `PDFBox` 2.0.35, as the pinned image runs
//! it (`docs/analysis/tika-parsers.md` §5).
//!
//! The port is split as `PDFBox` is: [`cos`] the object model, [`parser`]
//! the file structure (`COSParser`), [`filter`] the stream filters,
//! [`crypt`] the standard security handler, [`font_data`] the data
//! `PDFBox` and `FontBox` ship (AFM metrics, encodings, glyph lists,
//! `CMap`s), [`font`] the `PDFont` hierarchy, [`page`] the page tree,
//! [`text`] the text stripper and [`extract`] Tika's `PDF2XHTML` layer. Paths the port lacks answer [`cos::PdfError::Unsupported`].

pub(crate) mod cos;
pub(crate) mod crypt;
pub(crate) mod extract;
pub(crate) mod filter;
pub(crate) mod font;
pub(crate) mod font_data;
pub(crate) mod page;
pub(crate) mod parser;
pub(crate) mod text;
