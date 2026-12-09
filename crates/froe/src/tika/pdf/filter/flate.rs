//! `FlateFilter.decode` and its `decompress` (`PDFBox` 2.0.35): skip two
//! bytes, inflate the rest raw in 2048-byte input reads and 1024-byte
//! `inflate` calls, keep what earlier calls produced when a later one hits
//! a `DataFormatException`, and throw when the first productive call would.
//!
//! The `Inflater` is [`crate::zlib::Inflater`], the image's zlib behind
//! `java.util.zip.Inflater`: which call throws, and so how much output
//! survives a damaged stream, depends on those buffer sizes.

use super::predictor::Sink;
use crate::tika::pdf::cos::{PdfError, PdfResult};
use crate::zlib::{Inflater, Wrapper};

/// The `byte[] buf` `decompress` reads its input into.
const INPUT_BUFFER: usize = 2048;
/// The `byte[] res` every `inflate` call writes into.
const OUTPUT_BUFFER: usize = 1024;

/// `FlateFilter.decompress(in, out)` followed by `out.flush()`.
pub(super) fn decompress(encoded: &[u8], sink: &mut Sink) -> PdfResult<()> {
    // in.read(); in.read(): the zlib header, unchecked.
    let mut unread = encoded.get(2..).unwrap_or_default();
    let first = read(&mut unread);
    if !first.is_empty() {
        // `new Inflater(true)`: raw, so the header skip above stands and
        // the Adler-32 trailer is never checked.
        let mut inflater = Inflater::new(Wrapper::Raw);
        inflater.set_input(first);
        let mut result = [0u8; OUTPUT_BUFFER];
        let mut data_written = false;
        loop {
            let count = match inflater.inflate(&mut result) {
                Ok(count) => count,
                // "premature end of stream": the earlier calls' output stays.
                Err(_) if data_written => break,
                Err(error) => {
                    return Err(PdfError::Io(format!(
                        "java.util.zip.DataFormatException: {}",
                        error.zlib_message()
                    )));
                }
            };
            if count != 0 {
                sink.write(&result[..count])?;
                data_written = true;
                continue;
            }
            // finished() || needsDictionary() || in.available() == 0
            if inflater.finished() || inflater.needs_dictionary() || unread.is_empty() {
                break;
            }
            inflater.set_input(read(&mut unread));
        }
    }
    sink.flush()
}

/// `in.read(buf)` on the `ByteArrayInputStream`: up to [`INPUT_BUFFER`]
/// bytes off the front of `unread`.
fn read<'a>(unread: &mut &'a [u8]) -> &'a [u8] {
    let (taken, rest) = unread.split_at(unread.len().min(INPUT_BUFFER));
    *unread = rest;
    taken
}
