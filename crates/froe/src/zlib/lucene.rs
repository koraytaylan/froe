//! Lucene 4.7.2's `CompressionMode.HIGH_COMPRESSION` compressor, as embedded
//! in the image's `oak-lucene` 1.90.0 bundle
//! (`org/apache/lucene/codecs/compressing/CompressionMode$DeflateCompressor`).
//!
//! `HIGH_COMPRESSION.newCompressor()` is `new DeflateCompressor(9)`, which
//! holds `new Deflater(9)` — level 9, *zlib-wrapped* (`nowrap` is false) —
//! and a 64-byte output array. `compress(bytes, off, len, out)` does, per
//! the bytecode:
//!
//! ```text
//! compressor.reset(); compressor.setInput(bytes, off, len); compressor.finish();
//! if (compressor.needsInput()) { out.writeVInt(0); return; }   // len == 0
//! int totalCount = 0;
//! for (;;) {
//!   int count = compressor.deflate(compressed, totalCount, compressed.length - totalCount);
//!   totalCount += count;
//!   if (compressor.finished()) break;
//!   compressed = ArrayUtil.grow(compressed);   // grow(a, a.length + 1)
//! }
//! out.writeVInt(totalCount); out.writeBytes(compressed, totalCount);
//! ```
//!
//! The `Deflater` and the grown array live as long as the compressor (one
//! per stored-fields or term-vectors writer), so a compressor that is reused
//! starts each call with the array its previous call grew to. The output
//! chunking that follows from that cannot change level-9 bytes (only level
//! 0's block sizes depend on the output space), but it is reproduced anyway.
//!
//! `ArrayUtil.oversize(minSize, 1)` on a 64-bit JVM (the image's) rounds
//! `minSize + max(minSize >> 3, 3)` up to a multiple of 8.

use super::Wrapper;
use super::deflater::{CompressionLevel, Deflater, FlushMode};

/// The size of `DeflateCompressor.compressed` before any growth.
const INITIAL_OUTPUT_LENGTH: usize = 64;

/// A reusable `CompressionMode.HIGH_COMPRESSION` compressor: the state one
/// `DeflateCompressor` instance carries from call to call.
pub struct LuceneHighCompressionCompressor {
    deflater: Deflater,
    output_length: usize,
}

impl Default for LuceneHighCompressionCompressor {
    fn default() -> Self {
        Self::new()
    }
}

impl LuceneHighCompressionCompressor {
    /// `CompressionMode.HIGH_COMPRESSION.newCompressor()`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            deflater: Deflater::new(CompressionLevel::BEST_COMPRESSION, Wrapper::Zlib),
            output_length: INITIAL_OUTPUT_LENGTH,
        }
    }

    /// `compress(input, 0, input.len(), out)`: the bytes it writes to `out`
    /// — a `VInt` of the compressed length followed by the zlib stream, or
    /// the single byte 0 for empty input.
    #[must_use]
    pub fn compress(&mut self, input: &[u8]) -> Vec<u8> {
        self.deflater.reset();
        self.deflater.set_input(input);
        self.deflater.finish();
        if self.deflater.needs_input() {
            return vec![0];
        }
        let mut compressed = vec![0; self.output_length];
        let mut total = 0;
        loop {
            // `finish()` makes every call `Z_FINISH` and no parameter
            // change is pending, the only paths to `Z_STREAM_ERROR`.
            let count = self
                .deflater
                .deflate(&mut compressed[total..], FlushMode::None)
                .unwrap_or_default();
            total += count;
            if self.deflater.finished() {
                break;
            }
            compressed.resize(oversize(compressed.len() + 1), 0);
        }
        self.output_length = compressed.len();
        let mut written = Vec::with_capacity(total + 5);
        write_variable_int(&mut written, total as u32);
        written.extend_from_slice(&compressed[..total]);
        written
    }
}

/// [`LuceneHighCompressionCompressor::compress`] on a fresh compressor.
#[must_use]
pub fn compress_like_lucene_high_compression(input: &[u8]) -> Vec<u8> {
    LuceneHighCompressionCompressor::new().compress(input)
}

/// `ArrayUtil.oversize(minimum, 1)` on a 64-bit JVM.
fn oversize(minimum: usize) -> usize {
    let extra = (minimum >> 3).max(3);
    (minimum + extra + 7) & !7
}

/// `DataOutput.writeVInt`.
fn write_variable_int(output: &mut Vec<u8>, mut value: u32) {
    while value & !0x7f != 0 {
        output.push((value & 0x7f) as u8 | 0x80);
        value >>= 7;
    }
    output.push(value as u8);
}

#[cfg(test)]
mod tests {
    use super::{compress_like_lucene_high_compression, oversize};

    #[test]
    fn empty_input_writes_a_zero_length() {
        assert_eq!(compress_like_lucene_high_compression(&[]), vec![0]);
    }

    #[test]
    fn grows_the_output_array_as_lucene_does() {
        assert_eq!(oversize(65), 80);
        assert_eq!(oversize(73), 88);
        assert_eq!(oversize(1), 8);
    }
}
