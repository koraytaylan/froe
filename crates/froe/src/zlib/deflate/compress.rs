//! The compressing block functions of zlib 1.3.1 `deflate.c`:
//! `deflate_fast` (levels 1–3), `deflate_slow` (levels 4–9, lazy matching)
//! and `deflate_huff` (`Z_HUFFMAN_ONLY`).

use super::super::trees::MIN_MATCH;
use super::window::{MAX_DISTANCE, MIN_LOOKAHEAD};
use super::{BlockState, Buffers, DeflateState, Flush, Strategy};

/// `TOO_FAR`: length-3 matches farther than this are not worth it.
const TOO_FAR: usize = 4096;

/// What the top of a compression loop decided after refilling the window.
enum Lookahead {
    /// Enough input (or a flush) to continue.
    Ready,
    /// Return `need_more`: more input is needed.
    NeedMore,
    /// The input is exhausted: finish the block.
    Exhausted,
}

impl DeflateState {
    /// The shared head of `deflate_fast` and `deflate_slow`.
    fn ensure_lookahead(&mut self, buffers: &mut Buffers, flush: Flush) -> Lookahead {
        if self.lookahead >= MIN_LOOKAHEAD {
            return Lookahead::Ready;
        }
        self.fill_window(buffers);
        if self.lookahead < MIN_LOOKAHEAD && flush == Flush::None {
            return Lookahead::NeedMore;
        }
        if self.lookahead == 0 {
            return Lookahead::Exhausted;
        }
        Lookahead::Ready
    }

    /// Insert the string at `strstart` when there are enough bytes for it;
    /// returns the previous chain head, or 0 (`NIL`).
    fn insert_current_string(&mut self) -> usize {
        if self.lookahead >= MIN_MATCH {
            self.insert_string(self.string_start)
        } else {
            0
        }
    }

    /// `deflate_fast`: greedy matching, inserting only short matches.
    pub(super) fn deflate_fast(&mut self, buffers: &mut Buffers, flush: Flush) -> BlockState {
        loop {
            match self.ensure_lookahead(buffers, flush) {
                Lookahead::Ready => {}
                Lookahead::NeedMore => return BlockState::NeedMore,
                Lookahead::Exhausted => break,
            }
            let hash_head = self.insert_current_string();
            if hash_head != 0 && self.string_start - hash_head <= MAX_DISTANCE {
                self.match_length = self.longest_match(hash_head);
            }
            let must_flush = if self.match_length >= MIN_MATCH {
                self.emit_fast_match()
            } else {
                let literal = self.window[self.string_start];
                self.lookahead -= 1;
                self.string_start += 1;
                self.blocks.tally_literal(literal)
            };
            if must_flush && let Some(state) = self.flush_block(buffers, false) {
                return state;
            }
        }
        self.insert = self.string_start.min(MIN_MATCH - 1);
        self.finish_compression(buffers, flush)
    }

    /// Tally the match `deflate_fast` found and step over it.
    fn emit_fast_match(&mut self) -> bool {
        let must_flush = self.blocks.tally_match(
            self.string_start - self.match_start,
            self.match_length - MIN_MATCH,
        );
        self.lookahead -= self.match_length;
        // `max_insert_length` is `max_lazy_match`.
        if self.match_length <= self.max_lazy_match && self.lookahead >= MIN_MATCH {
            self.match_length -= 1;
            loop {
                self.string_start += 1;
                self.insert_string(self.string_start);
                self.match_length -= 1;
                if self.match_length == 0 {
                    break;
                }
            }
            self.string_start += 1;
        } else {
            self.string_start += self.match_length;
            self.match_length = 0;
            self.insert_hash = usize::from(self.window[self.string_start]);
            self.update_hash(self.window[self.string_start + 1]);
        }
        must_flush
    }

    /// `deflate_slow`: lazy matching — a match is taken only if the next
    /// position has no longer one.
    pub(super) fn deflate_slow(&mut self, buffers: &mut Buffers, flush: Flush) -> BlockState {
        loop {
            match self.ensure_lookahead(buffers, flush) {
                Lookahead::Ready => {}
                Lookahead::NeedMore => return BlockState::NeedMore,
                Lookahead::Exhausted => break,
            }
            let hash_head = self.insert_current_string();
            self.find_lazy_match(hash_head);
            if self.previous_length >= MIN_MATCH && self.match_length <= self.previous_length {
                if self.emit_previous_match()
                    && let Some(state) = self.flush_block(buffers, false)
                {
                    return state;
                }
            } else if self.match_available {
                let literal = self.window[self.string_start - 1];
                if self.blocks.tally_literal(literal) {
                    self.flush_block_only(buffers, false);
                }
                self.string_start += 1;
                self.lookahead -= 1;
                if buffers.available_output() == 0 {
                    return BlockState::NeedMore;
                }
            } else {
                self.match_available = true;
                self.string_start += 1;
                self.lookahead -= 1;
            }
        }
        if self.match_available {
            let literal = self.window[self.string_start - 1];
            self.blocks.tally_literal(literal);
            self.match_available = false;
        }
        self.insert = self.string_start.min(MIN_MATCH - 1);
        self.finish_compression(buffers, flush)
    }

    /// Remember the previous match and look for one at `strstart`.
    fn find_lazy_match(&mut self, hash_head: usize) {
        self.previous_length = self.match_length;
        self.previous_match = self.match_start;
        self.match_length = MIN_MATCH - 1;
        if hash_head == 0
            || self.previous_length >= self.max_lazy_match
            || self.string_start - hash_head > MAX_DISTANCE
        {
            return;
        }
        self.match_length = self.longest_match(hash_head);
        let is_weak = self.strategy == Strategy::Filtered
            || (self.match_length == MIN_MATCH
                && self.string_start.wrapping_sub(self.match_start) > TOO_FAR);
        if self.match_length <= 5 && is_weak {
            self.match_length = MIN_MATCH - 1;
        }
    }

    /// Tally the previous position's match and insert the strings it covers;
    /// returns whether the block must be flushed.
    fn emit_previous_match(&mut self) -> bool {
        let max_insert = self.string_start + self.lookahead - MIN_MATCH;
        let must_flush = self.blocks.tally_match(
            self.string_start - 1 - self.previous_match,
            self.previous_length - MIN_MATCH,
        );
        self.lookahead -= self.previous_length - 1;
        self.previous_length -= 2;
        loop {
            self.string_start += 1;
            if self.string_start <= max_insert {
                self.insert_string(self.string_start);
            }
            self.previous_length -= 1;
            if self.previous_length == 0 {
                break;
            }
        }
        self.match_available = false;
        self.match_length = MIN_MATCH - 1;
        self.string_start += 1;
        must_flush
    }

    /// `deflate_huff`: literals only, no hash table.
    pub(super) fn deflate_huffman(&mut self, buffers: &mut Buffers, flush: Flush) -> BlockState {
        loop {
            if self.lookahead == 0 {
                self.fill_window(buffers);
                if self.lookahead == 0 {
                    if flush == Flush::None {
                        return BlockState::NeedMore;
                    }
                    break;
                }
            }
            self.match_length = 0;
            let literal = self.window[self.string_start];
            self.lookahead -= 1;
            self.string_start += 1;
            if self.blocks.tally_literal(literal)
                && let Some(state) = self.flush_block(buffers, false)
            {
                return state;
            }
        }
        self.insert = 0;
        self.finish_compression(buffers, flush)
    }
}
