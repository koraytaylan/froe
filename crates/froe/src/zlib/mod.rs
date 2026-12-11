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
//! Around the engine sit froe's own drivers, written clean-room from
//! `docs/clean-room/spec-java-zip.md` and black-box probes of the image
//! (no JDK or prior-port source consulted):
//!
//! * [`Deflater`] behaves as `java.util.zip.Deflater` call for call: levels
//!   -1 to 9, the `DEFAULT`, `FILTERED` and `HUFFMAN_ONLY` strategies, raw
//!   or zlib-wrapped output, `NO_FLUSH`, `SYNC_FLUSH`, `FULL_FLUSH` and
//!   `finish()`, level and strategy changes mid-stream, and `reset()`. The
//!   bytes depend on how the caller chunks input and output, so the call
//!   sequence must be replayed, not just the input.
//! * [`compress_like_lucene_high_compression`] and
//!   [`LuceneHighCompressionCompressor`] are Lucene 4.7.2's
//!   `CompressionMode.HIGH_COMPRESSION` compressor, which Oak's
//!   `compressingCodec` uses for stored fields and term vectors.
//! * [`Inflater`] behaves as `java.util.zip.Inflater` call for call: raw or
//!   zlib-wrapped input, `needsInput`/`finished`/`needsDictionary`,
//!   `getRemaining`, the byte counts, and zlib's verdict
//!   (`DataFormatException` message) on damaged input at the call where
//!   zlib meets it.
//! * [`inflate`] decompresses a whole input through an [`Inflater`].
//!
//! Preset dictionaries are not supported: no caller here sets one.

mod adler32;
mod deflate;
mod deflater;
mod inflate;
mod inflater;
mod lucene;
mod trees;

#[cfg(test)]
mod vector_inputs;
#[cfg(test)]
mod vector_tests;

pub use deflate::Strategy;
pub use deflater::{CompressionLevel, DeflateStreamError, Deflater, FlushMode};
pub use inflater::{InflateError, InflateOutcome, Inflater, inflate};
pub use lucene::{LuceneHighCompressionCompressor, compress_like_lucene_high_compression};

/// Whether a stream carries the zlib wrapper (RFC 1950) or is raw deflate
/// (RFC 1951): Java's `nowrap` flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrapper {
    /// `nowrap = true`: raw deflate data, no header or trailer.
    Raw,
    /// `nowrap = false`: a 2-byte header and an Adler-32 trailer.
    Zlib,
}
