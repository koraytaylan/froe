//! Which codec writes the segment: Oak's `oakCodec`, Lucene's own default
//! `Lucene46`, Oak's `compressingCodec` — or one of the codecs Lucene 4.7.2
//! keeps only for reading, which fail as Lucene fails.
//!
//! `Lucene46` differs from `oakCodec` in three places only (Lucene 4.7.2
//! `Lucene46Codec`, `oak-lucene` 1.90.0 `OakCodec`): it stores fields with
//! `Lucene41StoredFieldsFormat`'s LZ4 chunks where Oak keeps
//! `Lucene40StoredFieldsFormat`; and its postings and doc values go through
//! `PerFieldPostingsFormat` and `PerFieldDocValuesFormat`, which name the
//! files with a `_Lucene41_0` and `_Lucene45_0` segment suffix and record
//! the format and suffix as attributes of every field they write — the
//! doc-value pair when the doc values are flushed, then the postings pair
//! when the postings are, in a `HashMap` that `.fnm` writes in its own
//! iteration order. Norms, field infos, segment info and live documents
//! are the same formats.
//!
//! `compressingCodec` (`oak-lucene` 1.90.0 `CompressingCodec`) is
//! `oakCodec`'s composition — `Lucene41` postings and `Lucene45` doc values
//! by name, flat — with `CompressingStoredFieldsFormat("Lucene41",
//! HIGH_COMPRESSION, 1024)` stored fields. Its term-vectors format is never
//! reached: no field Oak builds stores term vectors.

use std::io::Write;

use crate::error::{Error, Result};
use crate::index::lucene::codec::compressing_stored_fields::{
    CompressingStoredFieldsWriter, LUCENE41_STORED_FIELDS, OAK_COMPRESSING_STORED_FIELDS,
};
use crate::index::lucene::codec::segment_info::OAK_CODEC;
use crate::index::lucene::codec::stored_fields::{StoredFieldsWriter, StoredValue};
use crate::java_hash::JavaHashMap;

/// The codec a [`LuceneIndexWriter`](super::LuceneIndexWriter) writes with:
/// every name `Codec.forName` resolves in the pinned image.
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
    /// Oak's `CompressingCodec`, for a `codec` property naming
    /// `compressingCodec`.
    Compressing,
    /// A codec Lucene 4.7.2 registers for reading old segments only.
    ReadOnly(ReadOnlyCodec),
}

/// The four codecs of `oak-lucene`'s registration that cannot write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadOnlyCodec {
    /// `Lucene40Codec`: its postings, doc values, norms and field infos
    /// throw.
    Lucene40,
    /// `Lucene41Codec`: its stored-fields writer throws, at the first
    /// document.
    Lucene41,
    /// `Lucene42Codec`: its doc values, norms and field infos throw.
    Lucene42,
    /// `Lucene45Codec`: its field infos throw.
    Lucene45,
}

/// The names `oak-lucene`'s `META-INF/services/org.apache.lucene.codecs.Codec`
/// registers, in its order — which is the order `NamedSPILoader`'s
/// `LinkedHashMap` keeps and `Codec.forName`'s message lists. The image's
/// JVM prints exactly this for `Codec.availableCodecs()`.
pub const REGISTERED_CODEC_NAMES: [&str; 7] = [
    "Lucene40",
    "Lucene41",
    "Lucene42",
    "Lucene45",
    "Lucene46",
    OAK_CODEC,
    COMPRESSING_CODEC,
];

/// The name `CompressingCodec` registers under.
pub const COMPRESSING_CODEC: &str = "compressingCodec";

/// The message of every `UnsupportedOperationException` a read-only 4.x
/// format throws.
pub const READ_ONLY_CODEC_MESSAGE: &str = "this codec can only be used for reading";

/// When a [`ReadOnlyCodec`]'s writer throws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReadOnlyFailure {
    /// `StoredFieldsProcessor.finishDocument` opens the stored-fields
    /// writer for the first document.
    AtFirstDocument,
    /// The flush of a segment that holds a document.
    AtFlush,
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
    /// `Codec.forName(name)`: `None` where it throws.
    #[must_use]
    pub fn registered(name: &str) -> Option<Self> {
        Some(match name {
            OAK_CODEC => Self::Oak,
            "Lucene46" => Self::Lucene46,
            COMPRESSING_CODEC => Self::Compressing,
            "Lucene40" => Self::ReadOnly(ReadOnlyCodec::Lucene40),
            "Lucene41" => Self::ReadOnly(ReadOnlyCodec::Lucene41),
            "Lucene42" => Self::ReadOnly(ReadOnlyCodec::Lucene42),
            "Lucene45" => Self::ReadOnly(ReadOnlyCodec::Lucene45),
            _ => return None,
        })
    }

    /// The name it registers under, which `segments_N` records.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Oak => OAK_CODEC,
            Self::Lucene46 => "Lucene46",
            Self::Compressing => COMPRESSING_CODEC,
            Self::ReadOnly(ReadOnlyCodec::Lucene40) => "Lucene40",
            Self::ReadOnly(ReadOnlyCodec::Lucene41) => "Lucene41",
            Self::ReadOnly(ReadOnlyCodec::Lucene42) => "Lucene42",
            Self::ReadOnly(ReadOnlyCodec::Lucene45) => "Lucene45",
        }
    }

    /// When writing with it throws, for a codec that cannot write.
    pub(super) const fn read_only_failure(self) -> Option<ReadOnlyFailure> {
        match self {
            Self::ReadOnly(ReadOnlyCodec::Lucene41) => Some(ReadOnlyFailure::AtFirstDocument),
            Self::ReadOnly(_) => Some(ReadOnlyFailure::AtFlush),
            Self::Oak | Self::Lucene46 | Self::Compressing => None,
        }
    }

    /// Lucene's `UnsupportedOperationException`, when the writer reaches
    /// `failure`.
    pub(super) fn fail_if(self, failure: ReadOnlyFailure) -> Result<()> {
        if self.read_only_failure() == Some(failure) {
            return Err(Error::LuceneCodecCannotWrite {
                codec: self.name().to_owned(),
            });
        }
        Ok(())
    }

    /// The segment file name of one postings file (`doc`, `pos`, `pay`,
    /// `tim`, `tip`).
    pub(super) fn postings_file(self, segment: &str, extension: &str) -> String {
        match self {
            Self::Lucene46 => format!("{segment}_{}_0.{extension}", POSTINGS.2),
            _ => format!("{segment}.{extension}"),
        }
    }

    /// The segment file name of one doc-values file (`dvd`, `dvm`).
    pub(super) fn doc_values_file(self, segment: &str, extension: &str) -> String {
        match self {
            Self::Lucene46 => format!("{segment}_{}_0.{extension}", DOC_VALUES.2),
            _ => format!("{segment}.{extension}"),
        }
    }

    /// A field's attribute map, in `.fnm`'s order.
    pub(super) fn attributes(self, doc_values: bool, postings: bool) -> Vec<(String, String)> {
        if self != Self::Lucene46 {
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

/// The stored-fields writer of any codec that writes.
pub(super) enum AnyStoredFieldsWriter<Sink: Write> {
    /// `Lucene40StoredFieldsWriter`.
    Uncompressed(StoredFieldsWriter<Sink>),
    /// `CompressingStoredFieldsWriter`.
    Compressing(CompressingStoredFieldsWriter<Sink>),
}

impl<Sink: Write> AnyStoredFieldsWriter<Sink> {
    pub(super) fn new(codec: SegmentCodec, data: Sink, index: Sink) -> Result<Self> {
        Ok(match codec {
            SegmentCodec::Lucene46 => Self::Compressing(CompressingStoredFieldsWriter::new(
                LUCENE41_STORED_FIELDS,
                data,
                index,
            )?),
            SegmentCodec::Compressing => Self::Compressing(CompressingStoredFieldsWriter::new(
                OAK_COMPRESSING_STORED_FIELDS,
                data,
                index,
            )?),
            // A read-only codec has thrown before any stored field is
            // written.
            SegmentCodec::Oak | SegmentCodec::ReadOnly(_) => {
                Self::Uncompressed(StoredFieldsWriter::new(data, index)?)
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
