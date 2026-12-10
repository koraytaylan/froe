//! zlib deflate as the pinned image's JDK runs it, byte for byte.
//!
//! The image (`docker.io/apache/sling@sha256:8722cd66…`) runs Temurin
//! 21.0.10+7, whose `libzip.so` carries its own zlib — it has no `libz.so`
//! dependency and embeds the `deflate 1.3.1` copyright string. That copy is
//! stock zlib 1.3.1: apart from a prepended licence header its sources are
//! textually identical to the upstream release (madler/zlib `v1.3.1`,
//! `zlib-1.3.1.tar.gz`), built without `LIT_MEM`, `UNALIGNED_OK`, `FASTEST`
//! or `ZLIB_DEBUG`.
//!
//! # Provenance and notice
//!
//! The engine (the private `deflate`, `trees`, `inflate` and `adler32`
//! modules) is a Rust translation of upstream zlib 1.3.1, under the zlib
//! licence:
//!
//! ```text
//! Copyright (C) 1995-2024 Jean-loup Gailly and Mark Adler
//! ```
//!
//! **This is an altered version** (a translation into Rust, reduced to the
//! paths described below); it is not the original software. The full
//! notice is in the repository's `THIRD-PARTY.md`.
//!
//! This module ports that deflate and the `java.util.zip.Deflater` driver
//! around it:
//!
//! * [`Deflater`] is `java.util.zip.Deflater` call for call — levels -1 to 9,
//!   the `DEFAULT`, `FILTERED` and `HUFFMAN_ONLY` strategies, raw (`nowrap`)
//!   or zlib-wrapped output, `NO_FLUSH`, `SYNC_FLUSH`, `FULL_FLUSH` and
//!   `finish()`, `setLevel`/`setStrategy` mid-stream and `reset()`. The bytes
//!   depend on how the caller chunks input and output (level 0's block sizes
//!   follow the output space; flushes end blocks), so the call sequence must
//!   be replayed, not just the input.
//! * [`compress_like_lucene_high_compression`] and
//!   [`LuceneHighCompressionCompressor`] are Lucene 4.7.2's
//!   `CompressionMode.HIGH_COMPRESSION` compressor, which Oak's
//!   `compressingCodec` uses for stored fields and term vectors.
//! * [`Inflater`] is `java.util.zip.Inflater` call for call over zlib
//!   1.3.1's `inflate.c`, `inffast.c` and `inftrees.c`: raw or zlib-wrapped
//!   input, `needsInput`/`finished`/`needsDictionary`, `getRemaining`, the
//!   byte counts, and zlib's verdict (`DataFormatException` message) on
//!   damaged input at the call where zlib meets it. froe's zip reader
//!   (`ZipInputStream`) and `PDFBox`'s `FlateFilter` drive it with their
//!   Java callers' buffer sizes.
//! * [`inflate`] decompresses a whole input through an [`Inflater`].
//!
//! Preset dictionaries are not ported: neither `DeflateCompressor` nor any
//! other caller here sets one.
//!
//! The specification, with source citations and how the test vectors were
//! generated, is `docs/analysis/zlib-deflate.md`.

mod adler32;
mod deflate;
mod inflate;
mod java_deflater;
mod java_inflater;
mod lucene;
mod trees;

#[cfg(test)]
mod vector_inputs;
#[cfg(test)]
mod vector_tests;

pub use deflate::Strategy;
pub use java_deflater::{CompressionLevel, DeflateStreamError, Deflater, FlushMode, Wrapper};
pub use java_inflater::{InflateError, InflateOutcome, Inflater, inflate};
pub use lucene::{LuceneHighCompressionCompressor, compress_like_lucene_high_compression};
