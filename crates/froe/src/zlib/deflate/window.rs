//! The sliding window, its hash chains, and the match finder: `fill_window`,
//! `slide_hash`, `CLEAR_HASH`, `INSERT_STRING` and `longest_match` of zlib
//! 1.3.1 `deflate.c` (upstream madler/zlib `v1.3.1`; the portable,
//! non-`UNALIGNED_OK` variant the image's JDK builds).

use super::super::trees::{MAX_MATCH, MIN_MATCH};
use super::{Buffers, DeflateState, HASH_MASK, HASH_SHIFT, WINDOW_MASK, WINDOW_SIZE};

/// `MIN_LOOKAHEAD`: enough lookahead for a maximal match plus the string
/// inserted after it.
pub(super) const MIN_LOOKAHEAD: usize = MAX_MATCH + MIN_MATCH + 1;
/// `MAX_DIST`: matches are limited to this distance.
pub(super) const MAX_DISTANCE: usize = WINDOW_SIZE - MIN_LOOKAHEAD;
/// `WIN_INIT`: bytes after the data that the match finder may read.
const WINDOW_INIT: usize = MAX_MATCH;

impl DeflateState {
    /// `CLEAR_HASH`.
    pub(super) fn clear_hash(&mut self) {
        self.head.fill(0);
    }

    /// `slide_hash`: rebase every chain link by one window size.
    pub(super) fn slide_hash(&mut self) {
        let rebase = |position: &mut u16| {
            let value = usize::from(*position);
            *position = if value >= WINDOW_SIZE {
                (value - WINDOW_SIZE) as u16
            } else {
                0
            };
        };
        self.head.iter_mut().for_each(rebase);
        self.prev.iter_mut().for_each(rebase);
    }

    /// `UPDATE_HASH`.
    pub(super) fn update_hash(&mut self, byte: u8) {
        self.insert_hash = ((self.insert_hash << HASH_SHIFT) ^ usize::from(byte)) & HASH_MASK;
    }

    /// `INSERT_STRING`: hash the string at `position` and link it in;
    /// returns the previous head of its chain.
    pub(super) fn insert_string(&mut self, position: usize) -> usize {
        self.update_hash(self.window[position + MIN_MATCH - 1]);
        let head = self.head[self.insert_hash];
        self.prev[position & WINDOW_MASK] = head;
        self.head[self.insert_hash] = position as u16;
        usize::from(head)
    }

    /// `fill_window`: slide when needed and read input until the lookahead
    /// is sufficient or the input runs out.
    pub(super) fn fill_window(&mut self, buffers: &mut Buffers) {
        loop {
            let mut more = 2 * WINDOW_SIZE - self.lookahead - self.string_start;
            if self.string_start >= WINDOW_SIZE + MAX_DISTANCE {
                self.window
                    .copy_within(WINDOW_SIZE..2 * WINDOW_SIZE - more, 0);
                self.match_start = self.match_start.wrapping_sub(WINDOW_SIZE);
                self.string_start -= WINDOW_SIZE;
                self.block_start -= WINDOW_SIZE as i64;
                if self.insert > self.string_start {
                    self.insert = self.string_start;
                }
                self.slide_hash();
                more += WINDOW_SIZE;
            }
            if buffers.available_input() == 0 {
                break;
            }
            let read = self.read_into_window(buffers, self.string_start + self.lookahead, more);
            self.lookahead += read;
            if self.lookahead + self.insert >= MIN_MATCH {
                self.insert_pending_strings();
            }
            if self.lookahead >= MIN_LOOKAHEAD || buffers.available_input() == 0 {
                break;
            }
        }
        self.raise_high_water();
    }

    /// Re-prime the hash from the bytes before `strstart` and insert the
    /// strings `insert` counts, now that there is input after them.
    fn insert_pending_strings(&mut self) {
        let mut position = self.string_start - self.insert;
        self.insert_hash = usize::from(self.window[position]);
        self.update_hash(self.window[position + 1]);
        while self.insert > 0 {
            self.update_hash(self.window[position + MIN_MATCH - 1]);
            self.prev[position & WINDOW_MASK] = self.head[self.insert_hash];
            self.head[self.insert_hash] = position as u16;
            position += 1;
            self.insert -= 1;
            if self.lookahead + self.insert < MIN_MATCH {
                break;
            }
        }
    }

    /// Zero the `WIN_INIT` bytes after the data that were never written,
    /// and move the high-water mark past them.
    fn raise_high_water(&mut self) {
        let window_size = 2 * WINDOW_SIZE;
        if self.high_water >= window_size {
            return;
        }
        let current = self.string_start + self.lookahead;
        if self.high_water < current {
            let length = (window_size - current).min(WINDOW_INIT);
            self.window[current..current + length].fill(0);
            self.high_water = current + length;
        } else if self.high_water < current + WINDOW_INIT {
            let length =
                (current + WINDOW_INIT - self.high_water).min(window_size - self.high_water);
            self.window[self.high_water..self.high_water + length].fill(0);
            self.high_water += length;
        }
    }

    /// `longest_match`: follow the chain from `current_match` for the
    /// longest match at `strstart` longer than `prev_length`, setting
    /// `match_start`; the result is capped at the lookahead.
    pub(super) fn longest_match(&mut self, mut current_match: usize) -> usize {
        let mut chain_length = self.max_chain_length;
        let scan = self.string_start;
        let mut best_length = self.previous_length;
        let nice_match = self.nice_match.min(self.lookahead);
        let limit = self.string_start.saturating_sub(MAX_DISTANCE);
        let window = &self.window;
        let mut scan_end_previous = window[scan + best_length - 1];
        let mut scan_end = window[scan + best_length];
        if self.previous_length >= self.good_match {
            chain_length >>= 2;
        }
        loop {
            let candidate = current_match;
            // The third byte is not compared: equal hashes and equal first
            // two bytes imply it (HASH_BITS >= 8).
            if window[candidate + best_length] == scan_end
                && window[candidate + best_length - 1] == scan_end_previous
                && window[candidate] == window[scan]
                && window[candidate + 1] == window[scan + 1]
            {
                let length = match_length_from_third(window, scan, candidate);
                if length > best_length {
                    self.match_start = candidate;
                    best_length = length;
                    if length >= nice_match {
                        break;
                    }
                    scan_end_previous = window[scan + best_length - 1];
                    scan_end = window[scan + best_length];
                }
            }
            current_match = usize::from(self.prev[current_match & WINDOW_MASK]);
            if current_match <= limit {
                break;
            }
            chain_length = chain_length.wrapping_sub(1);
            if chain_length == 0 {
                break;
            }
        }
        best_length.min(self.lookahead)
    }
}

/// The unrolled comparison loop of `longest_match`: equal bytes from offset
/// 3, stopping at the first difference or at `MAX_MATCH`. The loop also
/// compares offset 258, but either outcome there yields 258.
fn match_length_from_third(window: &[u8], scan: usize, candidate: usize) -> usize {
    let mut length = MIN_MATCH;
    while length < MAX_MATCH && window[scan + length] == window[candidate + length] {
        length += 1;
    }
    length
}
