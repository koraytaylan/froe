//! zlib 1.3.1's `inflate.c` (with `inffast.c` in [`super::inffast`]), as
//! the image's JDK 21 bundles it in `libzip`: the raw (`nowrap`) and zlib
//! wrapped streams `java.util.zip.Inflater` opens with
//! `inflateInit2(±MAX_WBITS)`, driven with `Z_PARTIAL_FLUSH` only.
//!
//! The port keeps zlib's state machine mode for mode, including where it
//! stops for want of input or output space, how much input a call
//! consumes, what it returns, and which invalid streams it rejects and
//! when; so `Inflater`'s byte counts, `needsInput`/`finished` transitions
//! and the remaining input after the end of a stream are the image's.
//! The gzip wrapper (`windowBits` > 15), `Z_FINISH`, `Z_BLOCK`/`Z_TREES`
//! and `inflateMark` bookkeeping are not reachable from `Inflater` and are
//! left out.

use super::inftrees::{Code, CodeType, ENOUGH, fixed_tables, inflate_table};

/// What one [`ZStream::inflate`] call returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Status {
    /// `Z_OK`.
    Ok,
    /// `Z_STREAM_END`.
    StreamEnd,
    /// `Z_NEED_DICT`.
    NeedDict,
    /// `Z_BUF_ERROR`: no progress was possible.
    BufError,
    /// `Z_DATA_ERROR`, with zlib's `strm->msg`.
    DataError(&'static str),
}

/// A call's result: its status and the input and output it used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Outcome {
    /// What zlib returned.
    pub(super) status: Status,
    /// Input bytes consumed (`avail_in` before minus after).
    pub(super) consumed: usize,
    /// Output bytes written (`avail_out` before minus after).
    pub(super) produced: usize,
}

/// `inflate_mode`, in zlib's order (`mode < BAD` and `mode < CHECK` are
/// compared).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Mode {
    Head,
    DictId,
    Dict,
    Type,
    TypeDo,
    Stored,
    Copy,
    Table,
    LenLens,
    CodeLens,
    LenStart,
    Len,
    LenExt,
    Dist,
    DistExt,
    Match,
    Lit,
    Check,
    Done,
    Bad,
}

/// Where `lencode`/`distcode` point: the fixed tables or `codes`.
#[derive(Clone, Copy, Debug)]
pub(super) enum Table {
    /// An offset into [`fixed_tables`].
    Fixed(usize),
    /// An offset into the stream's own `codes`.
    Codes(usize),
}

/// The permutation of code-length code lengths.
const ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// `adler32(adler, buf, len)`.
pub(super) fn adler32(adler: u32, bytes: &[u8]) -> u32 {
    const BASE: u32 = 65521;
    let mut a = adler & 0xFFFF;
    let mut b = adler >> 16;
    for chunk in bytes.chunks(5552) {
        for &byte in chunk {
            a += u32::from(byte);
            b += a;
        }
        a %= BASE;
        b %= BASE;
    }
    (b << 16) | a
}

/// `inflate()`'s local registers: the input and output of one call and
/// the bit accumulator.
pub(super) struct Cursor<'a> {
    pub(super) input: &'a [u8],
    pub(super) next: usize,
    pub(super) output: &'a mut [u8],
    pub(super) put: usize,
    pub(super) hold: u64,
    pub(super) bits: u32,
}

impl Cursor<'_> {
    /// `have`.
    pub(super) fn have(&self) -> usize {
        self.input.len() - self.next
    }

    /// `left`.
    pub(super) fn left(&self) -> usize {
        self.output.len() - self.put
    }

    /// `PULLBYTE()`: `false` where zlib leaves for want of input.
    fn pull(&mut self) -> bool {
        if self.next == self.input.len() {
            return false;
        }
        self.hold += u64::from(self.input[self.next]) << self.bits;
        self.next += 1;
        self.bits += 8;
        true
    }

    /// `NEEDBITS(n)`.
    fn need(&mut self, n: u32) -> bool {
        while self.bits < n {
            if !self.pull() {
                return false;
            }
        }
        true
    }

    /// `BITS(n)`.
    fn peek(&self, n: u32) -> u32 {
        (self.hold & ((1u64 << n) - 1)) as u32
    }

    /// `DROPBITS(n)`.
    fn drop_bits(&mut self, n: u32) {
        self.hold >>= n;
        self.bits -= n;
    }

    /// `BYTEBITS()`.
    fn byte_bits(&mut self) {
        self.hold >>= self.bits & 7;
        self.bits -= self.bits & 7;
    }

    /// `INITBITS()`.
    fn init_bits(&mut self) {
        self.hold = 0;
        self.bits = 0;
    }
}

/// What a mode's step asks of the main loop.
enum Flow {
    /// Run the (possibly new) mode.
    Next,
    /// `goto inf_leave` with the return code so far.
    Leave,
    /// `goto inf_leave` with this return code.
    LeaveWith(Status),
    /// Return at once (`Z_NEED_DICT`), after `RESTORE()` only.
    Return(Status),
}

/// zlib's `z_stream` with its `inflate_state`.
pub(super) struct ZStream {
    wrap: u32,
    mode: Mode,
    last: bool,
    havedict: bool,
    check: u32,
    wbits: u32,
    pub(super) wsize: u32,
    pub(super) whave: u32,
    pub(super) wnext: u32,
    pub(super) window: Vec<u8>,
    hold: u64,
    bits: u32,
    length: u32,
    offset: u32,
    extra: u32,
    pub(super) lencode: Table,
    pub(super) lenbits: u32,
    pub(super) distcode: Table,
    pub(super) distbits: u32,
    ncode: u32,
    nlen: u32,
    ndist: u32,
    have: u32,
    lens: [u16; 320],
    work: [u16; 288],
    codes: Vec<Code>,
    /// `strm->adler`.
    adler: u32,
    /// `strm->msg`.
    message: &'static str,
}

impl ZStream {
    /// `inflateInit2(strm, nowrap ? -MAX_WBITS : MAX_WBITS)`.
    pub(super) fn new(nowrap: bool) -> Self {
        let mut stream = Self {
            wrap: if nowrap { 0 } else { 5 },
            mode: Mode::Head,
            last: false,
            havedict: false,
            check: 0,
            wbits: 15,
            wsize: 0,
            whave: 0,
            wnext: 0,
            window: Vec::new(),
            hold: 0,
            bits: 0,
            length: 0,
            offset: 0,
            extra: 0,
            lencode: Table::Codes(0),
            lenbits: 0,
            distcode: Table::Codes(0),
            distbits: 0,
            ncode: 0,
            nlen: 0,
            ndist: 0,
            have: 0,
            lens: [0; 320],
            work: [0; 288],
            codes: vec![Code::default(); ENOUGH],
            adler: 0,
            message: "",
        };
        stream.reset();
        stream
    }

    /// `inflateReset`.
    pub(super) fn reset(&mut self) {
        self.wsize = 0;
        self.whave = 0;
        self.wnext = 0;
        if self.wrap != 0 {
            self.adler = self.wrap & 1;
        }
        self.mode = Mode::Head;
        self.last = false;
        self.havedict = false;
        self.hold = 0;
        self.bits = 0;
        self.lencode = Table::Codes(0);
        self.distcode = Table::Codes(0);
    }

    /// `strm->adler`: the zlib stream's dictionary id or check so far.
    pub(super) fn adler(&self) -> u32 {
        self.adler
    }

    /// The table entry `index` of `table`.
    pub(super) fn code(&self, table: Table, index: usize) -> Code {
        match table {
            Table::Fixed(base) => fixed_tables()[base + index],
            Table::Codes(base) => self.codes[base + index],
        }
    }

    /// Sets the fixed tables (`fixedtables`).
    fn fixed(&mut self) {
        self.lencode = Table::Fixed(0);
        self.lenbits = 9;
        self.distcode = Table::Fixed(512);
        self.distbits = 5;
    }

    /// `inflate(strm, Z_PARTIAL_FLUSH)` over `input` into `output`.
    pub(super) fn inflate(&mut self, input: &[u8], output: &mut [u8]) -> Outcome {
        if self.mode == Mode::Type {
            self.mode = Mode::TypeDo;
        }
        let input_length = input.len();
        let mut c = Cursor {
            input,
            next: 0,
            output,
            put: 0,
            hold: self.hold,
            bits: self.bits,
        };
        let mut out = c.left();
        let mut ret = Status::Ok;
        loop {
            match self.step(&mut c, &mut out) {
                Flow::Next => {}
                Flow::Leave => break,
                Flow::LeaveWith(status) => {
                    ret = status;
                    break;
                }
                Flow::Return(status) => {
                    self.hold = c.hold;
                    self.bits = c.bits;
                    return Outcome {
                        status,
                        consumed: input_length - c.have(),
                        produced: c.put,
                    };
                }
            }
        }
        // inf_leave
        self.hold = c.hold;
        self.bits = c.bits;
        let left = c.left();
        if self.wsize != 0 || (out != left && self.mode < Mode::Bad) {
            self.update_window(&c.output[..c.put], (out - left) as u32);
        }
        let consumed_in = input_length - c.have();
        let out = out - left;
        if self.wrap & 4 != 0 && out != 0 {
            self.check = adler32(self.check, &c.output[c.put - out..c.put]);
            self.adler = self.check;
        }
        if consumed_in == 0 && out == 0 && ret == Status::Ok {
            ret = Status::BufError;
        }
        Outcome {
            status: ret,
            consumed: consumed_in,
            produced: c.put,
        }
    }

    /// One pass of the `switch (state->mode)`.
    fn step(&mut self, c: &mut Cursor<'_>, out: &mut usize) -> Flow {
        match self.mode {
            Mode::Head => self.head(c),
            Mode::DictId => {
                if !c.need(32) {
                    return Flow::Leave;
                }
                self.check = (c.hold as u32).swap_bytes();
                self.adler = self.check;
                c.init_bits();
                self.mode = Mode::Dict;
                Flow::Next
            }
            Mode::Dict => {
                if !self.havedict {
                    return Flow::Return(Status::NeedDict);
                }
                self.check = 1;
                self.adler = 1;
                self.mode = Mode::Type;
                Flow::Next
            }
            Mode::Type | Mode::TypeDo => self.block_type(c),
            Mode::Stored => self.stored(c),
            Mode::Copy => self.copy(c),
            Mode::Table => self.table(c),
            Mode::LenLens => self.len_lens(c),
            Mode::CodeLens => self.code_lens(c),
            Mode::LenStart | Mode::Len => self.len(c),
            Mode::LenExt => self.len_ext(c),
            Mode::Dist => self.dist(c),
            Mode::DistExt => self.dist_ext(c),
            Mode::Match => self.copy_match(c, *out),
            Mode::Lit => {
                if c.left() == 0 {
                    return Flow::Leave;
                }
                c.output[c.put] = self.length as u8;
                c.put += 1;
                self.mode = Mode::Len;
                Flow::Next
            }
            Mode::Check => self.check(c, out),
            Mode::Done => Flow::LeaveWith(Status::StreamEnd),
            Mode::Bad => Flow::LeaveWith(Status::DataError(self.message)),
        }
    }

    /// Enters `BAD` with `message` (`strm->msg`).
    fn bad(&mut self, message: &'static str) -> Flow {
        self.message = message;
        self.mode = Mode::Bad;
        Flow::Next
    }

    fn head(&mut self, c: &mut Cursor<'_>) -> Flow {
        if self.wrap == 0 {
            self.mode = Mode::TypeDo;
            return Flow::Next;
        }
        if !c.need(16) {
            return Flow::Leave;
        }
        if self.wrap & 1 == 0 || !((c.peek(8) << 8) + (c.hold >> 8) as u32).is_multiple_of(31) {
            return self.bad("incorrect header check");
        }
        if c.peek(4) != 8 {
            return self.bad("unknown compression method");
        }
        c.drop_bits(4);
        let len = c.peek(4) + 8;
        if len > 15 || len > self.wbits {
            return self.bad("invalid window size");
        }
        self.check = 1;
        self.adler = 1;
        self.mode = if c.hold & 0x200 != 0 {
            Mode::DictId
        } else {
            Mode::Type
        };
        c.init_bits();
        Flow::Next
    }

    fn block_type(&mut self, c: &mut Cursor<'_>) -> Flow {
        if self.last {
            c.byte_bits();
            self.mode = Mode::Check;
            return Flow::Next;
        }
        if !c.need(3) {
            return Flow::Leave;
        }
        self.last = c.peek(1) == 1;
        c.drop_bits(1);
        match c.peek(2) {
            0 => self.mode = Mode::Stored,
            1 => {
                self.fixed();
                self.mode = Mode::LenStart;
            }
            2 => self.mode = Mode::Table,
            _ => {
                self.message = "invalid block type";
                self.mode = Mode::Bad;
            }
        }
        c.drop_bits(2);
        Flow::Next
    }

    fn stored(&mut self, c: &mut Cursor<'_>) -> Flow {
        c.byte_bits();
        if !c.need(32) {
            return Flow::Leave;
        }
        if c.hold & 0xFFFF != (c.hold >> 16) ^ 0xFFFF {
            return self.bad("invalid stored block lengths");
        }
        self.length = (c.hold & 0xFFFF) as u32;
        c.init_bits();
        self.mode = Mode::Copy;
        Flow::Next
    }

    fn copy(&mut self, c: &mut Cursor<'_>) -> Flow {
        self.mode = Mode::Copy;
        let mut copy = self.length as usize;
        if copy == 0 {
            self.mode = Mode::Type;
            return Flow::Next;
        }
        copy = copy.min(c.have()).min(c.left());
        if copy == 0 {
            return Flow::Leave;
        }
        c.output[c.put..c.put + copy].copy_from_slice(&c.input[c.next..c.next + copy]);
        c.next += copy;
        c.put += copy;
        self.length -= copy as u32;
        Flow::Next
    }

    fn table(&mut self, c: &mut Cursor<'_>) -> Flow {
        if !c.need(14) {
            return Flow::Leave;
        }
        self.nlen = c.peek(5) + 257;
        c.drop_bits(5);
        self.ndist = c.peek(5) + 1;
        c.drop_bits(5);
        self.ncode = c.peek(4) + 4;
        c.drop_bits(4);
        if self.nlen > 286 || self.ndist > 30 {
            return self.bad("too many length or distance symbols");
        }
        self.have = 0;
        self.mode = Mode::LenLens;
        Flow::Next
    }

    fn len_lens(&mut self, c: &mut Cursor<'_>) -> Flow {
        while self.have < self.ncode {
            if !c.need(3) {
                return Flow::Leave;
            }
            self.lens[ORDER[self.have as usize]] = c.peek(3) as u16;
            self.have += 1;
            c.drop_bits(3);
        }
        while self.have < 19 {
            self.lens[ORDER[self.have as usize]] = 0;
            self.have += 1;
        }
        let mut next = 0;
        self.lencode = Table::Codes(0);
        self.lenbits = 7;
        if inflate_table(
            CodeType::Codes,
            &self.lens[..19],
            &mut self.codes,
            &mut next,
            &mut self.lenbits,
            &mut self.work,
        )
        .is_err()
        {
            return self.bad("invalid code lengths set");
        }
        self.have = 0;
        self.mode = Mode::CodeLens;
        Flow::Next
    }

    /// Looks the next code up in `table` (`lenbits`/`distbits` wide),
    /// pulling bytes until its bits are there: `None` for want of input.
    fn lookup(&self, c: &mut Cursor<'_>, table: Table, bits: u32) -> Option<Code> {
        loop {
            let here = self.code(table, c.peek(bits) as usize);
            if u32::from(here.bits) <= c.bits {
                return Some(here);
            }
            if !c.pull() {
                return None;
            }
        }
    }

    fn code_lens(&mut self, c: &mut Cursor<'_>) -> Flow {
        let total = self.nlen + self.ndist;
        while self.have < total {
            let Some(here) = self.lookup(c, self.lencode, self.lenbits) else {
                return Flow::Leave;
            };
            let here_bits = u32::from(here.bits);
            if here.val < 16 {
                c.drop_bits(here_bits);
                self.lens[self.have as usize] = here.val;
                self.have += 1;
                continue;
            }
            let (extra_bits, base, repeat_previous) = match here.val {
                16 => (2, 3, true),
                17 => (3, 3, false),
                _ => (7, 11, false),
            };
            if !c.need(here_bits + extra_bits) {
                return Flow::Leave;
            }
            c.drop_bits(here_bits);
            let len = if repeat_previous {
                if self.have == 0 {
                    return self.bad("invalid bit length repeat");
                }
                self.lens[self.have as usize - 1]
            } else {
                0
            };
            let copy = base + c.peek(extra_bits);
            c.drop_bits(extra_bits);
            if self.have + copy > total {
                return self.bad("invalid bit length repeat");
            }
            for _ in 0..copy {
                self.lens[self.have as usize] = len;
                self.have += 1;
            }
        }
        if self.lens[256] == 0 {
            return self.bad("invalid code -- missing end-of-block");
        }
        let mut next = 0;
        self.lencode = Table::Codes(0);
        self.lenbits = 9;
        let nlen = self.nlen as usize;
        if inflate_table(
            CodeType::Lens,
            &self.lens[..nlen],
            &mut self.codes,
            &mut next,
            &mut self.lenbits,
            &mut self.work,
        )
        .is_err()
        {
            return self.bad("invalid literal/lengths set");
        }
        self.distcode = Table::Codes(next);
        self.distbits = 6;
        if inflate_table(
            CodeType::Dists,
            &self.lens[nlen..nlen + self.ndist as usize],
            &mut self.codes,
            &mut next,
            &mut self.distbits,
            &mut self.work,
        )
        .is_err()
        {
            return self.bad("invalid distances set");
        }
        self.mode = Mode::Len;
        Flow::Next
    }

    /// Decodes a two-level code: the root entry `here`, then the
    /// sub-table entry it points to.
    fn sub_lookup(&self, c: &mut Cursor<'_>, table: Table, last: Code) -> Option<Code> {
        let last_bits = u32::from(last.bits);
        loop {
            let index = usize::from(last.val)
                + (c.peek(last_bits + u32::from(last.op)) >> last_bits) as usize;
            let here = self.code(table, index);
            if last_bits + u32::from(here.bits) <= c.bits {
                return Some(here);
            }
            if !c.pull() {
                return None;
            }
        }
    }

    fn len(&mut self, c: &mut Cursor<'_>) -> Flow {
        self.mode = Mode::Len;
        if c.have() >= 6 && c.left() >= 258 {
            self.inflate_fast(c);
            return Flow::Next;
        }
        let Some(mut here) = self.lookup(c, self.lencode, self.lenbits) else {
            return Flow::Leave;
        };
        if here.op != 0 && here.op & 0xF0 == 0 {
            let last = here;
            let Some(sub) = self.sub_lookup(c, self.lencode, last) else {
                return Flow::Leave;
            };
            c.drop_bits(u32::from(last.bits));
            here = sub;
        }
        c.drop_bits(u32::from(here.bits));
        self.length = u32::from(here.val);
        if here.op == 0 {
            self.mode = Mode::Lit;
            return Flow::Next;
        }
        if here.op & 32 != 0 {
            self.mode = Mode::Type;
            return Flow::Next;
        }
        if here.op & 64 != 0 {
            return self.bad("invalid literal/length code");
        }
        self.extra = u32::from(here.op) & 15;
        self.mode = Mode::LenExt;
        Flow::Next
    }

    fn len_ext(&mut self, c: &mut Cursor<'_>) -> Flow {
        if self.extra != 0 {
            if !c.need(self.extra) {
                return Flow::Leave;
            }
            self.length += c.peek(self.extra);
            c.drop_bits(self.extra);
        }
        self.mode = Mode::Dist;
        Flow::Next
    }

    fn dist(&mut self, c: &mut Cursor<'_>) -> Flow {
        let Some(mut here) = self.lookup(c, self.distcode, self.distbits) else {
            return Flow::Leave;
        };
        if here.op & 0xF0 == 0 {
            let last = here;
            let Some(sub) = self.sub_lookup(c, self.distcode, last) else {
                return Flow::Leave;
            };
            c.drop_bits(u32::from(last.bits));
            here = sub;
        }
        c.drop_bits(u32::from(here.bits));
        if here.op & 64 != 0 {
            return self.bad("invalid distance code");
        }
        self.offset = u32::from(here.val);
        self.extra = u32::from(here.op) & 15;
        self.mode = Mode::DistExt;
        Flow::Next
    }

    fn dist_ext(&mut self, c: &mut Cursor<'_>) -> Flow {
        if self.extra != 0 {
            if !c.need(self.extra) {
                return Flow::Leave;
            }
            self.offset += c.peek(self.extra);
            c.drop_bits(self.extra);
        }
        self.mode = Mode::Match;
        Flow::Next
    }

    fn copy_match(&mut self, c: &mut Cursor<'_>, out: usize) -> Flow {
        let left = c.left();
        if left == 0 {
            return Flow::Leave;
        }
        let written = (out - left) as u32;
        let mut copy;
        if self.offset > written {
            copy = self.offset - written;
            if copy > self.whave {
                return self.bad("invalid distance too far back");
            }
            let from = if copy > self.wnext {
                copy -= self.wnext;
                self.wsize - copy
            } else {
                self.wnext - copy
            } as usize;
            copy = copy.min(self.length).min(left as u32);
            for index in 0..copy as usize {
                c.output[c.put + index] = self.window[from + index];
            }
        } else {
            let from = c.put - self.offset as usize;
            copy = self.length.min(left as u32);
            for index in 0..copy as usize {
                c.output[c.put + index] = c.output[from + index];
            }
        }
        c.put += copy as usize;
        self.length -= copy;
        if self.length == 0 {
            self.mode = Mode::Len;
        }
        Flow::Next
    }

    fn check(&mut self, c: &mut Cursor<'_>, out: &mut usize) -> Flow {
        if self.wrap != 0 {
            if !c.need(32) {
                return Flow::Leave;
            }
            let written = *out - c.left();
            if self.wrap & 4 != 0 && written != 0 {
                self.check = adler32(self.check, &c.output[c.put - written..c.put]);
                self.adler = self.check;
            }
            *out = c.left();
            if self.wrap & 4 != 0 && (c.hold as u32).swap_bytes() != self.check {
                return self.bad("incorrect data check");
            }
            c.init_bits();
        }
        self.mode = Mode::Done;
        Flow::Next
    }

    /// `updatewindow(strm, end, copy)`: the last `copy` bytes of `written`
    /// into the circular window.
    fn update_window(&mut self, written: &[u8], copy: u32) {
        if self.window.is_empty() {
            self.window = vec![0; 1 << self.wbits];
        }
        if self.wsize == 0 {
            self.wsize = 1 << self.wbits;
            self.wnext = 0;
            self.whave = 0;
        }
        let end = written.len();
        let wsize = self.wsize as usize;
        let copy = copy as usize;
        if copy >= wsize {
            self.window[..wsize].copy_from_slice(&written[end - wsize..end]);
            self.wnext = 0;
            self.whave = self.wsize;
            return;
        }
        let wnext = self.wnext as usize;
        let dist = (wsize - wnext).min(copy);
        self.window[wnext..wnext + dist].copy_from_slice(&written[end - copy..end - copy + dist]);
        let rest = copy - dist;
        if rest != 0 {
            self.window[..rest].copy_from_slice(&written[end - rest..end]);
            self.wnext = rest as u32;
            self.whave = self.wsize;
        } else {
            self.wnext += dist as u32;
            if self.wnext == self.wsize {
                self.wnext = 0;
            }
            if self.whave < self.wsize {
                self.whave += dist as u32;
            }
        }
    }

    /// Records zlib's message and enters `BAD` (for `inflate_fast`).
    pub(super) fn fail(&mut self, message: &'static str) {
        self.message = message;
        self.mode = Mode::Bad;
    }

    /// Ends the block (`inflate_fast` met the end-of-block code).
    pub(super) fn end_block(&mut self) {
        self.mode = Mode::Type;
    }
}
