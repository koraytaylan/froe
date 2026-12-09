//! Level 0: `deflate_stored` of zlib 1.3.1 `deflate.c`.
//!
//! Unlike the compressing levels, the stored blocks' sizes depend on the
//! caller's buffers: blocks are copied straight from the input to the
//! output when both have room for a worthy block, and staged through the
//! window and the pending buffer otherwise. A different output-buffer size
//! therefore gives different (equally valid) bytes, which is why the Java
//! call pattern has to be reproduced and not only the input.

use super::{BlockState, Buffers, DeflateState, Flush, PENDING_BUFFER_SIZE, WINDOW_SIZE};

/// `MAX_STORED`: the longest stored block.
const MAX_STORED: usize = 65535;

impl DeflateState {
    /// `deflate_stored`.
    pub(super) fn deflate_stored(&mut self, buffers: &mut Buffers, flush: Flush) -> BlockState {
        let available_at_start = buffers.available_input();
        let last = self.copy_direct_blocks(buffers, flush);
        let used = available_at_start - buffers.available_input();
        if used != 0 {
            self.remember_direct_input(buffers, used);
        }
        if self.high_water < self.string_start {
            self.high_water = self.string_start;
        }
        if last {
            return BlockState::FinishDone;
        }
        if flush != Flush::None
            && flush != Flush::Finish
            && buffers.available_input() == 0
            && self.string_start as i64 == self.block_start
        {
            return BlockState::BlockDone;
        }
        self.stage_remaining_input(buffers);
        if self.high_water < self.string_start {
            self.high_water = self.string_start;
        }
        if self.write_staged_block(buffers, flush) {
            BlockState::FinishStarted
        } else {
            BlockState::NeedMore
        }
    }

    /// Copy as many worthy (or, when flushing, final) stored blocks as fit
    /// straight to the output; returns whether the last block was written.
    fn copy_direct_blocks(&mut self, buffers: &mut Buffers, flush: Flush) -> bool {
        let min_block = (PENDING_BUFFER_SIZE - 5).min(WINDOW_SIZE);
        loop {
            let header = ((self.pending.bit_count() + 42) >> 3) as usize;
            if buffers.available_output() < header {
                return false;
            }
            let room = buffers.available_output() - header;
            let mut left = (self.string_start as i64 - self.block_start) as usize;
            let all = left + buffers.available_input();
            let mut length = MAX_STORED.min(all).min(room);
            if length < min_block
                && ((length == 0 && flush != Flush::Finish)
                    || flush == Flush::None
                    || length != all)
            {
                return false;
            }
            let last = flush == Flush::Finish && length == all;
            self.pending.stored_block(&[], last);
            self.pending.patch_stored_length(length as u32);
            self.flush_pending(buffers);
            if left != 0 {
                left = left.min(length);
                let start = self.block_start as usize;
                buffers.output[buffers.written..buffers.written + left]
                    .copy_from_slice(&self.window[start..start + left]);
                buffers.written += left;
                self.total_out += left as u64;
                self.block_start += left as i64;
                length -= left;
            }
            if length != 0 {
                self.read_into_output(buffers, length);
                buffers.written += length;
                self.total_out += length as u64;
            }
            if last {
                return true;
            }
        }
    }

    /// Put the last window's worth of directly copied input into the
    /// window, as history for a later switch to a compressing level.
    fn remember_direct_input(&mut self, buffers: &Buffers, used: usize) {
        let consumed = &buffers.input[..buffers.read];
        if used >= WINDOW_SIZE {
            self.matches = 2;
            self.window[..WINDOW_SIZE].copy_from_slice(&consumed[consumed.len() - WINDOW_SIZE..]);
            self.string_start = WINDOW_SIZE;
            self.insert = self.string_start;
        } else {
            if 2 * WINDOW_SIZE - self.string_start <= used {
                self.slide_stored_window();
            }
            let at = self.string_start;
            self.window[at..at + used].copy_from_slice(&consumed[consumed.len() - used..]);
            self.string_start += used;
            self.insert += used.min(WINDOW_SIZE - self.insert);
        }
        self.block_start = self.string_start as i64;
    }

    /// Slide the window down by one window size, owing a hash slide.
    fn slide_stored_window(&mut self) {
        self.string_start -= WINDOW_SIZE;
        self.window
            .copy_within(WINDOW_SIZE..WINDOW_SIZE + self.string_start, 0);
        if self.matches < 2 {
            self.matches += 1;
        }
        if self.insert > self.string_start {
            self.insert = self.string_start;
        }
    }

    /// Fill the window with whatever input remains.
    fn stage_remaining_input(&mut self, buffers: &mut Buffers) {
        let mut have = 2 * WINDOW_SIZE - self.string_start;
        if buffers.available_input() > have && self.block_start >= WINDOW_SIZE as i64 {
            self.block_start -= WINDOW_SIZE as i64;
            self.slide_stored_window();
            have += WINDOW_SIZE;
        }
        let have = have.min(buffers.available_input());
        if have != 0 {
            let at = self.string_start;
            self.read_into_window(buffers, at, have);
            self.string_start += have;
            self.insert += have.min(WINDOW_SIZE - self.insert);
        }
    }

    /// Write a stored block from the window into the pending buffer when
    /// there is a worthy amount, or when flushing and it all fits; returns
    /// whether that was the last block.
    fn write_staged_block(&mut self, buffers: &mut Buffers, flush: Flush) -> bool {
        let header = ((self.pending.bit_count() + 42) >> 3) as usize;
        let have = (PENDING_BUFFER_SIZE - header).min(MAX_STORED);
        let min_block = have.min(WINDOW_SIZE);
        let left = (self.string_start as i64 - self.block_start) as usize;
        let flushing_all = (left != 0 || flush == Flush::Finish)
            && flush != Flush::None
            && buffers.available_input() == 0
            && left <= have;
        if left < min_block && !flushing_all {
            return false;
        }
        let length = left.min(have);
        let last = flush == Flush::Finish && buffers.available_input() == 0 && length == left;
        let start = self.block_start as usize;
        self.pending
            .stored_block(&self.window[start..start + length], last);
        self.block_start += length as i64;
        self.flush_pending(buffers);
        last
    }
}
