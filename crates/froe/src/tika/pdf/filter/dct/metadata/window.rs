//! The metadata parser's 4096-byte window over the stream, with Java's
//! array semantics: an index outside the array throws
//! `ArrayIndexOutOfBoundsException`, and `System.arraycopy` throws
//! `HotSpot`'s messages for its bad arguments.
//!
//! Written clean-room (see the parent module); no JDK or prior-port source
//! consulted.

use super::super::Thrown;
use super::super::stream::ImageStream;

/// The stream's `read` refusing a range outside the window's array.
fn stream_bounds() -> Thrown {
    Thrown::Runtime(
        "java.lang.IndexOutOfBoundsException: off < 0 || len < 0 || off+len > b.length || \
         off+len < 0!"
            .to_owned(),
    )
}

/// The window's size.
pub(super) const SIZE: i32 = 4096;

/// `ArrayIndexOutOfBoundsException` for `index` into an array of `length`.
pub(super) fn index_error(index: i64, length: i64) -> Thrown {
    Thrown::Runtime(format!(
        "java.lang.ArrayIndexOutOfBoundsException: Index {index} out of bounds for length {length}"
    ))
}

/// `System.arraycopy`'s checks between byte arrays of `source_length` and
/// `target_length`.
pub(super) fn check_copy(
    source_length: i64,
    source: i64,
    target_length: i64,
    target: i64,
    length: i64,
) -> Result<(), Thrown> {
    let fail = |message: String| {
        Err(Thrown::Runtime(format!(
            "java.lang.ArrayIndexOutOfBoundsException: arraycopy: {message}"
        )))
    };
    if length < 0 {
        return fail(format!("length {length} is negative"));
    }
    if source < 0 {
        return fail(format!(
            "source index {source} out of bounds for byte[{source_length}]"
        ));
    }
    if target < 0 {
        return fail(format!(
            "destination index {target} out of bounds for byte[{target_length}]"
        ));
    }
    if source + length > source_length {
        return fail(format!(
            "last source index {} out of bounds for byte[{source_length}]",
            source + length
        ));
    }
    if target + length > target_length {
        return fail(format!(
            "last destination index {} out of bounds for byte[{target_length}]",
            target + length
        ));
    }
    Ok(())
}

/// The window: `buffer[next..next + available]` is unread.
pub(super) struct Window<'s, 'a> {
    /// The stream.
    pub(super) stream: &'s mut ImageStream<'a>,
    /// The array (its stale contents matter).
    buffer: Vec<u8>,
    /// The bytes left unread.
    pub(super) available: i32,
    /// The next byte to read.
    pub(super) next: i32,
}

impl<'s, 'a> Window<'s, 'a> {
    /// An empty window over the stream.
    pub(super) fn new(stream: &'s mut ImageStream<'a>) -> Self {
        Self {
            stream,
            buffer: vec![0; SIZE as usize],
            available: 0,
            next: 0,
        }
    }

    /// `buffer[index]` as an unsigned byte.
    pub(super) fn at(&self, index: i32) -> Result<u8, Thrown> {
        usize::try_from(index)
            .ok()
            .and_then(|slot| self.buffer.get(slot).copied())
            .ok_or_else(|| index_error(i64::from(index), i64::from(SIZE)))
    }

    /// The byte at `next + offset`.
    pub(super) fn peek(&self, offset: i32) -> Result<u8, Thrown> {
        self.at(self.next.wrapping_add(offset))
    }

    /// The next byte, consumed.
    pub(super) fn take(&mut self) -> Result<u8, Thrown> {
        let byte = self.at(self.next)?;
        self.next = self.next.wrapping_add(1);
        self.available = self.available.wrapping_sub(1);
        Ok(byte)
    }

    /// The next two bytes, big-endian, consumed.
    pub(super) fn take_u16(&mut self) -> Result<i32, Thrown> {
        let high = i32::from(self.take()?);
        Ok((high << 8) | i32::from(self.take()?))
    }

    /// Counts `count` bytes as consumed, whatever they hold.
    pub(super) fn consume(&mut self, count: i32) {
        self.next = self.next.wrapping_add(count);
        self.available = self.available.wrapping_sub(count);
    }

    /// Reads from the stream into `buffer[from..SIZE]`, as much as it gives.
    fn fill_from(&mut self, from: i32) -> i32 {
        let from = from.clamp(0, SIZE) as usize;
        let count = self.stream.read_into(&mut self.buffer[from..]);
        count.max(0)
    }

    /// Makes `count` bytes available: the unread ones moved to the front,
    /// the window topped up from the stream, then the shortfall asked for
    /// past the window's end (an `IndexOutOfBoundsException` from the
    /// stream when `count` exceeds the window) or `Image Format Error`.
    pub(super) fn load(&mut self, count: i32) -> Result<(), Thrown> {
        if self.available >= count {
            return Ok(());
        }
        self.compact()?;
        if self.available >= count {
            return Ok(());
        }
        // A full window asks the stream for the rest past the array's end;
        // a stream that ends first is a format error (probe `fuzz/19982`:
        // an 18-byte JFXX thumbnail declaring a 58,382-byte segment).
        if count > SIZE && self.available >= SIZE {
            return Err(stream_bounds());
        }
        Err(Thrown::Iio("Image Format Error".to_owned()))
    }

    /// Counts `count` more bytes as available than the window holds.
    pub(super) fn overcount(&mut self, count: i32) {
        self.available += count;
    }

    /// Moves the unread bytes to the front and tops the window up from
    /// the stream, however many bytes are left.
    pub(super) fn refill(&mut self) -> Result<(), Thrown> {
        self.compact()
    }

    /// The unread bytes moved to the front (`System.arraycopy`, which
    /// fails past the array's end when more are counted than held), then
    /// the window topped up from the stream (whose `read` refuses a
    /// negative length when more than the window's size are counted).
    fn compact(&mut self) -> Result<(), Thrown> {
        check_copy(
            i64::from(SIZE),
            i64::from(self.next),
            i64::from(SIZE),
            0,
            i64::from(self.available),
        )?;
        let (start, length) = (self.next as usize, self.available.max(0) as usize);
        self.buffer.copy_within(start..start + length, 0);
        self.next = 0;
        if self.available > SIZE {
            return Err(stream_bounds());
        }
        self.available += self.fill_from(self.available);
        Ok(())
    }

    /// [`Window::load`], with `false` when the stream ends first.
    pub(super) fn try_load(&mut self, count: i32) -> Result<bool, Thrown> {
        match self.load(count) {
            Ok(()) => Ok(true),
            Err(Thrown::Iio(_)) => Ok(false),
            Err(other) => Err(other),
        }
    }

    /// Moves to the next `FF`; `false` when the stream ends first.
    pub(super) fn scan_for_ff(&mut self) -> Result<bool, Thrown> {
        loop {
            while self.available > 0 {
                if self.at(self.next)? == 0xff {
                    return Ok(true);
                }
                self.next += 1;
                self.available -= 1;
            }
            self.next = 0;
            self.available = self.fill_from(0);
            if self.available == 0 {
                return Ok(false);
            }
        }
    }

    /// Copies `out.len()` bytes: the window's, then the stream's;
    /// `Image format Error` when the stream ends first.
    pub(super) fn read_data(&mut self, out: &mut [u8]) -> Result<(), Thrown> {
        let wanted = out.len() as i32;
        let from_window = wanted.min(self.available.max(0));
        check_copy(
            i64::from(SIZE),
            i64::from(self.next),
            out.len() as i64,
            0,
            i64::from(from_window),
        )?;
        let start = self.next as usize;
        out[..from_window as usize]
            .copy_from_slice(&self.buffer[start..start + from_window as usize]);
        self.consume(from_window);
        let mut done = from_window as usize;
        while done < out.len() {
            let read = self.stream.read_into(&mut out[done..]);
            if read <= 0 {
                return Err(Thrown::Iio("Image format Error".to_owned()));
            }
            done += read as usize;
        }
        Ok(())
    }

    /// Skips `count` bytes: the window's, then the stream's.
    pub(super) fn skip(&mut self, count: i32) -> Result<(), Thrown> {
        if count <= self.available {
            self.consume(count);
            return Ok(());
        }
        let rest = i64::from(count) - i64::from(self.available);
        self.stream.skip_bytes(rest)?;
        self.available = 0;
        self.next = 0;
        Ok(())
    }

    /// Gives the unread bytes back to the stream (a negative count moves
    /// it forward).
    pub(super) fn push_back(&mut self) -> Result<(), Thrown> {
        let position = self.stream.position() as i64 - i64::from(self.available);
        self.stream.seek(position)?;
        self.available = 0;
        self.next = 0;
        Ok(())
    }
}
