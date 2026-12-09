//! `Lucene40LiveDocsFormat`: the `.del` file, a `BitVector` of the
//! segment's live documents.
//!
//! Read from Lucene 4.7.2 `org.apache.lucene.codecs.lucene40.BitVector`
//! (`write`, `isSparse`, `writeBits`, `writeClearedDgaps`) and checked byte
//! for byte against the files Oak 1.90.0's own `IndexWriter` writes for a
//! dropped document, at several sizes and densities.
//!
//! The file is `-2` as an `Int`, the codec header `BitVector` version 1,
//! then one of two bodies. **Dense:** the size, the live count, and every
//! byte of the vector — bit *i* of byte *i* / 8 is document *i*, lowest bit
//! first, and the bits past the size are cleared. **Sparse**, when ten
//! times the d-gap encoding's expected bit count is still below the size:
//! `-1`, the size, the live count, then for each byte that is not `0xff`
//! the gap from the previous such byte as a `VInt` and the byte itself,
//! until every cleared bit has been written.

use std::io::Write;

use crate::error::{Error, Result};
use crate::index::lucene::codec::data_output::CodecOutput;

/// `BitVector.CODEC`.
const CODEC: &str = "BitVector";

/// `BitVector.VERSION_CURRENT` in Lucene 4.7: `VERSION_DGAPS_CLEARED`.
const VERSION: i32 = 1;

/// The `.del` file of segment `segment` at deletion generation 1.
#[must_use]
pub fn live_documents_file_name(segment: &str) -> String {
    format!("{segment}_1.del")
}

/// Writes the live-documents vector of a segment of `size` documents
/// whose `deleted` documents — ascending, distinct — are not live.
///
/// # Errors
///
/// A deleted document outside the segment, and the sink's own failures.
pub fn write_live_documents<Sink: Write>(sink: Sink, size: i32, deleted: &[i32]) -> Result<Sink> {
    let length = usize::try_from(size).map_err(|_| Error::InvalidFormat {
        details: format!("a segment of {size} documents has no live-documents vector"),
    })?;
    let mut bits = vec![0xffu8; length.div_ceil(8)];
    if length % 8 != 0
        && let Some(last) = bits.last_mut()
    {
        *last &= (1u8 << (length % 8)) - 1;
    }
    for document in deleted {
        let at = usize::try_from(*document)
            .ok()
            .filter(|at| *at < length)
            .ok_or_else(|| Error::InvalidFormat {
                details: format!("document {document} is outside a segment of {size}"),
            })?;
        bits[at / 8] &= !(1u8 << (at % 8));
    }
    let cleared = i32::try_from(deleted.len()).map_err(|_| Error::InvalidFormat {
        details: "more deleted documents than an int counts".to_owned(),
    })?;
    let live = size - cleared;

    let mut output = CodecOutput::new(sink);
    output.write_int(-2)?;
    output.write_header(CODEC, VERSION)?;
    if is_sparse(bits.len(), size, cleared) {
        output.write_int(-1)?;
        output.write_int(size)?;
        output.write_int(live)?;
        write_cleared_gaps(&mut output, &bits, cleared)?;
    } else {
        output.write_int(size)?;
        output.write_int(live)?;
        output.write_bytes(&bits)?;
    }
    Ok(output.into_inner())
}

/// `BitVector.isSparse`.
fn is_sparse(byte_count: usize, size: i32, cleared: i32) -> bool {
    if cleared == 0 {
        return true;
    }
    let average_gap = byte_count / usize::try_from(cleared).unwrap_or(usize::MAX);
    let expected_gap_bytes: i64 = if average_gap <= 1 << 7 {
        1
    } else if average_gap <= 1 << 14 {
        2
    } else if average_gap <= 1 << 21 {
        3
    } else if average_gap <= 1 << 28 {
        4
    } else {
        5
    };
    let expected_bits = 32 + 8 * (expected_gap_bytes + 1) * i64::from(cleared);
    10 * expected_bits < i64::from(size)
}

/// `BitVector.writeClearedDgaps`.
fn write_cleared_gaps<Sink: Write>(
    output: &mut CodecOutput<Sink>,
    bits: &[u8],
    cleared: i32,
) -> Result<()> {
    let mut remaining = cleared;
    let mut last = 0usize;
    for (at, byte) in bits.iter().enumerate() {
        if remaining <= 0 {
            break;
        }
        if *byte != 0xff {
            let gap = i32::try_from(at - last).map_err(|_| Error::InvalidFormat {
                details: "a live-documents gap past an int".to_owned(),
            })?;
            output.write_vint(gap)?;
            output.write_byte(*byte)?;
            last = at;
            remaining -= 8 - i32::try_from(byte.count_ones()).unwrap_or(8);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(size: i32, deleted: &[i32]) -> String {
        use std::fmt::Write as _;
        let bytes = write_live_documents(Vec::new(), size, deleted).expect("write the vector");
        let mut text = String::new();
        for byte in bytes {
            write!(text, "{byte:02x}").expect("write to a string");
        }
        text
    }

    /// The bytes Oak 1.90.0's `IndexWriter` (Lucene 4.7.2) wrote as
    /// `_0_1.del` for each size and set of dropped documents.
    #[test]
    fn the_vector_is_lucene_s_own_bytes() {
        let header = "fffffffe3fd76c1709426974566563746f7200000001";
        let cases: [(i32, &[i32], &str); 6] = [
            (3, &[1], "000000030000000205"),
            (1000, &[500], "ffffffff000003e8000003e73eef"),
            (1000, &[3, 4, 5, 900], "ffffffff000003e8000003e400c770ef"),
            (17, &[1, 9, 16], "000000110000000efdfd00"),
            (8, &[7], "00000008000000077f"),
            (5000, &[1, 4999], "ffffffff000013880000138600fdf0047f"),
        ];
        for (size, deleted, body) in cases {
            assert_eq!(
                hex(size, deleted),
                format!("{header}{body}"),
                "{size} {deleted:?}"
            );
        }
    }
}
