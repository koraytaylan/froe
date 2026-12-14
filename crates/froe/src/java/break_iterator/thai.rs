//! The `th` word iterator: the Thai rule automaton finds a run, and a run
//! holding two or more dictionary letters is divided into words.
//!
//! Spec: `docs/clean-room/spec-java-breakiterator.md` §3.3. Written
//! clean-room; no JDK or prior-port source consulted. Everything here is a
//! model fitted to the image's answers (the probe corpus and
//! `lucene-language/thai`), not a reading of how the image computes them.
//!
//! # The scan
//!
//! From a boundary the automaton reads on and the run ends where it last
//! accepted, as in the base iterator, with three exceptions around `ฯ`
//! (PAIYANNOI) and `ล` (LO LING), `EXT` standing for a code point that
//! extends what precedes it (a mark or format character):
//!
//! * inside a run of dictionary letters, `ฯ EXT* ล EXT*` followed by the
//!   end of the text, another `ฯ` or a *trigger* code point ends the run
//!   before the `ฯ`;
//! * at the start, `ฯ EXT* ล EXT* ฯ EXT*` is a run of its own;
//! * the automaton tells `ฯ` from `ๆ` after a dictionary letter only in
//!   that a soft hyphen after `ฯ` can join it to a following letter.
//!
//! # Whether a run is divided
//!
//! The run is divided when the dictionary letters the scan *read* — up to
//! the code point that stopped it, which can lie past the run's end — and a
//! few extra counts add up to two:
//!
//! * a run ending in a dictionary letter, `ฯ` and `EXT*` was read two code
//!   points further (`X EXT* Y`), or counts one more when a trigger comes
//!   next;
//! * each `ฯลฯ` read counts two more;
//! * a dictionary letter, `ฯ`, `EXT*` and a trigger inside the run count
//!   one more.
//!
//! A run starting `EXT* ฯ EXT* ล EXT*` before another dictionary letter,
//! with an `EXT` before the `ล` and no dictionary letter before the run,
//! answers its end twice instead.
//!
//! # The division
//!
//! The dictionary range starts at the run's first dictionary letter. From
//! a position the words that start there are tried longest first, depth
//! first, until a path of words reaches the range's end — or a code point
//! that no word contains, after at least one word. Failing that, the walk
//! that got furthest (the first such, the end of text counting one short
//! of itself) decides: its words are kept and the division resumes one
//! past where it failed; a position where nothing starts is skipped, and a
//! boundary is kept after it when it is the range's first. When the
//! position passes the range's end the last kept boundary gives way to the
//! end. A range of one code point is not divided (unless the scan ended it
//! before a `ฯ` and it does not start the run).

use super::Text;
use super::dictionary::{Dictionary, dictionary};
use super::tables::{Tables, tables};

/// THAI CHARACTER PAIYANNOI, `ฯ`.
const PAIYANNOI: u32 = 0x0E2F;
/// THAI CHARACTER LO LING, `ล`.
const LO_LING: u32 = 0x0E25;

/// The Thai letters, vowels and tone marks the dictionary division is for.
fn is_dictionary_letter(point: u32) -> bool {
    matches!(point, 0x0E01..=0x0E2E | 0x0E30..=0x0E3A | 0x0E40..=0x0E44 | 0x0E47..=0x0E4E)
}

/// The Thai iterator's boundaries, as code point indices.
pub(super) fn boundaries(text: &Text) -> Vec<usize> {
    let tables = tables();
    let scan = Scan {
        points: &text.points,
        classes: text
            .points
            .iter()
            .map(|&point| tables.thai_class(point))
            .collect(),
        tables,
        dictionary: dictionary(),
    };
    scan.boundaries()
}

struct Scan<'text> {
    points: &'text [u32],
    classes: Vec<u8>,
    tables: &'static Tables,
    dictionary: &'static Dictionary,
}

/// Where one scan of the automaton ended.
struct Run {
    /// The run's end: where the automaton last accepted.
    end: usize,
    /// One past the last code point the scan read.
    read: usize,
    /// The scan stopped before a `ฯ … ล` inside dictionary letters.
    stopped_before_paiyannoi: bool,
    /// The run is a whole `ฯลฯ` token.
    token: bool,
}

/// What [`Scan::search`] found from a position.
struct Search {
    /// A path of word ends reaching the range's end or a code point no word
    /// contains, and where it stopped.
    complete: Option<(Vec<usize>, usize)>,
    /// Otherwise the walk that got furthest: where it failed and the word
    /// ends before it.
    furthest: Option<(usize, Vec<usize>)>,
}

impl Scan<'_> {
    fn len(&self) -> usize {
        self.points.len()
    }

    fn is_letter(&self, at: usize) -> bool {
        is_dictionary_letter(self.points[at])
    }

    fn is_extend(&self, at: usize) -> bool {
        self.tables.thai_names.extend.contains(&self.classes[at])
    }

    fn is_trigger(&self, at: usize) -> bool {
        self.tables.thai_names.trigger.contains(&self.classes[at])
    }

    fn skip_extend(&self, mut at: usize) -> usize {
        while at < self.len() && self.is_extend(at) {
            at += 1;
        }
        at
    }

    /// Back from `at` over `EXT`, not past `floor`.
    fn back_over_extend(&self, mut at: usize, floor: usize) -> usize {
        while at > floor && self.is_extend(at) {
            at -= 1;
        }
        at
    }

    /// For the `ฯ` at `at`: past `ฯ EXT* ล EXT*`, when that follows.
    fn lo_ling_after(&self, at: usize) -> Option<usize> {
        let lo_ling = self.skip_extend(at + 1);
        (lo_ling < self.len() && self.points[lo_ling] == LO_LING)
            .then(|| self.skip_extend(lo_ling + 1))
    }

    fn boundaries(&self) -> Vec<usize> {
        let mut boundaries = Vec::new();
        let mut start = 0;
        while start < self.len() {
            let run = self.run(start);
            let end = run.end;
            if run.token {
                boundaries.push(end);
            } else if self.answers_twice(start) {
                boundaries.extend([end, end]);
            } else if self.is_divided(start, &run) {
                self.divide_run(start, &run, &mut boundaries);
            } else {
                boundaries.push(end);
            }
            start = end;
        }
        boundaries
    }

    /// One scan of the automaton from `start`.
    fn run(&self, start: usize) -> Run {
        let automaton = &self.tables.thai;
        let names = &self.tables.thai_names;
        let mut state = automaton.start;
        let mut run = Run {
            end: start + 1,
            read: start,
            stopped_before_paiyannoi: false,
            token: false,
        };
        let mut at = start;
        while at < self.len() {
            if self.points[at] == PAIYANNOI
                && let Some(after) = self.lo_ling_after(at)
            {
                let next = self.points.get(after).copied();
                if state == names.dictionary_run
                    && (next.is_none() || next == Some(PAIYANNOI) || self.is_trigger(after))
                {
                    run.read = (after + 1).min(self.len());
                    run.stopped_before_paiyannoi = true;
                    return run;
                }
                if (state == automaton.start || state == names.start_after_extend)
                    && next == Some(PAIYANNOI)
                {
                    state = names.token;
                    run.token = true;
                    at = self.skip_extend(after + 1);
                    run.end = at;
                    continue;
                }
            }
            state = automaton.step(state, self.classes[at]);
            at += 1;
            if state == automaton.dead {
                break;
            }
            if automaton.accepts(state) {
                run.end = at;
            }
        }
        run.read = at;
        run
    }

    /// A run `EXT* ฯ EXT* ล EXT*` before a dictionary letter, with an `EXT`
    /// before the `ล` and no dictionary letter before it.
    fn answers_twice(&self, start: usize) -> bool {
        let paiyannoi = self.skip_extend(start);
        if paiyannoi >= self.len()
            || self.points[paiyannoi] != PAIYANNOI
            || (start > 0 && self.is_letter(start - 1))
        {
            return false;
        }
        let Some(after) = self.lo_ling_after(paiyannoi) else {
            return false;
        };
        let lo_ling = self.back_over_extend(after - 1, 0);
        after < self.len() && self.is_letter(after) && (start..lo_ling).any(|at| self.is_extend(at))
    }

    /// Whether `at` is a `ฯ` after a dictionary letter (`EXT` between).
    fn follows_letter(&self, at: usize, floor: usize) -> bool {
        self.points[at] == PAIYANNOI
            && at > floor
            && self.is_letter(self.back_over_extend(at - 1, floor))
    }

    fn is_divided(&self, start: usize, run: &Run) -> bool {
        let end = run.end;
        let mut read = run.read;
        let mut extra = 0;
        let last = self.back_over_extend_end(start, end);
        if last > start + 1 && self.follows_letter(last - 1, start) {
            if end < self.len() && self.is_trigger(end) {
                extra = 1;
            } else {
                let mut past = end;
                if past < self.len() {
                    past = self.skip_extend(past + 1);
                }
                read = (past + 1).min(self.len());
            }
        }
        extra += 2 * self.count_tokens(start, read);
        if extra == 0
            && self
                .trigger_after_paiyannoi(start, start + 1, end, None)
                .is_some()
        {
            extra = 1;
        }
        let letters = (start..read).filter(|&at| self.is_letter(at)).count();
        letters + extra >= 2 && (start..end).any(|at| self.is_letter(at))
    }

    /// `end` moved back over the `EXT` that close the run `start..end`.
    fn back_over_extend_end(&self, start: usize, mut end: usize) -> usize {
        while end > start && self.is_extend(end - 1) {
            end -= 1;
        }
        end
    }

    /// Non-overlapping `ฯลฯ` in `start..end`, from the left.
    fn count_tokens(&self, start: usize, end: usize) -> usize {
        let mut count = 0;
        let mut at = start;
        while at + 3 <= end {
            if self.points[at..at + 3] == [PAIYANNOI, LO_LING, PAIYANNOI] {
                count += 1;
                at += 3;
            } else {
                at += 1;
            }
        }
        count
    }

    /// The first `ฯ` in `from..end` after a dictionary letter whose next
    /// code point past `EXT` is a trigger (at or before `limit`, if given).
    fn trigger_after_paiyannoi(
        &self,
        start: usize,
        from: usize,
        end: usize,
        limit: Option<usize>,
    ) -> Option<usize> {
        (from..end).find(|&at| {
            if !self.follows_letter(at, start) {
                return false;
            }
            let next = self.skip_extend(at + 1);
            next < self.len() && self.is_trigger(next) && limit.is_none_or(|limit| next <= limit)
        })
    }

    /// Divides the run from `start`, appending its boundaries.
    fn divide_run(&self, start: usize, run: &Run, boundaries: &mut Vec<usize>) {
        let end = run.end;
        let first = (start..end)
            .find(|&at| self.is_letter(at))
            .expect("a divided run holds a dictionary letter");
        let stopped = run.stopped_before_paiyannoi;
        if let Some(paiyannoi) = self.trigger_after_paiyannoi(start, first + 1, end, Some(end)) {
            // The letters before the `ฯ` are divided on their own.
            let mut letters_end = paiyannoi;
            while letters_end > first && !self.is_letter(letters_end - 1) {
                letters_end -= 1;
            }
            let (mut words, complete) = self.divide(first, letters_end, stopped, start);
            words.retain(|&at| at > start);
            if let Some(last) = words.last_mut()
                && *last == letters_end
            {
                *last = paiyannoi;
            }
            if complete {
                words.pop();
                words.push(paiyannoi);
            }
            boundaries.extend(words);
            boundaries.push(end);
            return;
        }
        let (mut words, complete) = self.divide(first, end, stopped, start);
        words.retain(|&at| at > start);
        if complete {
            words.pop();
            words.push(end);
        }
        boundaries.extend(words);
    }

    /// The word boundaries dividing `first..end`, and whether a path of
    /// words stopped short of `end` at a code point no word contains.
    fn divide(&self, first: usize, end: usize, stopped: bool, start: usize) -> (Vec<usize>, bool) {
        if end - first == 1 && !(stopped && first > start) {
            return (vec![end], false);
        }
        let mut kept = Vec::new();
        let mut at = first;
        let mut failed_gen = vec![0_u32; end - first + 1];
        let mut generation = 1_u32;
        loop {
            let search = self.search(first, at, end, &mut failed_gen, generation);
            if generation == u32::MAX {
                failed_gen.fill(0);
                generation = 1;
            } else {
                generation += 1;
            }
            if let Some((path, stop)) = search.complete {
                kept.extend(path);
                return (kept, stop < end);
            }
            let (failed, path) = search
                .furthest
                .expect("a search from inside the range walks");
            if failed == at && path.is_empty() {
                if at == first {
                    kept.extend([at, at + 1]);
                }
                at += 1;
            } else {
                kept.extend(path);
                at = failed + 1;
            }
            if at >= end {
                kept.pop();
                kept.push(end);
                return (kept, false);
            }
        }
    }

    /// The words starting at `at` (their ends, ascending) and where the
    /// walk through the trie failed (`end` when it ran into it).
    fn walk(&self, at: usize, end: usize) -> (Vec<usize>, usize) {
        let mut ends = Vec::new();
        let mut node = Dictionary::ROOT;
        let mut next = at;
        while next < end {
            let Some(child) = self.dictionary.child(node, self.points[next]) else {
                break;
            };
            node = child;
            next += 1;
            if self.dictionary.is_word_end(node) {
                ends.push(next);
            }
        }
        (ends, next)
    }

    /// The depth-first search for a path of words from `from`, longest
    /// word first. A position from which the search failed once fails
    /// again, and cannot improve the furthest walk, so it is not repeated.
    fn search(
        &self,
        first: usize,
        from: usize,
        end: usize,
        failed: &mut [u32],
        generation: u32,
    ) -> Search {
        let mut best: Option<(usize, Option<usize>)> = None;
        // Each frame: a position on the path and the word ends from it not
        // yet tried, shortest first (so the longest pops first).
        let mut stack: Vec<(usize, Vec<usize>)> = Vec::new();
        // Parent-pointer arena for candidate paths: `(word_end, parent_idx)`.
        let mut nodes: Vec<(usize, Option<usize>)> = Vec::new();
        let mut current: Option<usize> = None;
        let mut visit = Some(from);
        loop {
            if let Some(at) = visit.take() {
                if at == end || (current.is_some() && !self.dictionary.in_alphabet(self.points[at]))
                {
                    return Search {
                        complete: Some((reconstruct_path(&nodes, current), at)),
                        furthest: None,
                    };
                }
                let (ends, mut reached) = self.walk(at, end);
                if reached >= end && end == self.len() {
                    reached = end - 1;
                }
                if best.is_none_or(|(best_reached, _)| reached > best_reached) {
                    best = Some((reached, current));
                }
                stack.push((at, ends));
            }
            let Some((at, ends)) = stack.last_mut() else {
                return Search {
                    complete: None,
                    furthest: best.map(|(reached, node)| (reached, reconstruct_path(&nodes, node))),
                };
            };
            match ends.pop() {
                Some(next) if failed[next - first] != generation => {
                    nodes.push((next, current));
                    current = Some(nodes.len() - 1);
                    visit = Some(next);
                }
                Some(_) => {}
                None => {
                    failed[*at - first] = generation;
                    stack.pop();
                    current = current.and_then(|idx| nodes[idx].1);
                }
            }
        }
    }
}

/// Reconstructs the word-end sequence ending at `node` in forward order.
fn reconstruct_path(nodes: &[(usize, Option<usize>)], mut node: Option<usize>) -> Vec<usize> {
    let mut path = Vec::new();
    while let Some(idx) = node {
        let (end, parent) = nodes[idx];
        path.push(end);
        node = parent;
    }
    path.reverse();
    path
}

#[cfg(test)]
mod tests {
    use super::super::BreakIterator;

    fn collect_boundaries(text: &[u16]) -> Vec<usize> {
        let mut iterator = BreakIterator::thai_words(text);
        let mut boundaries = Vec::new();
        loop {
            let next = iterator.next();
            if next == BreakIterator::DONE {
                break;
            }
            boundaries.push(usize::try_from(next).expect("non-negative boundary"));
        }
        boundaries
    }

    #[test]
    fn many_short_two_char_thai_runs_segment_promptly() {
        let unit: Vec<u16> = "กข ".encode_utf16().collect();
        let single = collect_boundaries(&unit);
        let repeats = 25_000;
        let mut text = Vec::with_capacity(unit.len() * repeats);
        for _ in 0..repeats {
            text.extend_from_slice(&unit);
        }
        let boundaries = collect_boundaries(&text);
        assert_eq!(boundaries.len(), single.len() * repeats);
        assert_eq!(boundaries.last().copied(), Some(text.len()));
    }

    #[test]
    fn long_repeating_thai_word_chain_segments_promptly() {
        let mut text = "กง".repeat(10_000);
        text.push('\u{0E03}');
        text.push_str(&"ภาษาไทย".repeat(3_000));
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let boundaries = collect_boundaries(&utf16);
        assert!(boundaries.len() >= 10_000);
        assert!(boundaries.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(boundaries.last().copied(), Some(utf16.len()));
    }
}
