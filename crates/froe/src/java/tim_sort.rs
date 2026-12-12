//! `Collections.sort(list, comparator)` / `List.sort` / `Arrays.sort(Object[],
//! Comparator)`: the JDK's stable `TimSort`, reproduced down to the sequence
//! of comparator calls, so a comparator that throws — or that is not a
//! total preorder — fails, or orders, exactly as in the pinned image.
//!
//! For a total preorder every stable sort gives the same order; what this
//! module adds is the *calls*: which pairs are compared, in which order and
//! with which argument first. Oak's `FilterIterators.SortIterator` sorts
//! with a comparator that can throw (`PropertyStateValue.compareTo` on a
//! short DATE text or an unreadable binary) and that is not transitive for
//! DATE texts compared partly by text and partly by instant; the image's
//! exception is the one its call sequence meets first, and an inconsistent
//! answer can make the sort report `IllegalArgumentException: Comparison
//! method violates its general contract!`.
//!
//! # The algorithm
//!
//! Tim Peters' public description (`Objects/listsort.txt` in `CPython`), with
//! the constants and the choices the description leaves open settled by
//! the probe below:
//!
//! * fewer than [`MIN_MERGE`] (32) elements: one natural run, then binary
//!   insertion of the rest, no merging;
//! * otherwise `minrun` from the length's top five bits, plus one if any
//!   lower bit is set (between 16 and 32);
//! * a natural run is strictly descending (reversed in place) or
//!   non-descending, found by comparing each element (first argument) with
//!   its predecessor (second argument); a run shorter than `minrun` is
//!   extended by binary insertion, the inserted element the first argument;
//! * runs are kept on a stack whose lengths satisfy, for the top four
//!   `W, X, Y, Z` (`Z` on top), `X > Y + Z`, `W > X + Y` and `Y > Z`,
//!   merging `Y` with the smaller of `X` and `Z` while one fails (the
//!   four-run check of de Gouw et al., "`OpenJDK`'s
//!   `java.utils.Collection.sort()` is broken", CAV 2015); at the end the stack is merged from the top,
//!   `Y` with the smaller neighbour;
//! * a merge first gallops `B`'s first element into `A` and `A`'s last
//!   into `B`, then merges from the low end when `A` is not longer
//!   than `B`, else from the high end, one pair at a time until one side
//!   has won [`MIN_GALLOP`]-adapted times in a row, then galloping
//!   (exponential search from the cursor, offsets 1, 3, 7, …, then binary
//!   search); `min_gallop` drops by one for each galloping round that
//!   still wins, and rises by two (from at least zero) on leaving
//!   galloping; it starts at [`MIN_GALLOP`] (7) for each sort and carries
//!   across that sort's merges;
//! * a merge that finds its first run empty where a consistent comparator
//!   could not have emptied it reports the broken contract.
//!
//! Spec: this header, `listsort.txt`, and the `Comparator`/`List.sort`
//! Javadoc (stable; may throw `IllegalArgumentException` "if the comparator
//! is found to violate the Comparator contract").
//! Probe corpus: `tests/fixtures/clean-room/q13-tim-sort/` (every call of
//! 2,191 sorts of 0 to 2000 elements: random, with duplicates, natural
//! runs, galloping blocks, and an inconsistent tournament).
//! Written clean-room; no JDK or prior-port source consulted.

use std::cmp::Ordering;

/// Below this length the sort is binary insertion after one natural run.
pub(crate) const MIN_MERGE: usize = 32;

/// The initial `min_gallop`.
pub(crate) const MIN_GALLOP: usize = 7;

/// `IllegalArgumentException`'s message for a comparator the sort found
/// inconsistent.
pub(crate) const CONTRACT_VIOLATION: &str = "Comparison method violates its general contract!";

/// Why a sort stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SortError<E> {
    /// The comparator failed; the sort made no further call.
    Compare(E),
    /// `IllegalArgumentException` with [`CONTRACT_VIOLATION`].
    ContractViolation,
}

impl<E> From<E> for SortError<E> {
    fn from(error: E) -> Self {
        Self::Compare(error)
    }
}

/// Sorts `items` stably as the JDK's `TimSort` does, calling `compare`
/// exactly as it calls `Comparator.compare`. On an error `items` holds
/// some permutation of its elements (the JDK leaves the list partly
/// sorted; callers discard it).
pub(crate) fn sort<T, E, F>(items: &mut [T], compare: F) -> Result<(), SortError<E>>
where
    T: Copy,
    F: FnMut(&T, &T) -> Result<Ordering, E>,
{
    let length = items.len();
    if length < 2 {
        return Ok(());
    }
    let mut sorter = Sorter {
        items,
        compare,
        min_gallop: MIN_GALLOP,
        runs: Vec::new(),
    };
    if length < MIN_MERGE {
        let run = sorter.count_run(0, length)?;
        return sorter.binary_insert(0, length, run);
    }
    let min_run = min_run_length(length);
    let mut low = 0;
    while low < length {
        let mut run = sorter.count_run(low, length)?;
        if run < min_run {
            let forced = min_run.min(length - low);
            sorter.binary_insert(low, low + forced, low + run)?;
            run = forced;
        }
        sorter.runs.push(Run {
            base: low,
            length: run,
        });
        sorter.merge_collapse()?;
        low += run;
    }
    sorter.merge_force_collapse()
}

/// `minrun`: `n` while below [`MIN_MERGE`]; else the top bits of `n` that
/// fall below it, plus one if any bit shifted out was set.
fn min_run_length(mut length: usize) -> usize {
    let mut carry = 0;
    while length >= MIN_MERGE {
        carry |= length & 1;
        length >>= 1;
    }
    length + carry
}

/// A pending run: `items[base..base + length]`, sorted.
#[derive(Clone, Copy, Debug)]
struct Run {
    base: usize,
    length: usize,
}

struct Sorter<'a, T, F> {
    items: &'a mut [T],
    compare: F,
    min_gallop: usize,
    runs: Vec<Run>,
}

impl<T, E, F> Sorter<'_, T, F>
where
    T: Copy,
    F: FnMut(&T, &T) -> Result<Ordering, E>,
{
    /// `compare(first, second)`.
    fn order(&mut self, first: T, second: T) -> Result<Ordering, SortError<E>> {
        Ok((self.compare)(&first, &second)?)
    }

    /// The natural run starting at `low` (at least one element, two when
    /// `high - low >= 2`), made ascending.
    fn count_run(&mut self, low: usize, high: usize) -> Result<usize, SortError<E>> {
        let mut end = low + 1;
        if end == high {
            return Ok(1);
        }
        let items = &*self.items;
        let (next, first) = (items[end], items[low]);
        end += 1;
        if self.order(next, first)? == Ordering::Less {
            while end < high {
                let (next, previous) = (self.items[end], self.items[end - 1]);
                if self.order(next, previous)? != Ordering::Less {
                    break;
                }
                end += 1;
            }
            self.items[low..end].reverse();
        } else {
            while end < high {
                let (next, previous) = (self.items[end], self.items[end - 1]);
                if self.order(next, previous)? == Ordering::Less {
                    break;
                }
                end += 1;
            }
        }
        Ok(end - low)
    }

    /// Binary insertion of `items[start..high]` into the sorted
    /// `items[low..start]`; an element goes after every equal one.
    fn binary_insert(&mut self, low: usize, high: usize, start: usize) -> Result<(), SortError<E>> {
        for next in start.max(low + 1)..high {
            let pivot = self.items[next];
            let (mut left, mut right) = (low, next);
            while left < right {
                let middle = usize::midpoint(left, right);
                if self.order(pivot, self.items[middle])? == Ordering::Less {
                    right = middle;
                } else {
                    left = middle + 1;
                }
            }
            self.items.copy_within(left..next, left + 1);
            self.items[left] = pivot;
        }
        Ok(())
    }

    /// Restores the stack invariants after a push.
    fn merge_collapse(&mut self) -> Result<(), SortError<E>> {
        while self.runs.len() > 1 {
            let mut at = self.runs.len() - 2;
            let length = |runs: &[Run], index: usize| runs[index].length;
            let runs = &self.runs;
            if (at >= 1 && length(runs, at - 1) <= length(runs, at) + length(runs, at + 1))
                || (at >= 2 && length(runs, at - 2) <= length(runs, at - 1) + length(runs, at))
            {
                if length(runs, at - 1) < length(runs, at + 1) {
                    at -= 1;
                }
            } else if length(runs, at) > length(runs, at + 1) {
                break;
            }
            self.merge_at(at)?;
        }
        Ok(())
    }

    /// Merges every pending run, from the top.
    fn merge_force_collapse(&mut self) -> Result<(), SortError<E>> {
        while self.runs.len() > 1 {
            let mut at = self.runs.len() - 2;
            if at > 0 && self.runs[at - 1].length < self.runs[at + 1].length {
                at -= 1;
            }
            self.merge_at(at)?;
        }
        Ok(())
    }

    /// Merges runs `at` and `at + 1`.
    fn merge_at(&mut self, at: usize) -> Result<(), SortError<E>> {
        let Run {
            base: mut base1,
            length: mut length1,
        } = self.runs[at];
        let Run {
            base: base2,
            length: mut length2,
        } = self.runs[at + 1];
        self.runs[at].length = length1 + length2;
        self.runs.remove(at + 1);

        // Where B's first element goes in A: A's elements before it stay.
        let key = self.items[base2];
        let skipped = gallop_right(
            key,
            &self.items[base1..base1 + length1],
            0,
            &mut self.compare,
        )?;
        base1 += skipped;
        length1 -= skipped;
        if length1 == 0 {
            return Ok(());
        }
        // Where A's last element goes in B: B's elements after it stay.
        let key = self.items[base1 + length1 - 1];
        length2 = gallop_left(
            key,
            &self.items[base2..base2 + length2],
            length2 - 1,
            &mut self.compare,
        )?;
        if length2 == 0 {
            return Ok(());
        }
        if length1 <= length2 {
            self.merge_low(base1, length1, base2, length2)
        } else {
            self.merge_high(base1, length1, base2, length2)
        }
    }

    /// Merges from the low end, A (the shorter) copied aside. A's first
    /// element is known to go after B's first; A's last after all of B.
    fn merge_low(
        &mut self,
        base1: usize,
        mut length1: usize,
        base2: usize,
        mut length2: usize,
    ) -> Result<(), SortError<E>> {
        let aside: Vec<T> = self.items[base1..base1 + length1].to_vec();
        let (mut cursor1, mut cursor2, mut destination) = (0, base2, base1);
        self.items[destination] = self.items[cursor2];
        destination += 1;
        cursor2 += 1;
        length2 -= 1;
        if length2 == 0 || length1 == 1 {
            return self.finish_low(&aside, cursor1, cursor2, destination, length1, length2);
        }
        let mut min_gallop = self.min_gallop;
        'outer: loop {
            let (mut wins1, mut wins2) = (0usize, 0usize);
            // One pair at a time until a side wins `min_gallop` in a row.
            loop {
                let (b, a) = (self.items[cursor2], aside[cursor1]);
                if (self.compare)(&b, &a)? == Ordering::Less {
                    self.items[destination] = b;
                    destination += 1;
                    cursor2 += 1;
                    wins2 += 1;
                    wins1 = 0;
                    length2 -= 1;
                    if length2 == 0 {
                        break 'outer;
                    }
                } else {
                    self.items[destination] = a;
                    destination += 1;
                    cursor1 += 1;
                    wins1 += 1;
                    wins2 = 0;
                    length1 -= 1;
                    if length1 == 1 {
                        break 'outer;
                    }
                }
                if (wins1 | wins2) >= min_gallop {
                    break;
                }
            }
            // Galloping.
            loop {
                let key = self.items[cursor2];
                wins1 = gallop_right(
                    key,
                    &aside[cursor1..cursor1 + length1],
                    0,
                    &mut self.compare,
                )?;
                if wins1 != 0 {
                    self.items[destination..destination + wins1]
                        .copy_from_slice(&aside[cursor1..cursor1 + wins1]);
                    destination += wins1;
                    cursor1 += wins1;
                    length1 -= wins1;
                    if length1 <= 1 {
                        break 'outer;
                    }
                }
                self.items[destination] = self.items[cursor2];
                destination += 1;
                cursor2 += 1;
                length2 -= 1;
                if length2 == 0 {
                    break 'outer;
                }
                let key = aside[cursor1];
                wins2 = gallop_left(
                    key,
                    &self.items[cursor2..cursor2 + length2],
                    0,
                    &mut self.compare,
                )?;
                if wins2 != 0 {
                    self.items
                        .copy_within(cursor2..cursor2 + wins2, destination);
                    destination += wins2;
                    cursor2 += wins2;
                    length2 -= wins2;
                    if length2 == 0 {
                        break 'outer;
                    }
                }
                self.items[destination] = aside[cursor1];
                destination += 1;
                cursor1 += 1;
                length1 -= 1;
                if length1 == 1 {
                    break 'outer;
                }
                min_gallop = min_gallop.saturating_sub(1);
                if wins1 < MIN_GALLOP && wins2 < MIN_GALLOP {
                    break;
                }
            }
            min_gallop += 2;
        }
        self.min_gallop = min_gallop.max(1);
        self.finish_low(&aside, cursor1, cursor2, destination, length1, length2)
    }

    /// The end of [`Self::merge_low`]: one element of A left goes after the
    /// rest of B; more go as they are; none means the comparator broke
    /// its contract (A's last element must outlast B).
    fn finish_low(
        &mut self,
        aside: &[T],
        cursor1: usize,
        cursor2: usize,
        destination: usize,
        length1: usize,
        length2: usize,
    ) -> Result<(), SortError<E>> {
        match length1 {
            1 => {
                self.items
                    .copy_within(cursor2..cursor2 + length2, destination);
                self.items[destination + length2] = aside[cursor1];
                Ok(())
            }
            0 => Err(SortError::ContractViolation),
            _ => {
                self.items[destination..destination + length1]
                    .copy_from_slice(&aside[cursor1..cursor1 + length1]);
                Ok(())
            }
        }
    }

    /// Merges from the high end, B (the shorter) copied aside. B's last
    /// element is known to go before A's last; B's first before all of A.
    fn merge_high(
        &mut self,
        base1: usize,
        mut length1: usize,
        base2: usize,
        mut length2: usize,
    ) -> Result<(), SortError<E>> {
        let aside: Vec<T> = self.items[base2..base2 + length2].to_vec();
        // Cursors and the destination point one past the next element.
        let mut cursor1 = base1 + length1;
        let mut cursor2 = length2;
        let mut destination = base2 + length2;
        destination -= 1;
        cursor1 -= 1;
        self.items[destination] = self.items[cursor1];
        length1 -= 1;
        if length1 == 0 || length2 == 1 {
            return self.finish_high(&aside, cursor1, cursor2, destination, length1, length2);
        }
        let mut min_gallop = self.min_gallop;
        'outer: loop {
            let (mut wins1, mut wins2) = (0usize, 0usize);
            loop {
                let (b, a) = (aside[cursor2 - 1], self.items[cursor1 - 1]);
                if (self.compare)(&b, &a)? == Ordering::Less {
                    destination -= 1;
                    cursor1 -= 1;
                    self.items[destination] = a;
                    wins1 += 1;
                    wins2 = 0;
                    length1 -= 1;
                    if length1 == 0 {
                        break 'outer;
                    }
                } else {
                    destination -= 1;
                    cursor2 -= 1;
                    self.items[destination] = b;
                    wins2 += 1;
                    wins1 = 0;
                    length2 -= 1;
                    if length2 == 1 {
                        break 'outer;
                    }
                }
                if (wins1 | wins2) >= min_gallop {
                    break;
                }
            }
            loop {
                let key = aside[cursor2 - 1];
                let first1 = cursor1 - length1;
                wins1 = length1
                    - gallop_right(
                        key,
                        &self.items[first1..cursor1],
                        length1 - 1,
                        &mut self.compare,
                    )?;
                if wins1 != 0 {
                    destination -= wins1;
                    cursor1 -= wins1;
                    length1 -= wins1;
                    self.items
                        .copy_within(cursor1..cursor1 + wins1, destination);
                    if length1 == 0 {
                        break 'outer;
                    }
                }
                destination -= 1;
                cursor2 -= 1;
                self.items[destination] = aside[cursor2];
                length2 -= 1;
                if length2 == 1 {
                    break 'outer;
                }
                let key = self.items[cursor1 - 1];
                wins2 =
                    length2 - gallop_left(key, &aside[..cursor2], length2 - 1, &mut self.compare)?;
                if wins2 != 0 {
                    destination -= wins2;
                    cursor2 -= wins2;
                    length2 -= wins2;
                    self.items[destination..destination + wins2]
                        .copy_from_slice(&aside[cursor2..cursor2 + wins2]);
                    if length2 <= 1 {
                        break 'outer;
                    }
                }
                destination -= 1;
                cursor1 -= 1;
                self.items[destination] = self.items[cursor1];
                length1 -= 1;
                if length1 == 0 {
                    break 'outer;
                }
                min_gallop = min_gallop.saturating_sub(1);
                if wins1 < MIN_GALLOP && wins2 < MIN_GALLOP {
                    break;
                }
            }
            min_gallop += 2;
        }
        self.min_gallop = min_gallop.max(1);
        self.finish_high(&aside, cursor1, cursor2, destination, length1, length2)
    }

    /// The end of [`Self::merge_high`] (cursors one past): one element of
    /// B left goes before the rest of A; more go as they are; none means
    /// the comparator broke its contract (B's first must outlast A).
    fn finish_high(
        &mut self,
        aside: &[T],
        cursor1: usize,
        cursor2: usize,
        destination: usize,
        length1: usize,
        length2: usize,
    ) -> Result<(), SortError<E>> {
        match length2 {
            1 => {
                let destination = destination - length1;
                let cursor1 = cursor1 - length1;
                self.items
                    .copy_within(cursor1..cursor1 + length1, destination);
                self.items[destination - 1] = aside[cursor2 - 1];
                Ok(())
            }
            0 => Err(SortError::ContractViolation),
            _ => {
                self.items[destination - length2..destination]
                    .copy_from_slice(&aside[cursor2 - length2..cursor2]);
                Ok(())
            }
        }
    }
}

/// The leftmost position in the sorted `run` at which `key` could go
/// (before every element equal to it), searching outwards from `hint`.
fn gallop_left<T, E, F>(
    key: T,
    run: &[T],
    hint: usize,
    compare: &mut F,
) -> Result<usize, SortError<E>>
where
    T: Copy,
    F: FnMut(&T, &T) -> Result<Ordering, E>,
{
    gallop(key, run, hint, compare, |order| order == Ordering::Greater)
}

/// The rightmost position in the sorted `run` at which `key` could go
/// (after every element equal to it), searching outwards from `hint`.
fn gallop_right<T, E, F>(
    key: T,
    run: &[T],
    hint: usize,
    compare: &mut F,
) -> Result<usize, SortError<E>>
where
    T: Copy,
    F: FnMut(&T, &T) -> Result<Ordering, E>,
{
    gallop(key, run, hint, compare, |order| order != Ordering::Less)
}

/// The number of elements of `run` that `key` goes after, where `after`
/// says whether `compare(key, element)` puts `key` after `element`
/// (`run` is sorted, so the answer is monotone). Probes `hint`, then
/// gallops away from it by offsets 1, 3, 7, … until the answer flips or
/// the run ends, then binary-searches the last gap.
fn gallop<T, E, F>(
    key: T,
    run: &[T],
    hint: usize,
    compare: &mut F,
    after: impl Fn(Ordering) -> bool,
) -> Result<usize, SortError<E>>
where
    T: Copy,
    F: FnMut(&T, &T) -> Result<Ordering, E>,
{
    let length = run.len();
    // The answer lies in (below, above]: `key` goes after run[below] (or
    // below is -1) and not after run[above] (or above is length).
    let (mut below, mut above): (isize, isize);
    let (mut previous, mut offset) = (0usize, 1usize);
    if after(compare(&key, &run[hint])?) {
        // Gallop right: key goes after run[hint + previous].
        let limit = length - hint;
        while offset < limit && after(compare(&key, &run[hint + offset])?) {
            previous = offset;
            offset = (offset << 1) + 1;
        }
        offset = offset.min(limit);
        below = (hint + previous) as isize;
        above = (hint + offset) as isize;
    } else {
        // Gallop left: key does not go after run[hint - previous].
        let limit = hint + 1;
        while offset < limit && !after(compare(&key, &run[hint - offset])?) {
            previous = offset;
            offset = (offset << 1) + 1;
        }
        offset = offset.min(limit);
        below = hint as isize - offset as isize;
        above = (hint - previous) as isize;
    }
    // Now run[below] < key-position <= run[above]; binary search between.
    below += 1;
    while below < above {
        let middle = below + ((above - below) >> 1);
        if after(compare(&key, &run[middle as usize])?) {
            below = middle + 1;
        } else {
            above = middle;
        }
    }
    Ok(above as usize)
}

#[cfg(test)]
#[path = "tim_sort_tests.rs"]
mod tests;
