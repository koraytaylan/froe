//! `DocumentsWriterFlushControl` under `FlushByRamOrCountsPolicy`, as
//! Oak's `IndexWriterConfig` sets it up: a 16 MiB RAM buffer
//! (`LuceneIndexWriterConfig`'s default, which `LuceneIndexEditorProvider`
//! never changes), no document-count flush, no delete-count flush
//! (`oak.index.lucene.maxBufferedDeleteTerms` is unset).
//!
//! After each document the writer adds, the per-thread writer's bytes
//! ([`crate::index::lucene::writer::LuceneIndexWriter::ram_bytes_used`])
//! and its pending deletes (`BufferedUpdates`), the delete queue's global
//! buffer and the frozen packets the `BufferedUpdatesStream` holds are
//! weighed against the buffer: at or past it, that thread's segment is
//! flushed before the next call. A delete past the buffer, or the frozen
//! packets past half of it after a flush, make the writer apply every
//! buffered delete at once.
//!
//! Every count is kept under both object reference sizes
//! ([`REFERENCE_SIZES`]), since `RamUsageEstimator` sizes a delete by the
//! consumer JVM's: where the two disagree on a flush, the outcome depends
//! on that JVM's heap, which froe cannot see.

use std::collections::{HashMap, HashSet};

use crate::index::lucene::writer::ram::REFERENCE_SIZES;

/// `IndexWriterConfig.ramBufferSizeMB` (16) in bytes.
pub(crate) const RAM_BUFFER_BYTES: i64 = 16 * 1024 * 1024;
/// `RamUsageEstimator.NUM_BYTES_OBJECT_HEADER`.
const HEADER: i64 = 12;
/// The delete field, `:path`, in chars.
const PATH_FIELD_CHARS: i64 = 5;
/// `RAMOutputStream`'s buffer.
const RAM_FILE_BUFFER: i64 = 1024;

/// `BufferedUpdates.BYTES_PER_DEL_TERM`.
const fn bytes_per_term(reference: i64) -> i64 {
    9 * reference + 7 * HEADER + 40
}

/// `BufferedUpdates.BYTES_PER_DEL_QUERY`.
const fn bytes_per_query(reference: i64) -> i64 {
    5 * reference + 2 * HEADER + 8 + 24
}

/// `FrozenBufferedUpdates.BYTES_PER_DEL_QUERY`: a frozen packet's own,
/// smaller, size of a query.
const fn frozen_query_bytes(reference: i64) -> i64 {
    reference + 4 + 24
}

/// `BufferedUpdates.BYTES_PER_DEL_DOCID`.
const fn bytes_per_document(reference: i64) -> i64 {
    2 * reference + HEADER + 4
}

/// What `addTerm` adds for a new `:path` term.
const fn term_bytes(reference: i64, term: &[u8]) -> i64 {
    bytes_per_term(reference) + term.len() as i64 + 2 * PATH_FIELD_CHARS
}

/// The bytes `DataOutput.writeVInt` writes.
const fn vint_length(value: usize) -> i64 {
    let mut length = 1;
    let mut rest = value >> 7;
    while rest != 0 {
        length += 1;
        rest >>= 7;
    }
    length
}

/// `PrefixCodedTerms.getSizeInBytes` of `:path` terms: the `RAMFile`'s
/// 1 KiB buffers.
fn prefix_coded_bytes(terms: &HashSet<Vec<u8>>) -> i64 {
    let mut sorted: Vec<&Vec<u8>> = terms.iter().collect();
    sorted.sort();
    let mut written = 0i64;
    let mut last: &[u8] = &[];
    for (at, term) in sorted.into_iter().enumerate() {
        let prefix = last
            .iter()
            .zip(term.iter())
            .take_while(|(left, right)| left == right)
            .count();
        let suffix = term.len() - prefix;
        written += vint_length(prefix << 1 | usize::from(at == 0));
        if at == 0 {
            // The first term's field: `writeString(":path")`.
            written += 1 + PATH_FIELD_CHARS;
        }
        written += vint_length(suffix) + suffix as i64;
        last = term;
    }
    (written + RAM_FILE_BUFFER - 1) / RAM_FILE_BUFFER * RAM_FILE_BUFFER
}

/// One delete the queue holds.
#[derive(Clone, Debug)]
pub(crate) enum QueuedDelete {
    /// A `:path` term.
    Term(Vec<u8>),
    /// A `PrefixQuery` on `:path`.
    Prefix(Vec<u8>),
}

/// What a call asks of the writer, under each reference size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Pressure {
    /// The thread's segment is flushed.
    pub(crate) flush: [bool; 2],
    /// Every buffered delete is applied (`applyAllDeletes`).
    pub(crate) apply: [bool; 2],
}

/// The flush control's counts.
#[derive(Clone, Debug, Default)]
pub(crate) struct FlushControl {
    /// Whether a per-thread writer exists.
    thread: bool,
    /// `numDocsInRAM`.
    documents: i32,
    /// The deletes its slice has not applied yet.
    slice: Vec<QueuedDelete>,
    /// Its `pendingUpdates`: terms and queries.
    pending_terms: HashMap<Vec<u8>, i32>,
    pending_queries: HashSet<Vec<u8>>,
    pending: [i64; 2],
    /// The queue's global buffer.
    global_terms: HashSet<Vec<u8>>,
    global_queries: HashSet<Vec<u8>>,
    global: [i64; 2],
    /// `BufferedUpdatesStream`'s packets, oldest first: each one's
    /// generation and bytes; their sum is its `bytesUsed`.
    packets: Vec<(i64, [i64; 2])>,
    /// `BufferedUpdatesStream.nextGen` less one (it starts at 1).
    generations: i64,
}

impl FlushControl {
    /// A delete into the global buffer (`tryApplyGlobalSlice`).
    fn buffer_globally(&mut self, delete: &QueuedDelete) {
        match delete {
            QueuedDelete::Term(term) => {
                if self.global_terms.insert(term.clone()) {
                    for (at, reference) in REFERENCE_SIZES.iter().enumerate() {
                        self.global[at] += term_bytes(*reference, term);
                    }
                }
            }
            QueuedDelete::Prefix(prefix) => {
                if self.global_queries.insert(prefix.clone()) {
                    for (at, reference) in REFERENCE_SIZES.iter().enumerate() {
                        self.global[at] += bytes_per_query(*reference);
                    }
                }
            }
        }
    }

    /// `DeleteSlice.apply(pendingUpdates, numDocsInRAM)`.
    fn apply_slice(&mut self) {
        for delete in std::mem::take(&mut self.slice) {
            match delete {
                QueuedDelete::Term(term) => {
                    if self
                        .pending_terms
                        .insert(term.clone(), self.documents)
                        .is_none()
                    {
                        for (at, reference) in REFERENCE_SIZES.iter().enumerate() {
                            self.pending[at] += term_bytes(*reference, &term);
                        }
                    }
                }
                QueuedDelete::Prefix(prefix) => {
                    if self.pending_queries.insert(prefix) {
                        for (at, reference) in REFERENCE_SIZES.iter().enumerate() {
                            self.pending[at] += bytes_per_query(*reference);
                        }
                    }
                }
            }
        }
    }

    /// `BufferedUpdatesStream.bytesUsed`.
    fn stream(&self, at: usize) -> i64 {
        self.packets.iter().map(|(_, bytes)| bytes[at]).sum()
    }

    /// `getDeleteBytesUsed`.
    fn delete_bytes(&self, at: usize) -> i64 {
        self.global[at] + self.stream(at)
    }

    /// `BufferedUpdatesStream.getNextGen`: the next generation.
    fn next_generation(&mut self) -> i64 {
        self.generations += 1;
        self.generations
    }

    /// `BufferedUpdatesStream.push`: a packet of `bytes` at the next
    /// generation, returned.
    fn push(&mut self, bytes: [i64; 2]) -> i64 {
        let generation = self.next_generation();
        self.packets.push((generation, bytes));
        generation
    }

    /// The global buffer frozen into a packet, when it holds anything.
    fn freeze_global(&mut self) {
        if !self.global_terms.is_empty() || !self.global_queries.is_empty() {
            let mut bytes = [0; 2];
            for (at, reference) in REFERENCE_SIZES.iter().enumerate() {
                bytes[at] = prefix_coded_bytes(&self.global_terms)
                    + self.global_queries.len() as i64 * frozen_query_bytes(*reference);
            }
            self.push(bytes);
        }
        self.global_terms.clear();
        self.global_queries.clear();
        self.global = [0; 2];
    }

    /// A document `updateDocument` (with its `:path` term) or
    /// `addDocument` (without) took; `kept` is false for one whose
    /// processing threw, which `deleteDocID` drops and which neither
    /// buffers its delete nor counts toward a flush. `writer` is the
    /// thread's own bytes after it.
    pub(crate) fn document(
        &mut self,
        term: Option<&str>,
        kept: bool,
        writer: [i64; 2],
    ) -> Pressure {
        self.thread = true;
        if !kept {
            for (at, reference) in REFERENCE_SIZES.iter().enumerate() {
                self.pending[at] += bytes_per_document(*reference);
            }
            self.documents += 1;
            return Pressure::default();
        }
        // `finishDocument(delTerm)`: the term into the queue and the global
        // buffer, then the slice into the thread's deletes — unless this is
        // the thread's first document.
        if let Some(path) = term {
            let term = QueuedDelete::Term(path.as_bytes().to_vec());
            self.buffer_globally(&term);
            self.slice.push(term);
        }
        if self.documents == 0 {
            self.slice.clear();
        } else {
            self.apply_slice();
        }
        self.documents += 1;
        let mut pressure = Pressure::default();
        for (at, own) in writer.iter().enumerate() {
            let active = own + self.pending[at];
            pressure.flush[at] = active + self.delete_bytes(at) >= RAM_BUFFER_BYTES;
            // `onUpdate` is `onInsert` and `onDelete`; `addDocument`'s
            // `onInsert` alone never asks for an apply-all.
            pressure.apply[at] = term.is_some() && self.delete_bytes(at) > RAM_BUFFER_BYTES;
        }
        pressure
    }

    /// One `deleteDocuments` call.
    pub(crate) fn delete(&mut self, delete: QueuedDelete) -> Pressure {
        self.buffer_globally(&delete);
        if self.thread {
            self.slice.push(delete);
        }
        let mut pressure = Pressure::default();
        for (at, slot) in pressure.apply.iter_mut().enumerate() {
            *slot = self.delete_bytes(at) > RAM_BUFFER_BYTES;
        }
        pressure
    }

    /// `applyAllDeletes` with the flag set: the global buffer frozen, then
    /// every packet applied to every segment and pruned. Returns the
    /// generation `applyDeletesAndUpdates` gives every segment, or `None`
    /// when there was no packet (the segments keep theirs).
    pub(crate) fn applied_all(&mut self) -> Option<i64> {
        self.freeze_global();
        let applied = self.apply_generation();
        self.packets.clear();
        applied
    }

    /// `applyDeletesAndUpdates`, over every segment or a merge's
    /// (`_mergeInit`): the generation it gives them, or `None` when there
    /// was no packet (they keep theirs).
    pub(crate) fn apply_generation(&mut self) -> Option<i64> {
        let any = !self.packets.is_empty();
        let generation = self.next_generation();
        any.then_some(generation)
    }

    /// `BufferedUpdatesStream.prune`: the packets older than every
    /// segment's generation (`oldest`, `None` for no segment) dropped.
    pub(crate) fn prune(&mut self, oldest: Option<i64>) {
        let oldest = oldest.unwrap_or(i64::MAX);
        self.packets.retain(|(generation, _)| *generation >= oldest);
    }

    /// The thread's segment flushed: the global buffer frozen with it and
    /// the thread's queries kept as its private packet, both pushed
    /// (`publishFlushedSegment`). Returns whether the frozen packets
    /// already held then pass half the buffer, so the writer applies every
    /// delete next, and the flushed segment's generation.
    pub(crate) fn flushed(&mut self) -> ([bool; 2], i64) {
        self.apply_slice();
        let mut apply = [false; 2];
        for (at, flag) in apply.iter_mut().enumerate() {
            *flag = self.stream(at) > RAM_BUFFER_BYTES / 2;
        }
        self.freeze_global();
        let generation = if self.pending_queries.is_empty() {
            self.next_generation()
        } else {
            let mut bytes = [0; 2];
            for (at, reference) in REFERENCE_SIZES.iter().enumerate() {
                bytes[at] = self.pending_queries.len() as i64 * frozen_query_bytes(*reference);
            }
            self.push(bytes)
        };
        self.thread = false;
        self.documents = 0;
        self.slice.clear();
        self.pending_terms.clear();
        self.pending_queries.clear();
        self.pending = [0; 2];
        (apply, generation)
    }

    /// The per-thread writer's pending deletes and the delete bytes, for a
    /// trace: `(active minus the writer's own, deletes)`.
    #[cfg(test)]
    pub(crate) fn counts(&self, at: usize) -> (i64, i64) {
        (self.pending[at], self.delete_bytes(at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_delete_sizes_follow_the_reference_size() {
        // `RamProbe` in the image: 160 and 76 with compressed oops, 196
        // and 96 without.
        assert_eq!(bytes_per_term(4), 160);
        assert_eq!(bytes_per_query(4), 76);
        assert_eq!(bytes_per_term(8), 196);
        assert_eq!(bytes_per_query(8), 96);
        assert_eq!(term_bytes(4, b"/d/0"), 174);
    }
}
