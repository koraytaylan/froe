//! `java.util.zip.ZipInputStream` as Tika reads a zip container, and the
//! `BufferedInputStream` a `TikaInputStream` puts over one of its entries.
//!
//! Spec: `docs/clean-room/spec-java-zip.md` §3 and §4. Public references:
//! the Java SE 21 Javadoc of `ZipInputStream`, `ZipEntry`, `ZipException`,
//! `InflaterInputStream`, `PushbackInputStream` and `BufferedInputStream`,
//! and PKWARE's APPNOTE.TXT (§4.3.7 local file header, §4.3.9 data
//! descriptor, §4.5.3 ZIP64 extra field). Probe corpus:
//! `tests/fixtures/clean-room/wp6-zip/` (`zip`, `names` and `buffered`
//! cases) and `tests/fixtures/tika/zip.zip`. Written clean-room; no JDK or
//! prior-port source consulted.
//!
//! The model keeps the source beneath the zip stream explicit: every read
//! the zip stream makes of it, with the size it asked for, is what decides
//! the position a `SecureContentHandler` weighs output against, and whether
//! a read asked past the end of the data.

mod buffered;
mod name;
mod source;
mod stream;

#[cfg(test)]
mod caller_tests;
#[cfg(test)]
mod probe_tests;
#[cfg(test)]
mod tests;

use std::fmt;

pub(crate) use buffered::{BufferedEntry, DataEnd, Threw};
pub(crate) use stream::{EntryEnd, ZipInputStream};

/// An exception the zip stream throws, as Java's `Throwable.toString()`
/// shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZipError {
    /// The exception's class name, e.g. `java.util.zip.ZipException`.
    pub class: &'static str,
    /// `getMessage()`, `None` for a null message.
    pub message: Option<String>,
}

impl ZipError {
    pub(crate) fn new(class: &'static str, message: impl Into<String>) -> Self {
        Self {
            class,
            message: Some(message.into()),
        }
    }

    pub(crate) fn zip(message: impl Into<String>) -> Self {
        Self::new(ZIP_EXCEPTION, message)
    }

    pub(crate) fn eof() -> Self {
        Self {
            class: EOF_EXCEPTION,
            message: None,
        }
    }

    pub(crate) fn inflate_limit() -> Self {
        Self::new(IO_EXCEPTION, INFLATE_LIMIT_MESSAGE)
    }

    pub(crate) fn is_inflate_limit(&self) -> bool {
        self.class == IO_EXCEPTION && self.message.as_deref() == Some(INFLATE_LIMIT_MESSAGE)
    }
}

impl fmt::Display for ZipError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.message {
            Some(message) => write!(formatter, "{}: {message}", self.class),
            None => formatter.write_str(self.class),
        }
    }
}

impl std::error::Error for ZipError {}

pub(crate) const ZIP_EXCEPTION: &str = "java.util.zip.ZipException";
pub(crate) const EOF_EXCEPTION: &str = "java.io.EOFException";
pub(crate) const IO_EXCEPTION: &str = "java.io.IOException";
pub(crate) const ILLEGAL_ARGUMENT: &str = "java.lang.IllegalArgumentException";
/// Maximum total inflated bytes accepted for buffered ZIP entries or archives (64 MiB).
pub(crate) const MAX_INFLATED_BYTES: usize = 64 * 1024 * 1024;
/// Maximum total inflated bytes streamed across an unbuffered entry or archive (384 MiB).
pub(crate) const MAX_STREAMED_BYTES: usize = 384 * 1024 * 1024;
const INFLATE_LIMIT_MESSAGE: &str = "inflated entry exceeds limit";

/// What `getNextEntry` returns: the local header's view of an entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZipEntry {
    /// `getName()`.
    pub name: String,
    /// `getMethod()`: 0 stored, 8 deflated, or whatever the header says.
    pub method: u16,
    /// `getSize()`: -1 when a data descriptor follows the data.
    pub size: i64,
    /// `getCompressedSize()`: -1 when a data descriptor follows the data.
    pub compressed_size: i64,
    /// `getCrc()`: -1 when a data descriptor follows the data.
    pub crc: i64,
}

/// Every entry of `archive` with its data, read as `ZipInputStream` reads
/// it.
///
/// # Errors
///
/// The first exception the stream throws.
pub fn read_archive(archive: &[u8]) -> Result<Vec<(String, Vec<u8>)>, ZipError> {
    let mut zip = ZipInputStream::new(archive);
    let mut entries = Vec::new();
    let mut buffer = vec![0u8; 8192];
    let mut total_inflated = 0_usize;
    while let Some(entry) = zip.next_entry()? {
        let mut data = Vec::new();
        while let Some(count) = zip.read(&mut buffer)? {
            total_inflated = total_inflated.saturating_add(count);
            if total_inflated > MAX_INFLATED_BYTES {
                return Err(ZipError::inflate_limit());
            }
            data.extend_from_slice(&buffer[..count]);
        }
        entries.push((entry.name, data));
    }
    Ok(entries)
}
