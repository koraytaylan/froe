//! `java.io.BufferedReader` (spec §2.5) over any reader of UTF-16 units:
//! the units each call returns, and when it calls the reader under it.
//!
//! The reader keeps a store of 8,192 units. Units are handed out from the
//! store; once it is used up, one call of the reader below refills it.
//! A marked position keeps its units in the store until the read-ahead
//! limit has been passed at a refill; a limit beyond the store's size
//! grows the store. A line that ended at `\r` leaves a note that a `\n`
//! coming next belongs to it. The model was fitted to
//! `BufferedReaderProbe.java`'s logs of the calls a scripted reader saw.
//!
//! Specification: `docs/clean-room/spec-java-charsets.md` §2.5. Public
//! reference: the Java SE 21 Javadoc of `java.io.BufferedReader` and
//! `java.io.Reader`. Probe corpus:
//! `tests/fixtures/clean-room/wp4a-charsets/` (`BufferedReaderProbe.java`,
//! `buffered-reader.tsv.gz`, `buffered-reader-fuzz-seed-20261212.tsv.gz`;
//! `ReaderProbe.java`'s `br` cases). Written clean-room; no JDK or
//! prior-port source consulted.

/// The store's size before any mark grows it.
const STORE: usize = 8192;

#[cfg(test)]
const CR: u16 = 0x0d;
const LF: u16 = 0x0a;

/// A `java.io.Reader`, as a `BufferedReader` calls it.
pub(crate) trait UnitSource {
    /// The reader's `IOException`.
    type Error;

    /// `read(cbuf, off, len)` into all of `out` (never empty): how many
    /// units were read, `None` at the end.
    fn read(&mut self, out: &mut [u16]) -> Result<Option<usize>, Self::Error>;

    /// `ready()`.
    fn ready(&mut self) -> Result<bool, Self::Error>;
}

/// The `IOException` of a `reset()` that has no mark to return to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResetError {
    /// `mark` was never called.
    NeverMarked,
    /// The read-ahead limit was passed.
    Invalidated,
}

impl ResetError {
    /// The exception's message.
    #[cfg(test)]
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::NeverMarked => "Stream not marked",
            Self::Invalidated => "Mark invalid",
        }
    }
}

/// Where `reset()` returns to.
#[derive(Clone, Copy, Debug)]
enum Bookmark {
    None,
    Lost,
    Kept {
        /// The marked unit's index in the store.
        at: usize,
        /// The read-ahead limit.
        limit: usize,
        /// Whether a line had just ended at `\r` when marked.
        after_cr: bool,
    },
}

/// A `BufferedReader`'s state; the reader below is passed to each call.
pub(crate) struct BufferedReader {
    store: Vec<u16>,
    /// The units not yet handed out are `store[next..filled]`.
    next: usize,
    filled: usize,
    bookmark: Bookmark,
    /// The last line ended at `\r`: a `\n` next is skipped.
    after_cr: bool,
}

impl BufferedReader {
    /// An empty reader with the default store.
    pub(crate) fn new() -> Self {
        Self {
            store: vec![0; STORE],
            next: 0,
            filled: 0,
            bookmark: Bookmark::None,
            after_cr: false,
        }
    }

    /// Units are waiting in the store.
    fn holding(&self) -> bool {
        self.next < self.filled
    }

    /// Makes room in the store (keeping a marked stretch that is still
    /// within its limit) and reads the reader below into it once, again
    /// while it answers 0: whether units arrived.
    fn refill<S: UnitSource>(&mut self, source: &mut S) -> Result<bool, S::Error> {
        let mut keep = None;
        if let Bookmark::Kept { at, limit, .. } = &mut self.bookmark {
            if self.next - *at >= *limit {
                self.bookmark = Bookmark::Lost;
            } else {
                keep = Some((*at, *limit));
                *at = 0;
            }
        }
        match keep {
            None => {
                self.next = 0;
                self.filled = 0;
            }
            Some((at, limit)) => {
                self.store.copy_within(at..self.filled, 0);
                self.filled -= at;
                self.next = self.filled;
                if limit > self.store.len() {
                    self.store.resize(limit, 0);
                }
            }
        }
        loop {
            match source.read(&mut self.store[self.filled..])? {
                None => return Ok(false),
                Some(0) => {}
                Some(count) => {
                    self.filled += count;
                    return Ok(true);
                }
            }
        }
    }

    /// Makes sure a unit is waiting, a `\n` owed to the last line skipped:
    /// `false` at the end.
    fn settle<S: UnitSource>(&mut self, source: &mut S) -> Result<bool, S::Error> {
        if !self.holding() && !self.refill(source)? {
            return Ok(false);
        }
        if self.after_cr {
            self.after_cr = false;
            if self.store[self.next] == LF {
                self.next += 1;
                if !self.holding() && !self.refill(source)? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    /// `read()`: the next unit, `None` at the end.
    pub(crate) fn read<S: UnitSource>(&mut self, source: &mut S) -> Result<Option<u16>, S::Error> {
        if !self.settle(source)? {
            return Ok(None);
        }
        let unit = self.store[self.next];
        self.next += 1;
        Ok(Some(unit))
    }

    /// One step of a bulk read: from the store, or (store empty, no mark,
    /// `out` at least the store's size) straight from the reader below.
    fn read_some<S: UnitSource>(
        &mut self,
        source: &mut S,
        out: &mut [u16],
    ) -> Result<Option<usize>, S::Error> {
        if !self.holding()
            && !self.after_cr
            && out.len() >= self.store.len()
            && !matches!(self.bookmark, Bookmark::Kept { .. })
        {
            return source.read(out);
        }
        if !self.settle(source)? {
            return Ok(None);
        }
        let count = out.len().min(self.filled - self.next);
        out[..count].copy_from_slice(&self.store[self.next..self.next + count]);
        self.next += count;
        Ok(Some(count))
    }

    /// `read(cbuf, off, len)` into all of `out`: how many units, `None` at
    /// the end. It reads on only while a step brought units and the
    /// reader below is `ready()`.
    pub(crate) fn read_into<S: UnitSource>(
        &mut self,
        source: &mut S,
        out: &mut [u16],
    ) -> Result<Option<usize>, S::Error> {
        if out.is_empty() {
            return Ok(Some(0));
        }
        let Some(mut count) = self.read_some(source, out)? else {
            return Ok(None);
        };
        let mut step = count;
        while step > 0 && count < out.len() && source.ready()? {
            step = self.read_some(source, &mut out[count..])?.unwrap_or(0);
            count += step;
        }
        Ok(Some(count))
    }

    /// `readLine()`: the units up to `\n`, `\r` or `\r\n`, without it;
    /// `None` at the end.
    #[cfg(test)]
    pub(crate) fn read_line<S: UnitSource>(
        &mut self,
        source: &mut S,
    ) -> Result<Option<Vec<u16>>, S::Error> {
        let mut line = Vec::new();
        loop {
            if !self.settle(source)? {
                return Ok((!line.is_empty()).then_some(line));
            }
            let waiting = &self.store[self.next..self.filled];
            if let Some(end) = waiting.iter().position(|&unit| unit == CR || unit == LF) {
                line.extend_from_slice(&waiting[..end]);
                self.after_cr = waiting[end] == CR;
                self.next += end + 1;
                return Ok(Some(line));
            }
            line.extend_from_slice(waiting);
            self.next = self.filled;
        }
    }

    /// `skip(n)`: how many units were skipped, fewer than `count` only at
    /// the end.
    #[cfg(test)]
    pub(crate) fn skip<S: UnitSource>(
        &mut self,
        source: &mut S,
        count: usize,
    ) -> Result<usize, S::Error> {
        let mut skipped = 0;
        while skipped < count && self.settle(source)? {
            let step = (count - skipped).min(self.filled - self.next);
            self.next += step;
            skipped += step;
        }
        Ok(skipped)
    }

    /// `ready()`: units are waiting here, or the reader below is ready.
    #[cfg(test)]
    pub(crate) fn ready<S: UnitSource>(&mut self, source: &mut S) -> Result<bool, S::Error> {
        if self.after_cr {
            if !self.holding() && source.ready()? {
                self.refill(source)?;
            }
            if self.holding() && self.store[self.next] == LF {
                self.next += 1;
                self.after_cr = false;
            }
        }
        Ok(self.holding() || source.ready()?)
    }

    /// `mark(limit)`: `reset()` returns here until more than `limit` units
    /// have been read past it by the time the store is refilled.
    pub(crate) fn mark(&mut self, limit: usize) {
        self.bookmark = Bookmark::Kept {
            at: self.next,
            limit,
            after_cr: self.after_cr,
        };
    }

    /// `reset()`: back to the mark.
    pub(crate) fn reset(&mut self) -> Result<(), ResetError> {
        match self.bookmark {
            Bookmark::None => Err(ResetError::NeverMarked),
            Bookmark::Lost => Err(ResetError::Invalidated),
            Bookmark::Kept { at, after_cr, .. } => {
                self.next = at;
                self.after_cr = after_cr;
                Ok(())
            }
        }
    }
}
