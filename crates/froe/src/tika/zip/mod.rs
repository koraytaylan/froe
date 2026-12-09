//! The image's `java.util.zip` as Tika's container parsers use it:
//! `ZipInputStream` over the binary's bytes, inflating through the JDK's
//! bundled zlib 1.3.1.
//!
//! * `inflate`, `inffast`, `inftrees`: zlib's `inflate.c`,
//!   `inffast.c` and `inftrees.c`, raw and zlib-wrapped streams.
//! * `Inflater`: `java.util.zip.Inflater` (JDK 21.0.10), reusable by any
//!   port that inflates as Java does — `Inflater::new(nowrap)`,
//!   `set_input`, `inflate`, `needs_input`, `finished`, `remaining`,
//!   `bytes_read`/`bytes_written`, `reset`.
//! * `ZipInputStream`: `java.util.zip.ZipInputStream` over a byte array:
//!   `next_entry`, `read`, and `ZipInputStream::read_entry`, which reads
//!   an entry to its end and says how the reads ended (`EntryEnd`).
//!
//! Oak hands Tika a stream, not a file (`TikaInputStream.get(stream)` has
//! no file and no open container), so the parsers take the
//! `ZipInputStream` branch and `ZipFile` is never reached.

mod inffast;
mod inflate;
mod inflater;
mod inftrees;
mod stream;
#[cfg(test)]
mod tests;

#[allow(
    unused_imports,
    reason = "the inflater is for any port that inflates as Java does"
)]
pub(crate) use inflater::{DataFormatError, Inflater};
pub(crate) use stream::{EntryEnd, ZipEntry, ZipInputStream};

/// Every entry of a well-formed zip archive, as `(name, bytes)` in archive
/// order — `ZipInputStream` read to the end. froe's tests keep their
/// vector corpora in such archives.
///
/// # Errors
///
/// The `ZipInputStream` exception (`class: message`) of a malformed or
/// truncated archive.
pub fn read_archive(data: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut stream = ZipInputStream::new(data);
    let mut entries = Vec::new();
    while let Some(entry) = stream.next_entry().map_err(|error| error.to_string())? {
        let read = stream.read_entry();
        match read.end {
            EntryEnd::Complete => entries.push((entry.name, read.bytes)),
            EntryEnd::ThrowsAfter(error) | EntryEnd::ThrowsWithin(error) => {
                return Err(error.to_string());
            }
            EntryEnd::Oversized => return Err(format!("{} is too large", entry.name)),
        }
    }
    Ok(entries)
}
