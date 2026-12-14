//! `java.io.BufferedInputStream`, and the one a `TikaInputStream` puts over
//! a zip entry ([`BufferedEntry`]).
//!
//! Spec: `docs/clean-room/spec-java-zip.md` §4. Public reference: the Java
//! SE 21 Javadoc of `BufferedInputStream` (mark and reset, `read(byte[],
//! int, int)` repeating reads of the source until the request is met, the
//! source ends or its `available()` is 0). The fill, compaction and growth
//! rules below were checked against the `wp6-zip` `buffered` probes, which
//! log every request the stream makes of a scripted source. Written
//! clean-room; no JDK or prior-port source consulted.

use super::{IO_EXCEPTION, ZipError};

/// What a [`Buffered`] stream reads from.
pub(super) trait Source {
    /// `read(buffer, 0, buffer.len())`: `None` at the end.
    fn read(&mut self, buffer: &mut [u8]) -> Result<Option<usize>, ZipError>;
    /// `available()`.
    fn available(&mut self) -> usize;
    /// `skip(count)` (only the probe replay calls `BufferedInputStream.skip`).
    #[cfg(test)]
    fn skip(&mut self, count: u64) -> u64;
}

/// A `BufferedInputStream` over `S`.
pub(super) struct Buffered<S> {
    pub(super) source: S,
    buffer: Vec<u8>,
    /// Valid bytes in `buffer`.
    count: usize,
    /// The next byte to deliver.
    position: usize,
    /// The marked position, if a mark is set.
    mark: Option<usize>,
    mark_limit: usize,
}

impl<S: Source> Buffered<S> {
    /// `new BufferedInputStream(source, size)`.
    pub(super) fn new(source: S, size: usize) -> Self {
        Self {
            source,
            buffer: vec![0; size],
            count: 0,
            position: 0,
            mark: None,
            mark_limit: 0,
        }
    }

    /// Reads more of the source into the buffer, keeping a marked region
    /// within its limit.
    fn fill(&mut self) -> Result<(), ZipError> {
        match self.mark {
            None => self.position = 0,
            Some(mark) if self.position >= self.buffer.len() => {
                if mark > 0 {
                    self.buffer.copy_within(mark..self.position, 0);
                    self.position -= mark;
                    self.mark = Some(0);
                } else if self.buffer.len() >= self.mark_limit {
                    self.mark = None;
                    self.position = 0;
                } else {
                    let grown = (self.position * 2).min(self.mark_limit);
                    self.buffer.resize(grown, 0);
                }
            }
            Some(_) => {}
        }
        self.count = self.position;
        let start = self.position;
        if let Some(read) = self.source.read(&mut self.buffer[start..])?
            && read > 0
        {
            self.count = start + read;
        }
        Ok(())
    }

    /// `read()`: the next byte, `None` at the end.
    #[cfg(test)]
    pub(super) fn read_byte(&mut self) -> Result<Option<u8>, ZipError> {
        if self.position >= self.count {
            self.fill()?;
            if self.position >= self.count {
                return Ok(None);
            }
        }
        let byte = self.buffer[self.position];
        self.position += 1;
        Ok(Some(byte))
    }

    /// One pass: buffered bytes, else one fill (or, with no mark and a
    /// request as large as the buffer, one read straight from the source).
    fn read_once(&mut self, output: &mut [u8]) -> Result<Option<usize>, ZipError> {
        if self.position >= self.count {
            if output.len() >= self.buffer.len() && self.mark.is_none() {
                return self.source.read(output);
            }
            self.fill()?;
            if self.position >= self.count {
                return Ok(None);
            }
        }
        let count = output.len().min(self.count - self.position);
        output[..count].copy_from_slice(&self.buffer[self.position..self.position + count]);
        self.position += count;
        Ok(Some(count))
    }

    /// `read(output, 0, output.len())`.
    pub(super) fn read(&mut self, output: &mut [u8]) -> Result<Option<usize>, ZipError> {
        if output.is_empty() {
            return Ok(Some(0));
        }
        let mut total = 0;
        loop {
            match self.read_once(&mut output[total..])? {
                Some(count) if count > 0 => total += count,
                other => return Ok(if total == 0 { other } else { Some(total) }),
            }
            if total >= output.len() || self.source.available() == 0 {
                return Ok(Some(total));
            }
        }
    }

    /// `skip(count)`.
    #[cfg(test)]
    pub(super) fn skip(&mut self, count: u64) -> Result<u64, ZipError> {
        if count == 0 {
            return Ok(0);
        }
        if self.position >= self.count {
            if self.mark.is_none() {
                return Ok(self.source.skip(count));
            }
            self.fill()?;
            if self.position >= self.count {
                return Ok(0);
            }
        }
        let skipped = count.min((self.count - self.position) as u64);
        self.position += skipped as usize;
        Ok(skipped)
    }

    /// `available()`.
    pub(super) fn available(&mut self) -> usize {
        let buffered = self.count - self.position;
        buffered
            .saturating_add(self.source.available())
            .min(i32::MAX as usize)
    }

    /// `mark(limit)`.
    pub(super) fn mark(&mut self, limit: usize) {
        self.mark_limit = limit;
        self.mark = Some(self.position);
    }

    /// `reset()`.
    pub(super) fn reset(&mut self) -> Result<(), ZipError> {
        let Some(mark) = self.mark else {
            return Err(ZipError::new(IO_EXCEPTION, "Resetting to invalid mark"));
        };
        self.position = mark;
        Ok(())
    }

    /// Bytes read from the source and not yet delivered.
    fn buffered(&self) -> usize {
        self.count - self.position
    }
}

/// How a zip entry's data ends for reads past it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DataEnd {
    /// Each read returns -1.
    Ends,
    /// Each read throws (the entry stays open: a DEFLATED entry's end, a
    /// truncated entry).
    Throws,
    /// The read that reaches the end takes the rest of the data and throws
    /// instead of returning it; later ones return -1 (a STORED entry whose
    /// CRC check fails, closing it).
    ThrowsOnce,
}

/// A read of a [`BufferedEntry`] threw: the entry's data ends in an
/// exception, or a reset found no valid mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Threw;

/// A zip entry's data as the zip stream delivers it: a read stops at the
/// next point where the inflater ran out of input, and the end is as
/// [`DataEnd`] says.
struct EntrySource<'a> {
    length: usize,
    fills: &'a [u64],
    /// First index in `fills` not yet known to be `<= self.position`.
    fill_index: usize,
    end: DataEnd,
    /// A read at the end threw.
    threw: bool,
    /// How much of the entry has been read.
    position: usize,
    /// A read returned -1.
    ended: bool,
    /// Every read and `available()`, as `TikaZipProbe` logs the zip
    /// stream's under a script (`rLEN:RET`, `aN`).
    #[cfg(test)]
    log: Vec<String>,
}

impl Source for EntrySource<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> Result<Option<usize>, ZipError> {
        let result = self.read_entry(buffer);
        #[cfg(test)]
        self.log.push(match &result {
            Ok(Some(count)) => format!("r{}:{count}", buffer.len()),
            Ok(None) => format!("r{}:-1", buffer.len()),
            Err(_) => format!("r{}:!", buffer.len()),
        });
        result
    }

    fn available(&mut self) -> usize {
        let available = usize::from(!self.ended);
        #[cfg(test)]
        self.log.push(format!("a{available}"));
        available
    }

    #[cfg(test)]
    fn skip(&mut self, count: u64) -> u64 {
        let skipped = count.min((self.length - self.position) as u64);
        self.position += skipped as usize;
        skipped
    }
}

impl EntrySource<'_> {
    fn read_entry(&mut self, buffer: &mut [u8]) -> Result<Option<usize>, ZipError> {
        if buffer.is_empty() {
            return Ok(Some(0));
        }
        if self.position >= self.length {
            let throws = match self.end {
                DataEnd::Ends => false,
                DataEnd::Throws => true,
                DataEnd::ThrowsOnce => !self.threw,
            };
            if throws {
                self.threw = true;
                return Err(ZipError::new(IO_EXCEPTION, "the entry's end throws"));
            }
            self.ended = true;
            return Ok(None);
        }
        while let Some(&fill) = self.fills.get(self.fill_index) {
            if usize::try_from(fill).unwrap_or(usize::MAX) > self.position {
                break;
            }
            self.fill_index += 1;
        }
        let boundary = self
            .fills
            .get(self.fill_index)
            .map_or(self.length, |&fill| {
                usize::try_from(fill).unwrap_or(usize::MAX)
            })
            .min(self.length);
        let count = buffer.len().min(boundary - self.position);
        self.position += count;
        if self.end == DataEnd::ThrowsOnce && self.position == self.length {
            self.threw = true;
            return Err(ZipError::new(IO_EXCEPTION, "the entry's end throws"));
        }
        Ok(Some(count))
    }
}

/// The `TikaInputStream` an embedded parser gets for a zip entry: a
/// `BufferedInputStream` of 8,192 bytes over the zip stream's reads of the
/// entry, which only reports how many bytes each operation delivers (the
/// caller holds the entry's data).
pub(crate) struct BufferedEntry<'a> {
    stream: Buffered<EntrySource<'a>>,
}

/// The `TikaInputStream`'s initial buffer.
const BUFFER: usize = 8192;
/// How far the type detector looks: it marks, reads and resets this much.
const DETECTOR_PREFIX: usize = 65_536;
/// The steps a `TikaInputStream` skips in, by reading.
const SKIP_STEP: usize = 4096;

impl<'a> BufferedEntry<'a> {
    /// The stream over an entry of `length` bytes whose reads stop at
    /// `fills` (as [`super::ZipInputStream::fills`] records them) and
    /// whose data ends as `end` says.
    pub(crate) fn new(length: usize, fills: &'a [u64], end: DataEnd) -> Self {
        Self {
            stream: Buffered::new(
                EntrySource {
                    length,
                    fills,
                    fill_index: 0,
                    end,
                    threw: false,
                    position: 0,
                    ended: false,
                    #[cfg(test)]
                    log: Vec::new(),
                },
                BUFFER,
            ),
        }
    }

    /// The type detector's look: `mark(65536)`, reads until 64 KiB are in
    /// or the data ends, `reset()`. The reset is in a `finally`: a read
    /// that throws still rewinds the stream to the mark, and the bytes
    /// buffered before the throw stay there for the parser (probed in
    /// `wp6-zip/callers*`).
    ///
    /// # Errors
    ///
    /// [`Threw`] when a read or the reset throws.
    pub(crate) fn detect(&mut self) -> Result<(), Threw> {
        self.stream.mark(DETECTOR_PREFIX);
        let mut buffer = vec![0u8; DETECTOR_PREFIX];
        let mut filled = 0;
        let mut outcome = Ok(());
        while filled < DETECTOR_PREFIX {
            match self.stream.read(&mut buffer[filled..]) {
                Ok(Some(count)) => filled += count,
                Ok(None) => break,
                Err(_) => {
                    outcome = Err(Threw);
                    break;
                }
            }
        }
        let reset = self.stream.reset().map_err(|_| Threw);
        outcome.and(reset)
    }

    /// `mark(limit)`.
    pub(crate) fn mark(&mut self, limit: usize) {
        self.stream.mark(limit);
    }

    /// `read(new byte[length])`: how many bytes it delivers, `None` at the
    /// end.
    ///
    /// # Errors
    ///
    /// [`Threw`] when the read throws.
    pub(crate) fn read(&mut self, length: usize) -> Result<Option<usize>, Threw> {
        let mut buffer = vec![0u8; length];
        self.stream.read(&mut buffer).map_err(|_| Threw)
    }

    /// `reset()`.
    ///
    /// # Errors
    ///
    /// [`Threw`] when no valid mark is set.
    pub(crate) fn reset(&mut self) -> Result<(), Threw> {
        self.stream.reset().map_err(|_| Threw)
    }

    /// `TikaInputStream.skip(count)`: reads of at most 4,096 bytes until
    /// `count` are skipped or the data ends; how many were skipped.
    ///
    /// # Errors
    ///
    /// [`Threw`] when a read throws.
    pub(crate) fn skip(&mut self, count: usize) -> Result<usize, Threw> {
        let mut buffer = [0u8; SKIP_STEP];
        let mut skipped = 0;
        while skipped < count {
            let step = (count - skipped).min(SKIP_STEP);
            match self.stream.read(&mut buffer[..step]).map_err(|_| Threw)? {
                Some(read) => skipped += read,
                None => break,
            }
        }
        Ok(skipped)
    }

    /// `available()`: the buffered bytes plus the zip stream's 1 or 0.
    pub(crate) fn available(&mut self) -> usize {
        self.stream.available()
    }

    /// The zip stream reads and `available()` calls made since the last
    /// call.
    #[cfg(test)]
    pub(crate) fn take_log(&mut self) -> Vec<String> {
        std::mem::take(&mut self.stream.source.log)
    }

    /// How many of the entry's bytes the reader has taken.
    pub(crate) fn position(&self) -> usize {
        self.stream.source.position - self.stream.buffered()
    }
}

#[cfg(test)]
mod tests {
    use super::{BufferedEntry, DataEnd};

    #[test]
    fn many_small_fills_advance_in_linear_time_with_exact_boundaries() {
        // 60,000 monotonic fills (including 0, duplicates, 3-byte steps, and a trailing fill
        // beyond `length`) must complete in O(N) while stopping each source read at every boundary.
        let count = 60_000_usize;
        let step = 3_usize;
        let length = count * step;
        let mut fills = Vec::with_capacity(count + 3);
        fills.push(0);
        fills.push(0);
        for i in 1..count {
            let pos = (i * step) as u64;
            fills.push(pos);
            if i % 1000 == 0 {
                fills.push(pos);
            }
        }
        fills.push((length + 100) as u64);

        let mut stream = BufferedEntry::new(length, &fills, DataEnd::Ends);
        let mut total = 0_usize;
        while let Some(read) = stream.read(4096).expect("read succeeds") {
            assert!(read > 0);
            total += read;
        }
        assert_eq!(total, length);
        assert_eq!(stream.position(), length);

        let log = stream.take_log();
        let read_counts: Vec<&str> = log
            .iter()
            .filter_map(|entry| {
                entry
                    .strip_prefix("r4096:")
                    .or_else(|| entry.strip_prefix("r8192:"))
            })
            .collect();
        // `Buffered::read(4096)` uses the 8192-byte internal buffer (since `4096 < 8192`),
        // stopping each source read at each 3-byte fill boundary; then `available() == 1`
        // triggers one `-1` before `read(4096)` returns `Some(remainder)`, and the final
        // `read(4096)` sees the second `-1`.
        assert_eq!(read_counts.len(), count + 2);
        assert!(read_counts[..count].iter().all(|&ret| ret == "3"));
        assert_eq!(&read_counts[count..], ["-1", "-1"]);
    }
}
