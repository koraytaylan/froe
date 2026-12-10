//! `java.io.BufferedReader` (spec §2.5, and its Javadoc): an 8,192-unit
//! buffer filled by one read of the reader under it, `mark`/`reset`,
//! `readLine`, and `read(cbuf, off, len)`, which reads on while the
//! reader under it is `ready()`.
//!
//! Written clean-room; no JDK or prior-port source consulted.

/// The default buffer size.
const SIZE: usize = 8192;

/// A `java.io.Reader` a `BufferedReader` reads from.
pub(crate) trait UnitSource {
    /// The reader's `IOException`.
    type Error;

    /// `read(cbuf, off, len)` into all of `out` (never empty): how many
    /// units, `None` at the end.
    fn read(&mut self, out: &mut [u16]) -> Result<Option<usize>, Self::Error>;

    /// `ready()`.
    fn ready(&mut self) -> Result<bool, Self::Error>;
}

/// Why `reset()` threw its `IOException`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResetError {
    /// `Stream not marked`: no mark was ever set.
    NotMarked,
    /// `Mark invalid`: a fill dropped the mark.
    Invalid,
}

#[cfg(test)]
impl ResetError {
    /// The exception's message.
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::NotMarked => "Stream not marked",
            Self::Invalid => "Mark invalid",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    Unset,
    Invalid,
    At { position: usize, limit: usize },
}

/// A `BufferedReader`'s state; the reader under it is passed to each call.
pub(crate) struct BufferedReader {
    buffer: Vec<u16>,
    /// The next unit to hand out.
    position: usize,
    /// The end of the buffered units.
    count: usize,
    mark: Mark,
    /// A `readLine` ended at `\r`: a `\n` next is part of that terminator.
    skip_lf: bool,
    /// `skip_lf` as it was at the mark.
    marked_skip_lf: bool,
}

impl Default for BufferedReader {
    fn default() -> Self {
        Self::new()
    }
}

impl BufferedReader {
    /// An empty reader with the default buffer.
    pub(crate) fn new() -> Self {
        Self {
            buffer: vec![0; SIZE],
            position: 0,
            count: 0,
            mark: Mark::Unset,
            skip_lf: false,
            marked_skip_lf: false,
        }
    }

    /// Refills the buffer by one read of `inner`, keeping the marked units
    /// while the mark holds.
    fn fill<R: UnitSource>(&mut self, inner: &mut R) -> Result<(), R::Error> {
        let mut start = 0;
        if let Mark::At { position, limit } = self.mark {
            let kept = self.position - position;
            if kept >= limit {
                self.mark = Mark::Invalid;
            } else {
                if limit > self.buffer.len() {
                    self.buffer.resize(limit, 0);
                }
                self.buffer.copy_within(position..self.position, 0);
                self.mark = Mark::At { position: 0, limit };
                start = kept;
            }
        }
        self.position = start;
        self.count = start;
        loop {
            match inner.read(&mut self.buffer[start..])? {
                Some(0) => {}
                Some(read) => {
                    self.count = start + read;
                    return Ok(());
                }
                None => return Ok(()),
            }
        }
    }

    /// `read()`: the next unit, `None` at the end.
    pub(crate) fn read<R: UnitSource>(&mut self, inner: &mut R) -> Result<Option<u16>, R::Error> {
        loop {
            if self.position >= self.count {
                self.fill(inner)?;
                if self.position >= self.count {
                    return Ok(None);
                }
            }
            let unit = self.buffer[self.position];
            self.position += 1;
            if std::mem::take(&mut self.skip_lf) && unit == u16::from(b'\n') {
                continue;
            }
            return Ok(Some(unit));
        }
    }

    /// One read into `out`: from the buffer, or straight from `inner` for a
    /// large read with nothing buffered and no mark.
    fn read_once<R: UnitSource>(
        &mut self,
        inner: &mut R,
        out: &mut [u16],
    ) -> Result<Option<usize>, R::Error> {
        if self.position >= self.count {
            if out.len() >= self.buffer.len()
                && !matches!(self.mark, Mark::At { .. })
                && !self.skip_lf
            {
                return inner.read(out);
            }
            self.fill(inner)?;
        }
        if self.position >= self.count {
            return Ok(None);
        }
        if std::mem::take(&mut self.skip_lf) && self.buffer[self.position] == u16::from(b'\n') {
            self.position += 1;
            if self.position >= self.count {
                self.fill(inner)?;
            }
            if self.position >= self.count {
                return Ok(None);
            }
        }
        let count = out.len().min(self.count - self.position);
        out[..count].copy_from_slice(&self.buffer[self.position..self.position + count]);
        self.position += count;
        Ok(Some(count))
    }

    /// `read(cbuf, off, len)` into all of `out`: how many units, `None` at
    /// the end.
    pub(crate) fn read_into<R: UnitSource>(
        &mut self,
        inner: &mut R,
        out: &mut [u16],
    ) -> Result<Option<usize>, R::Error> {
        if out.is_empty() {
            return Ok(Some(0));
        }
        let Some(mut count) = self.read_once(inner, out)? else {
            return Ok(None);
        };
        while count < out.len() && inner.ready()? {
            match self.read_once(inner, &mut out[count..])? {
                Some(more) if more > 0 => count += more,
                _ => break,
            }
        }
        Ok(Some(count))
    }

    /// `readLine()`: the units before the next `\n`, `\r` or `\r\n`;
    /// `None` at the end.
    #[cfg(test)]
    pub(crate) fn read_line<R: UnitSource>(
        &mut self,
        inner: &mut R,
    ) -> Result<Option<Vec<u16>>, R::Error> {
        let mut line: Vec<u16> = Vec::new();
        let mut omit_lf = self.skip_lf;
        loop {
            if self.position >= self.count {
                self.fill(inner)?;
            }
            if self.position >= self.count {
                return Ok((!line.is_empty()).then_some(line));
            }
            if omit_lf && self.buffer[self.position] == u16::from(b'\n') {
                self.position += 1;
            }
            self.skip_lf = false;
            omit_lf = false;
            let rest = &self.buffer[self.position..self.count];
            if let Some(at) = rest
                .iter()
                .position(|&unit| unit == u16::from(b'\n') || unit == u16::from(b'\r'))
            {
                line.extend_from_slice(&rest[..at]);
                self.skip_lf = rest[at] == u16::from(b'\r');
                self.position += at + 1;
                return Ok(Some(line));
            }
            line.extend_from_slice(rest);
            self.position = self.count;
        }
    }

    /// `ready()`: units are buffered, or the reader under it is ready.
    #[cfg(test)]
    pub(crate) fn ready<R: UnitSource>(&mut self, inner: &mut R) -> Result<bool, R::Error> {
        if self.skip_lf {
            if self.position >= self.count && inner.ready()? {
                self.fill(inner)?;
            }
            if self.position < self.count {
                if self.buffer[self.position] == u16::from(b'\n') {
                    self.position += 1;
                }
                self.skip_lf = false;
            }
        }
        Ok(self.position < self.count || inner.ready()?)
    }

    /// `mark(limit)`.
    pub(crate) fn mark(&mut self, limit: usize) {
        self.mark = Mark::At {
            position: self.position,
            limit,
        };
        self.marked_skip_lf = self.skip_lf;
    }

    /// `reset()`.
    pub(crate) fn reset(&mut self) -> Result<(), ResetError> {
        match self.mark {
            Mark::Unset => Err(ResetError::NotMarked),
            Mark::Invalid => Err(ResetError::Invalid),
            Mark::At { position, .. } => {
                self.position = position;
                self.skip_lf = self.marked_skip_lf;
                Ok(())
            }
        }
    }
}
