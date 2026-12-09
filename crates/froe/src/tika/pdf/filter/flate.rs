//! `FlateFilter.decode` and its `decompress` (`PDFBox` 2.0.35): skip two
//! bytes, inflate the rest raw in 2048-byte input reads and 1024-byte
//! `inflate` calls, keep what earlier calls produced when a later one hits
//! a `DataFormatException`, and throw when the first productive call would.

use super::inflate::{Inflater, Stop};
use super::predictor::Sink;
use crate::tika::pdf::cos::{PdfError, PdfResult};

/// The `byte[] buf` `decompress` reads its input into.
const INPUT_BUFFER: usize = 2048;
/// The `byte[] res` every `inflate` call writes into.
const OUTPUT_BUFFER: usize = 1024;

/// `FlateFilter.decompress(in, out)` followed by `out.flush()`.
pub(super) fn decompress(encoded: &[u8], sink: &mut Sink) -> PdfResult<()> {
    // in.read(); in.read(): the zlib header, unchecked.
    let data = encoded.get(2..).unwrap_or_default();
    let mut limit = data.len().min(INPUT_BUFFER);
    if limit > 0 {
        let mut inflater = Inflater::new();
        let mut data_written = false;
        loop {
            let before = inflater.output.len();
            let stop = match inflater.inflate(&data[..limit], OUTPUT_BUFFER) {
                Ok(stop) => stop,
                // "premature end of stream": the earlier calls' output stays.
                Err(_) if data_written => break,
                Err(message) => {
                    return Err(PdfError::Io(format!(
                        "java.util.zip.DataFormatException: {message}"
                    )));
                }
            };
            let produced = inflater.output.len() - before;
            if produced != 0 {
                sink.write(&inflater.output[before..])?;
                data_written = true;
                continue;
            }
            // finished() || needsDictionary() || in.available() == 0
            if stop == Stop::StreamEnd || limit == data.len() {
                break;
            }
            limit = (limit + INPUT_BUFFER).min(data.len());
        }
    }
    sink.flush()
}
