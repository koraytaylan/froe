//! Which codec writes the segment: Oak's `oakCodec` or Lucene's own
//! default, `Lucene46`.
//!
//! The two differ in three places only (Lucene 4.7.2 `Lucene46Codec`,
//! `oak-lucene` 1.90.0 `OakCodec`): `Lucene46` stores fields with
//! `Lucene41StoredFieldsFormat`'s LZ4 chunks where Oak keeps
//! `Lucene40StoredFieldsFormat`; and its postings and doc values go through
//! `PerFieldPostingsFormat` and `PerFieldDocValuesFormat`, which name the
//! files with a `_Lucene41_0` and `_Lucene45_0` segment suffix and record
//! the format and suffix as attributes of every field they write — the
//! doc-value pair when the doc values are flushed, then the postings pair
//! when the postings are, in a `HashMap` that `.fnm` writes in its own
//! iteration order. Norms, field infos, segment info and live documents
//! are the same formats.

use std::io::Write;

use crate::error::Result;
use crate::index::lucene::codec::compressing_stored_fields::CompressingStoredFieldsWriter;
use crate::index::lucene::codec::segment_info::OAK_CODEC;
use crate::index::lucene::codec::stored_fields::{StoredFieldsWriter, StoredValue};
use crate::java_hash::JavaHashMap;

/// The codec a [`LuceneIndexWriter`](super::LuceneIndexWriter) writes with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SegmentCodec {
    /// `OakCodec`, which Oak sets for a fulltext-enabled definition
    /// without a `codec` property, or one naming `oakCodec`.
    #[default]
    Oak,
    /// `Lucene46Codec`: what `IndexWriterConfig` keeps when Oak sets no
    /// codec — a definition that is not fulltext-enabled — or a `codec`
    /// property naming `Lucene46`.
    Lucene46,
}

/// `PerFieldPostingsFormat`'s keys and the one format `Lucene46` uses.
const POSTINGS: (&str, &str, &str) = (
    "PerFieldPostingsFormat.format",
    "PerFieldPostingsFormat.suffix",
    "Lucene41",
);
/// `PerFieldDocValuesFormat`'s.
const DOC_VALUES: (&str, &str, &str) = (
    "PerFieldDocValuesFormat.format",
    "PerFieldDocValuesFormat.suffix",
    "Lucene45",
);

impl SegmentCodec {
    /// The name `segments_N` records.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Oak => OAK_CODEC,
            Self::Lucene46 => "Lucene46",
        }
    }

    /// The segment file name of one postings file (`doc`, `pos`, `pay`,
    /// `tim`, `tip`).
    pub(super) fn postings_file(self, extension: &str) -> String {
        match self {
            Self::Oak => format!("_0.{extension}"),
            Self::Lucene46 => format!("_0_{}_0.{extension}", POSTINGS.2),
        }
    }

    /// The segment file name of one doc-values file (`dvd`, `dvm`).
    pub(super) fn doc_values_file(self, extension: &str) -> String {
        match self {
            Self::Oak => format!("_0.{extension}"),
            Self::Lucene46 => format!("_0_{}_0.{extension}", DOC_VALUES.2),
        }
    }

    /// A field's attribute map, in `.fnm`'s order.
    pub(super) fn attributes(self, doc_values: bool, postings: bool) -> Vec<(String, String)> {
        if self == Self::Oak {
            return Vec::new();
        }
        let mut map = JavaHashMap::new();
        for (written, (format_key, suffix_key, format)) in
            [(doc_values, DOC_VALUES), (postings, POSTINGS)]
        {
            if written {
                map.insert(format_key.to_owned(), format.to_owned());
                map.insert(suffix_key.to_owned(), "0".to_owned());
            }
        }
        map.iter()
            .map(|(key, value)| (key.to_owned(), value.clone()))
            .collect()
    }
}

/// The stored-fields writer of either codec.
pub(super) enum AnyStoredFieldsWriter<Sink: Write> {
    /// `Lucene40StoredFieldsWriter`.
    Uncompressed(StoredFieldsWriter<Sink>),
    /// `CompressingStoredFieldsWriter`.
    Compressing(CompressingStoredFieldsWriter<Sink>),
}

impl<Sink: Write> AnyStoredFieldsWriter<Sink> {
    pub(super) fn new(codec: SegmentCodec, data: Sink, index: Sink) -> Result<Self> {
        Ok(match codec {
            SegmentCodec::Oak => Self::Uncompressed(StoredFieldsWriter::new(data, index)?),
            SegmentCodec::Lucene46 => {
                Self::Compressing(CompressingStoredFieldsWriter::new(data, index)?)
            }
        })
    }

    pub(super) fn start_document(&mut self, field_count: usize) -> Result<()> {
        match self {
            Self::Uncompressed(writer) => writer.start_document(field_count),
            Self::Compressing(writer) => writer.start_document(field_count),
        }
    }

    pub(super) fn write_field(&mut self, number: i32, value: StoredValue<'_>) -> Result<()> {
        match self {
            Self::Uncompressed(writer) => writer.write_field(number, value),
            Self::Compressing(writer) => writer.write_field(number, value),
        }
    }

    pub(super) fn finish_document(&mut self) -> Result<()> {
        match self {
            Self::Uncompressed(writer) => writer.finish_document(),
            Self::Compressing(writer) => writer.finish_document(),
        }
    }

    pub(super) fn finish(self, document_count: u64) -> Result<()> {
        match self {
            Self::Uncompressed(writer) => writer.finish(document_count).map(drop),
            Self::Compressing(writer) => writer.finish(document_count).map(drop),
        }
    }
}
