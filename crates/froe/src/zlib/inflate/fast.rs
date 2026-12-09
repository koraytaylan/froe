//! zlib 1.3.1's `inffast.c`: `inflate_fast`, which `inflate` runs while at
//! least 6 input bytes and 258 output bytes are available. It decodes the
//! same codes as the slow path but stops on its own bounds and gives back
//! whole unused bytes of its bit accumulator, so how much input a call
//! consumes depends on it.

use super::{Cursor, ZStream};
use crate::zlib::InflateError;

/// Where a match is copied from.
#[derive(Clone, Copy)]
enum Source {
    Window(usize),
    Output(usize),
}

impl ZStream {
    /// `inflate_fast(strm, start)`: `c` holds `inflate`'s registers; the
    /// call's output so far is `c.output[..c.put]`.
    #[expect(
        clippy::too_many_lines,
        reason = "a statement-by-statement port of inflate_fast"
    )]
    pub(super) fn inflate_fast(&mut self, c: &mut Cursor<'_>) {
        let last = c.next + (c.have() - 5);
        let end = c.put + (c.left() - 257);
        let input = c.input;
        let mut inp = c.next;
        let mut out = c.put;
        let mut hold = c.hold;
        let mut bits = c.bits;
        let lcode = self.lencode;
        let dcode = self.distcode;
        let lmask = (1u64 << self.lenbits) - 1;
        let dmask = (1u64 << self.distbits) - 1;
        // `hold += (unsigned long)(*in++) << bits; bits += 8;`
        macro_rules! pull {
            () => {
                hold += u64::from(input[inp]) << bits;
                inp += 1;
                bits += 8;
            };
        }
        // `if (bits < n) { PULL; if (bits < n) PULL; }` for `n` up to 16.
        macro_rules! need {
            ($n:expr) => {
                while bits < $n {
                    pull!();
                }
            };
        }
        'decode: loop {
            if bits < 15 {
                pull!();
                pull!();
            }
            let mut here = self.code(lcode, (hold & lmask) as usize);
            // dolen
            loop {
                let op = u32::from(here.bits);
                hold >>= op;
                bits -= op;
                let op = u32::from(here.op);
                if op == 0 {
                    c.output[out] = here.val as u8;
                    out += 1;
                    break;
                }
                if op & 16 != 0 {
                    let mut len = u32::from(here.val);
                    let op = op & 15;
                    if op != 0 {
                        if bits < op {
                            pull!();
                        }
                        len += (hold & ((1u64 << op) - 1)) as u32;
                        hold >>= op;
                        bits -= op;
                    }
                    if bits < 15 {
                        pull!();
                        pull!();
                    }
                    let mut here = self.code(dcode, (hold & dmask) as usize);
                    // dodist
                    let dist = loop {
                        let op = u32::from(here.bits);
                        hold >>= op;
                        bits -= op;
                        let op = u32::from(here.op);
                        if op & 16 != 0 {
                            let mut dist = u32::from(here.val);
                            let op = op & 15;
                            // At most twice: `op` is at most 15.
                            need!(op);
                            dist += (hold & ((1u64 << op) - 1)) as u32;
                            hold >>= op;
                            bits -= op;
                            break dist;
                        }
                        if op & 64 == 0 {
                            let index =
                                usize::from(here.val) + (hold & ((1u64 << op) - 1)) as usize;
                            here = self.code(dcode, index);
                            continue;
                        }
                        self.fail(InflateError::InvalidDistanceCode);
                        break 'decode;
                    };
                    let Some(source) = self.match_source(c, &mut out, dist, &mut len) else {
                        break 'decode;
                    };
                    copy_match(self, c, &mut out, source, len);
                    break;
                }
                if op & 64 == 0 {
                    let index = usize::from(here.val) + (hold & ((1u64 << op) - 1)) as usize;
                    here = self.code(lcode, index);
                    continue;
                }
                if op & 32 != 0 {
                    self.end_block();
                } else {
                    self.fail(InflateError::InvalidLiteralLengthCode);
                }
                break 'decode;
            }
            if !(inp < last && out < end) {
                break;
            }
        }
        // Return unused bytes (on entry, bits < 8, so in won't go too far back).
        let len = bits >> 3;
        inp -= len as usize;
        bits -= len << 3;
        hold &= (1u64 << bits) - 1;
        c.next = inp;
        c.put = out;
        c.hold = hold;
        c.bits = bits;
    }

    /// For a match `dist` back of `len` bytes at `*out`: copies the part
    /// that comes from the window and answers where the rest comes from;
    /// `None` (and `BAD`) when the distance reaches before the window.
    fn match_source(
        &mut self,
        c: &mut Cursor<'_>,
        out: &mut usize,
        dist: u32,
        len: &mut u32,
    ) -> Option<Source> {
        let written = *out as u32;
        if dist <= written {
            return Some(Source::Output(*out - dist as usize));
        }
        let mut op = dist - written;
        if op > self.whave {
            self.fail(InflateError::InvalidDistanceTooFarBack);
            return None;
        }
        let wsize = self.wsize;
        let wnext = self.wnext;
        let mut window_copy = |from: u32, count: u32, out: &mut usize| {
            for index in 0..count as usize {
                c.output[*out] = self.window[from as usize + index];
                *out += 1;
            }
        };
        if wnext == 0 {
            let from = wsize - op;
            if op < *len {
                *len -= op;
                window_copy(from, op, out);
                return Some(Source::Output(*out - dist as usize));
            }
            return Some(Source::Window(from as usize));
        }
        if wnext < op {
            let from = wsize + wnext - op;
            op -= wnext;
            if op < *len {
                *len -= op;
                window_copy(from, op, out);
                if wnext < *len {
                    *len -= wnext;
                    window_copy(0, wnext, out);
                    return Some(Source::Output(*out - dist as usize));
                }
                return Some(Source::Window(0));
            }
            return Some(Source::Window(from as usize));
        }
        let from = wnext - op;
        if op < *len {
            *len -= op;
            window_copy(from, op, out);
            return Some(Source::Output(*out - dist as usize));
        }
        Some(Source::Window(from as usize))
    }
}

/// Copies `len` bytes from `source` to `*out`, byte by byte (overlapping
/// output copies repeat the pattern, as zlib's do).
fn copy_match(stream: &ZStream, c: &mut Cursor<'_>, out: &mut usize, source: Source, len: u32) {
    match source {
        Source::Window(from) => {
            for index in 0..len as usize {
                c.output[*out] = stream.window[from + index];
                *out += 1;
            }
        }
        Source::Output(from) => {
            for index in 0..len as usize {
                c.output[*out] = c.output[from + index];
                *out += 1;
            }
        }
    }
}
