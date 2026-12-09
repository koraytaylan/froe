//! zlib deflate as the pinned image's JDK runs it, byte for byte.
//!
//! The image (`docker.io/apache/sling@sha256:8722cd66…`) runs Temurin
//! 21.0.10+7, whose `libzip.so` carries its own zlib — it has no `libz.so`
//! dependency and embeds the `deflate 1.3.1` copyright string — built from
//! `src/java.base/share/native/libzip/zlib/` at jdk21u tag `jdk-21.0.10+7`
//! (zlib 1.3.1, without `LIT_MEM`, `UNALIGNED_OK`, `FASTEST` or
//! `ZLIB_DEBUG`). This module ports that deflate and the
//! `java.util.zip.Deflater` driver around it:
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
//! * [`inflate`] decompresses with zlib's verdicts on damaged input.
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
mod lucene;
mod trees;

#[cfg(test)]
mod vector_inputs;
#[cfg(test)]
mod vector_tests;

pub use deflate::Strategy;
pub use inflate::{InflateError, InflateOutcome, inflate};
pub use java_deflater::{CompressionLevel, DeflateStreamError, Deflater, FlushMode, Wrapper};
pub use lucene::{LuceneHighCompressionCompressor, compress_like_lucene_high_compression};
