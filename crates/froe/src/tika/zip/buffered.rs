//! The `TikaInputStream` a container hands a zip entry's parser: a
//! `BufferedInputStream` (8 KiB to start) over the `ZipInputStream`, as the
//! JDK 21 class reads, marks, resets and refills it.
//!
//! The entry's data is known (`bytes`), and so is where the inflater ran
//! out of input (`fills`: the output so far at each `InflaterInputStream`
//! fill), which bounds what one read of the zip stream delivers: what the
//! input it holds inflates to, up to the request. A stored entry's read
//! gets all it asks for. Past the data a read returns `-1`, or throws where
//! the entry's end does (a bad CRC or size).

/// The `IOException` a read of the zip stream threw (or `reset` found the
/// mark gone).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Threw;

/// The zip stream beneath the buffer, from one entry's point of view.
struct ZipSource<'a> {
    length: usize,
    fills: &'a [u64],
    throws: bool,
    delivered: usize,
    /// `entryEOF`: a read returned `-1`.
    eof: bool,
}

impl ZipSource<'_> {
    /// `ZipInputStream.read(b, off, len)`: `None` for `-1`.
    fn read(&mut self, len: usize) -> Result<Option<usize>, Threw> {
        if self.delivered >= self.length {
            if self.throws {
                return Err(Threw);
            }
            self.eof = true;
            return Ok(None);
        }
        let delivered = self.delivered as u64;
        let next = self
            .fills
            .iter()
            .copied()
            .find(|&fill| fill > delivered)
            .map_or(self.length, |fill| (fill as usize).min(self.length));
        let count = len.min(next - self.delivered);
        self.delivered += count;
        Ok(Some(count))
    }

    /// `ZipInputStream.available()`: 1 until a read returned `-1`.
    fn available(&self) -> usize {
        usize::from(!self.eof)
    }
}

/// `BufferedInputStream` over the zip stream, with `TikaInputStream`'s
/// `skip`. Positions are offsets into the entry's data: the buffer's
/// `count` bytes start at `start`, and always end where the zip stream
/// stands.
pub(crate) struct BufferedEntry<'a> {
    source: ZipSource<'a>,
    capacity: usize,
    start: usize,
    count: usize,
    pos: usize,
    markpos: Option<usize>,
    marklimit: usize,
}

impl<'a> BufferedEntry<'a> {
    /// `TikaInputStream.get(new CloseShieldInputStream(zip))` over an entry
    /// of `length` bytes that `fills` bounds and that ends in a throw where
    /// `throws`.
    pub(crate) fn new(length: usize, fills: &'a [u64], throws: bool) -> Self {
        Self {
            source: ZipSource {
                length,
                fills,
                throws,
                delivered: 0,
                eof: false,
            },
            capacity: 8192,
            start: 0,
            count: 0,
            pos: 0,
            markpos: None,
            marklimit: 0,
        }
    }

    /// The offset in the entry's data the next read starts at.
    pub(crate) fn position(&self) -> usize {
        self.start + self.pos
    }

    /// `fill()`.
    fn fill(&mut self) -> Result<(), Threw> {
        match self.markpos {
            None => self.pos = 0,
            Some(markpos) if self.pos >= self.capacity => {
                if markpos > 0 {
                    self.start += markpos;
                    self.pos -= markpos;
                    self.markpos = Some(0);
                } else if self.capacity >= self.marklimit {
                    self.markpos = None;
                    self.pos = 0;
                } else {
                    // `ArraysSupport.newLength(pos, 1, pos)`, capped.
                    self.capacity = (self.pos * 2).min(self.marklimit);
                }
            }
            Some(_) => {}
        }
        self.count = self.pos;
        self.start = self.source.delivered - self.count;
        if let Some(count) = self.source.read(self.capacity - self.pos)? {
            self.count += count;
        }
        Ok(())
    }

    /// `read1(b, off, len)`: `None` for `-1`.
    fn read1(&mut self, len: usize) -> Result<Option<usize>, Threw> {
        if self.count <= self.pos {
            if len >= self.capacity && self.markpos.is_none() {
                // The buffer is bypassed and left empty.
                let read = self.source.read(len)?;
                self.start = self.source.delivered;
                self.count = 0;
                self.pos = 0;
                return Ok(read);
            }
            self.fill()?;
            if self.count <= self.pos {
                return Ok(None);
            }
        }
        let count = (self.count - self.pos).min(len);
        self.pos += count;
        Ok(Some(count))
    }

    /// `read(b, off, len)` with `len > 0`: what it returns (`None` for
    /// `-1`), or its throw. The bytes it read are the entry's from
    /// [`Self::position`] as it stood.
    pub(crate) fn read(&mut self, len: usize) -> Result<Option<usize>, Threw> {
        let mut total = 0;
        loop {
            match self.read1(len - total)? {
                None => return Ok((total > 0).then_some(total)),
                Some(count) => total += count,
            }
            if total >= len || self.source.available() == 0 {
                return Ok(Some(total));
            }
        }
    }

    /// `available()`.
    pub(crate) fn available(&self) -> usize {
        self.count - self.pos + self.source.available()
    }

    /// `mark(readlimit)`.
    pub(crate) fn mark(&mut self, limit: usize) {
        self.marklimit = limit;
        self.markpos = Some(self.pos);
    }

    /// `reset()`: the `IOException` of a mark that is gone.
    pub(crate) fn reset(&mut self) -> Result<(), Threw> {
        let markpos = self.markpos.ok_or(Threw)?;
        self.pos = markpos;
        Ok(())
    }

    /// `TikaInputStream.skip(n)`: `IOUtils.skip` reads 4 KiB at a time.
    pub(crate) fn skip(&mut self, n: usize) -> Result<usize, Threw> {
        let mut remain = n;
        while remain > 0 {
            match self.read(remain.min(4096))? {
                None => break,
                Some(count) => remain -= count,
            }
        }
        Ok(n - remain)
    }

    /// The type detector's look at the first 64 KiB (`mark`, the reads of
    /// `readMagicHeader`, `reset`), as `TikaInputStream` takes it first.
    pub(crate) fn detect(&mut self) -> Result<(), Threw> {
        const PREFIX: usize = 64 * 1024;
        self.mark(PREFIX);
        let mut total = 0;
        while total < PREFIX {
            match self.read(PREFIX - total)? {
                None => break,
                Some(count) => total += count,
            }
        }
        self.reset()
    }
}

#[cfg(test)]
mod tests {
    use super::{BufferedEntry, Threw};

    #[test]
    fn the_detector_fills_the_buffer_and_rewinds() {
        let mut stream = BufferedEntry::new(100_000, &[], false);
        stream.detect().expect("detect");
        assert_eq!(stream.position(), 0);
        assert_eq!(stream.available(), 65_536 + 1);
        // A read past the buffer refills it from the zip stream.
        assert_eq!(stream.read(70_000), Ok(Some(70_000)));
        assert_eq!(stream.position(), 70_000);
        assert_eq!(stream.read(40_000), Ok(Some(30_000)));
        assert_eq!(stream.read(1), Ok(None));
        assert_eq!(stream.available(), 0);
    }

    #[test]
    fn a_read_past_a_throwing_entry_throws() {
        let mut stream = BufferedEntry::new(70_000, &[], true);
        stream.detect().expect("detect");
        assert_eq!(stream.read(70_000), Ok(Some(70_000)));
        assert_eq!(stream.read(1), Err(Threw));
        let mut stream = BufferedEntry::new(70_000, &[], true);
        stream.detect().expect("detect");
        // The partial read is lost with the throw.
        assert_eq!(stream.read(70_001), Err(Threw));
    }

    #[test]
    fn a_read_stops_where_the_inflater_ran_out_of_input_only_if_asked_for_less() {
        let mut stream = BufferedEntry::new(100, &[0, 30, 60], false);
        stream.mark(1);
        assert_eq!(stream.read(10), Ok(Some(10)));
        assert_eq!(stream.position(), 10);
        // `read` goes on while the zip stream has more.
        assert_eq!(stream.read(80), Ok(Some(80)));
        assert_eq!(stream.read(80), Ok(Some(10)));
    }

    #[test]
    fn a_mark_outgrown_is_gone() {
        let mut stream = BufferedEntry::new(100_000, &[], false);
        stream.mark(10);
        assert_eq!(stream.read(9000), Ok(Some(9000)));
        assert_eq!(stream.read(9000), Ok(Some(9000)));
        assert_eq!(stream.reset(), Err(Threw));
    }
}
