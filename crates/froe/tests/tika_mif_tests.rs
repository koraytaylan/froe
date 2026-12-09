//! froe's MIF extraction against the image's Tika `MIFParser`.
//!
//! The corpus (`tests/fixtures/tika/mif.zip`) is `gen_mif_isatab.py`'s
//! output and its `.expected` texts are what Tika 1.28.5 wrote inside the
//! running apache/sling:14 image (`extract.jsp`), from a
//! `ByteArrayInputStream`, whose `available()` answers what remains (so
//! `froe::tika::parse`, which assumes a segment store, is not run over
//! it: the long inputs read differently from a block list). One
//! comparison is refused: a write limit that cuts a surrogate pair, which
//! Oak indexes as a lone surrogate and a Rust `String` cannot hold.
//! `mif-blocklist.zip` holds the long-first-line inputs as Tika parsed them
//! from a stream answering `available()` with 0 (`blocklist.jsp`), as a
//! block-list segment binary does.

mod tika_leaf;

use froe::tika::mif::parse_mif_from;
use froe::tika::oakstream::BlobStream;
use froe::tika::{ExtractionError, Metadata, Options};

fn parse_remaining(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<String, ExtractionError> {
    parse_mif_from(
        content,
        media_type,
        metadata,
        options,
        BlobStream::Remaining,
    )
}

fn parse_block_list(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<String, ExtractionError> {
    parse_mif_from(
        content,
        media_type,
        metadata,
        options,
        BlobStream::BlockList,
    )
}

#[test]
fn mif_matches_the_images_tika() {
    tika_leaf::check_corpus("mif", parse_remaining, 1, false);
}

#[test]
fn mif_over_a_block_list_stream_matches_the_images_tika() {
    tika_leaf::check_corpus("mif-blocklist", parse_block_list, 0, false);
}
