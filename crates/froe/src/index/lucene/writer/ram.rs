//! `DocumentsWriterPerThread.bytesUsed()` as Lucene 4.7 (oak-lucene
//! 1.90.0's inlined copy) counts it, document by document: the RAM an
//! `IndexWriter` weighs against `ramBufferSizeMB` to flush within a
//! session.
//!
//! The count is Lucene's own bookkeeping, not the memory used: the term
//! byte and int pools in 32 KiB blocks (`ByteBlockPool`, `IntBlockPool`),
//! each field's term hash and posting arrays (`BytesRefHash`,
//! `ParallelPostingsArray`), and the norms and doc-values writers, whose
//! `ramBytesUsed` follows `RamUsageEstimator`'s JVM constants. Those
//! depend on the consumer JVM's object reference size — 4 bytes with
//! compressed oops (the image's default), 8 without (a heap past 32 GiB,
//! or `-XX:-UseCompressedOops`) — so every count is kept for both
//! ([`REFERENCE_SIZES`]); object headers (12), array headers (16) and the
//! 8-byte alignment are the same under either.

use std::collections::HashMap;

use super::DocValue;

/// The object reference sizes a 64-bit JVM runs with: compressed oops,
/// then plain ones.
pub(crate) const REFERENCE_SIZES: [i64; 2] = [4, 8];

/// `ByteBlockPool.BYTE_BLOCK_SIZE`.
const BYTE_BLOCK: i64 = 1 << 15;
/// `IntBlockPool.INT_BLOCK_SIZE`, in ints.
const INT_BLOCK: i64 = 1 << 13;
/// `ByteBlockPool.LEVEL_SIZE_ARRAY`.
const LEVEL_SIZE: [i64; 10] = [5, 14, 20, 30, 40, 40, 80, 80, 120, 200];
/// `ByteBlockPool.NEXT_LEVEL_ARRAY`.
const NEXT_LEVEL: [usize; 10] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 9];
/// `RamUsageEstimator.NUM_BYTES_OBJECT_HEADER`.
const HEADER: i64 = 12;
/// `RamUsageEstimator.NUM_BYTES_ARRAY_HEADER`.
const ARRAY_HEADER: i64 = 16;
/// The pages of `AbstractAppendingLongBuffer` the writers use.
const PAGE: usize = 1024;

/// `RamUsageEstimator.alignObjectSize`.
const fn align(size: i64) -> i64 {
    (size + 7) / 8 * 8
}

/// `RamUsageEstimator.sizeOf` of an array of `length` elements of `width`
/// bytes.
const fn array(width: i64, length: i64) -> i64 {
    align(ARRAY_HEADER + width * length)
}

/// `ArrayUtil.oversize` on a 64-bit JVM.
pub(crate) const fn oversize(minimum: i64, width: i64) -> i64 {
    let extra = if minimum >> 3 < 3 { 3 } else { minimum >> 3 };
    let size = minimum + extra;
    match width {
        4 => (size + 1) & 0x7fff_fffe,
        2 => (size + 3) & 0x7fff_fffc,
        1 => (size + 7) & 0x7fff_fff8,
        _ => size,
    }
}

/// The bytes `DataOutput.writeVInt` writes for `value`.
const fn vint_length(value: i32) -> i64 {
    let value = value as u32;
    if value < 1 << 7 {
        1
    } else if value < 1 << 14 {
        2
    } else if value < 1 << 21 {
        3
    } else if value < 1 << 28 {
        4
    } else {
        5
    }
}

/// `PackedInts.bitsRequired`.
const fn bits_required(value: i64) -> i64 {
    let bits = 64 - value.leading_zeros() as i64;
    if bits < 1 { 1 } else { bits }
}

/// `ramBytesUsed` of `PackedInts.getMutable(count, bits, COMPACT)`.
fn packed_bytes(count: i64, bits: i64, reference: i64) -> i64 {
    let small = align(HEADER + 8 + reference);
    match bits {
        8 => small + array(1, count),
        16 => small + array(2, count),
        32 => small + array(4, count),
        64 => small + array(8, count),
        24 => small + array(1, count * 3),
        48 => small + array(2, count * 3),
        1 | 2 | 4 => {
            let per_block = 64 / bits;
            small + array(8, (count + per_block - 1) / per_block)
        }
        _ => {
            let bytes = (count * bits + 7) / 8;
            align(HEADER + 12 + 8 + reference) + array(8, (bytes + 7) / 8)
        }
    }
}

/// An `AppendingDeltaPackedLongBuffer` (`delta`) or
/// `AppendingPackedLongBuffer` of 1024-value pages and `COMPACT` packing.
#[derive(Clone, Debug)]
struct Appending {
    delta: bool,
    /// `values.length`.
    slots: i64,
    /// Packed pages.
    packed: i64,
    /// `valuesBytes`, under each reference size.
    packed_bytes: [i64; 2],
    /// The page being filled.
    page: Vec<i64>,
}

impl Appending {
    fn new(delta: bool) -> Self {
        Self {
            delta,
            slots: 16,
            packed: 0,
            packed_bytes: [0; 2],
            page: Vec::with_capacity(PAGE),
        }
    }

    fn size(&self) -> i64 {
        self.packed * PAGE as i64 + self.page.len() as i64
    }

    fn add(&mut self, value: i64) {
        if self.page.len() == PAGE {
            if self.slots == self.packed {
                self.slots = oversize(self.packed + 1, 8);
            }
            self.pack();
            self.packed += 1;
            self.page.clear();
        }
        self.page.push(value);
    }

    fn pack(&mut self) {
        let minimum = self.page.iter().copied().min().unwrap_or(0);
        let maximum = self.page.iter().copied().max().unwrap_or(0);
        let count = self.page.len() as i64;
        for (at, reference) in REFERENCE_SIZES.iter().enumerate() {
            let bytes = if self.delta {
                let spread = maximum.wrapping_sub(minimum);
                if spread == 0 {
                    align(HEADER + 4)
                } else {
                    let bits = if spread < 0 {
                        64
                    } else {
                        bits_required(spread)
                    };
                    packed_bytes(count, bits, *reference)
                }
            } else {
                let bits = if minimum < 0 {
                    64
                } else {
                    bits_required(maximum)
                };
                packed_bytes(count, bits, *reference)
            };
            self.packed_bytes[at] += bytes;
        }
    }

    fn ram_bytes(&self, at: usize) -> i64 {
        let reference = REFERENCE_SIZES[at];
        let base = HEADER + 2 * reference + 8 + 8 + 4 + 8 + if self.delta { reference } else { 0 };
        let mut bytes = align(base)
            + array(8, PAGE as i64)
            + align(ARRAY_HEADER + reference * self.slots)
            + self.packed_bytes[at];
        if self.delta {
            bytes += array(8, self.slots);
        }
        bytes
    }
}

/// A `FixedBitSet` that `ensureCapacity` grows: its words.
#[derive(Clone, Debug)]
struct Bits {
    words: i64,
}

impl Bits {
    fn new() -> Self {
        Self { words: 1 }
    }

    fn ensure(&mut self, bit: i64) {
        if bit < self.words * 64 {
            return;
        }
        // `bits2words(bit)`, then `ArrayUtil.grow(words, needed + 1)`.
        let needed = (bit >> 6) + i64::from(bit & 63 != 0);
        if needed >= self.words {
            self.words = oversize(needed + 1, 8);
        }
    }

    /// `RamUsageEstimator.sizeOf(bits) + 64`.
    fn bytes(&self) -> i64 {
        array(8, self.words) + 64
    }
}

/// A `ByteBlockPool` over a tracking allocator: where the next byte goes.
#[derive(Clone, Debug)]
struct BytePool {
    upto: i64,
}

impl BytePool {
    const fn new() -> Self {
        Self { upto: BYTE_BLOCK }
    }

    fn next_buffer(&mut self, counted: &mut i64) {
        *counted += BYTE_BLOCK;
        self.upto = 0;
    }

    /// `newSlice` and `allocSlice`'s allocation of `size` bytes.
    fn slice(&mut self, size: i64, counted: &mut i64) {
        if self.upto > BYTE_BLOCK - size {
            self.next_buffer(counted);
        }
        self.upto += size;
    }

    /// `BytesRefHash.add`'s copy of a new term of `length` bytes.
    fn term(&mut self, length: i64, counted: &mut i64) {
        if 2 + length + self.upto > BYTE_BLOCK {
            self.next_buffer(counted);
        }
        self.upto += if length < 128 { length + 1 } else { length + 2 };
    }
}

/// A `BytesRefHash`'s id table: rehashed to twice its size once half full.
#[derive(Clone, Debug)]
struct HashTable {
    size: i64,
    count: i64,
}

impl HashTable {
    fn new(size: i64, counted: &mut i64) -> Self {
        *counted += 4 * size;
        Self { size, count: 0 }
    }

    fn added(&mut self, counted: &mut i64) {
        self.count += 1;
        if self.count == self.size / 2 {
            *counted += 4 * self.size;
            self.size *= 2;
        }
    }
}

/// One stream's current slice: its level and the next byte's offset.
#[derive(Clone, Copy, Debug, Default)]
struct Slice {
    level: u8,
    at: u8,
}

impl Slice {
    /// `TermsHashPerField.writeByte`, `count` times.
    fn write(&mut self, count: i64, pool: &mut BytePool, counted: &mut i64) {
        for _ in 0..count {
            if i64::from(self.at) == LEVEL_SIZE[usize::from(self.level)] - 1 {
                let level = NEXT_LEVEL[usize::from(self.level)];
                pool.slice(LEVEL_SIZE[level], counted);
                self.level = level as u8;
                self.at = 3;
            }
            self.at += 1;
        }
    }
}

/// One term of a field, as `FreqProxPostingsArray` keeps it.
#[derive(Clone, Debug, Default)]
struct TermState {
    streams: [Slice; 2],
    last_document: i32,
    last_code: i32,
    frequency: i32,
    last_position: i32,
    last_offset: i32,
}

/// One token as the inverter adds it.
#[derive(Clone, Debug)]
pub(crate) struct Occurrence {
    pub(crate) term: Vec<u8>,
    pub(crate) position: i32,
    pub(crate) start: i32,
    pub(crate) end: i32,
    pub(crate) payload: usize,
}

/// A field's `FreqProxTermsWriterPerField` and its hash.
#[derive(Clone, Debug)]
struct Postings {
    frequencies: bool,
    positions: bool,
    offsets: bool,
    per_posting: i64,
    capacity: i64,
    hash: HashTable,
    terms: HashMap<Vec<u8>, TermState>,
}

impl Postings {
    /// The writer of a field first met as `options` (`None`: not indexed,
    /// which turns every flag on), with its arrays of two postings and its
    /// table of four.
    fn new(
        options: Option<crate::index::lucene::codec::postings::IndexOptions>,
        counted: &mut i64,
    ) -> Self {
        use crate::index::lucene::codec::postings::IndexOptions;
        let (frequencies, positions, offsets) = match options {
            None => (true, true, true),
            Some(options) => (
                options >= IndexOptions::DocumentsAndFrequencies,
                options.has_positions(),
                options.has_offsets(),
            ),
        };
        let per_posting =
            20 + 4 * (i64::from(frequencies) + i64::from(positions) + i64::from(offsets));
        *counted += 2 * per_posting;
        let hash = HashTable::new(4, counted);
        Self {
            frequencies,
            positions,
            offsets,
            per_posting,
            capacity: 2,
            hash,
            terms: HashMap::new(),
        }
    }

    const fn streams(&self) -> i64 {
        if self.positions { 2 } else { 1 }
    }
}

/// A doc-values writer.
#[derive(Clone, Debug)]
enum Values {
    /// `NumericDocValuesWriter`: the norms (no `docsWithField`) or a
    /// numeric field.
    Numeric {
        pending: Appending,
        documents: Option<Bits>,
    },
    /// `SortedDocValuesWriter`.
    Sorted {
        dictionary: Dictionary,
        pending: Appending,
    },
    /// `SortedSetDocValuesWriter`.
    SortedSet {
        dictionary: Dictionary,
        pending: Appending,
        counts: Appending,
        current: Vec<i64>,
        capacity: i64,
        document: i64,
    },
    /// `BinaryDocValuesWriter`.
    Binary {
        lengths: Appending,
        blocks: i64,
        upto: i64,
        documents: Bits,
        added: i64,
    },
}

/// A sorted writer's `BytesRefHash` over its own pool.
#[derive(Clone, Debug)]
struct Dictionary {
    pool: BytePool,
    hash: HashTable,
    ids: HashMap<Vec<u8>, i64>,
}

impl Dictionary {
    fn new(counted: &mut i64) -> Self {
        Self {
            pool: BytePool::new(),
            hash: HashTable::new(16, counted),
            ids: HashMap::new(),
        }
    }

    /// The value's ord; a new one costs its bytes and `2 * 4` more.
    fn add(&mut self, value: &[u8], counted: &mut i64) -> i64 {
        if let Some(id) = self.ids.get(value) {
            return *id;
        }
        let id = self.ids.len() as i64;
        self.pool.term(value.len() as i64, counted);
        self.hash.added(counted);
        self.ids.insert(value.to_vec(), id);
        *counted += 8;
        id
    }
}

impl Values {
    /// The writer `value`'s type takes, as its constructor counts it.
    fn new(value: &DocValue, counted: &mut i64) -> Self {
        match value {
            DocValue::Numeric(_) => Values::Numeric {
                pending: Appending::new(true),
                documents: Some(Bits::new()),
            },
            DocValue::Sorted(_) => Values::Sorted {
                dictionary: Dictionary::new(counted),
                pending: Appending::new(true),
            },
            DocValue::SortedSet(_) => Values::SortedSet {
                dictionary: Dictionary::new(counted),
                pending: Appending::new(false),
                counts: Appending::new(true),
                current: Vec::new(),
                capacity: 8,
                document: 0,
            },
            DocValue::Binary(_) => Values::Binary {
                lengths: Appending::new(true),
                blocks: 0,
                upto: BYTE_BLOCK,
                documents: Bits::new(),
                added: 0,
            },
        }
    }

    fn ram_bytes(&self, at: usize) -> i64 {
        match self {
            Values::Numeric { pending, documents } => {
                pending.ram_bytes(at) + documents.as_ref().map_or(0, Bits::bytes)
            }
            Values::Sorted { pending, .. } => pending.ram_bytes(at),
            Values::SortedSet {
                pending, counts, ..
            } => pending.ram_bytes(at) + counts.ram_bytes(at),
            Values::Binary {
                lengths,
                blocks,
                documents,
                ..
            } => {
                lengths.ram_bytes(at)
                    + blocks * (BYTE_BLOCK + ARRAY_HEADER + REFERENCE_SIZES[at])
                    + documents.bytes()
            }
        }
    }
}

/// One field of the thread's segment.
#[derive(Clone, Debug)]
struct FieldRam {
    postings: Postings,
    norms: Option<Values>,
    values: Option<Values>,
}

/// The per-thread count.
#[derive(Clone, Debug)]
pub(crate) struct RamAccounting {
    /// What the counter holds apart from the writers' `ramBytesUsed`.
    counted: i64,
    pool: BytePool,
    int_upto: i64,
    fields: HashMap<String, FieldRam>,
}

impl Default for RamAccounting {
    fn default() -> Self {
        Self {
            counted: 0,
            pool: BytePool::new(),
            int_upto: INT_BLOCK,
            fields: HashMap::new(),
        }
    }
}

impl RamAccounting {
    /// `bytesUsed` under the reference size `REFERENCE_SIZES[at]`, the
    /// pending deletes left out.
    pub(crate) fn bytes_used(&self, at: usize) -> i64 {
        self.counted
            + self
                .fields
                .values()
                .map(|field| {
                    field.norms.as_ref().map_or(0, |norms| norms.ram_bytes(at))
                        + field
                            .values
                            .as_ref()
                            .map_or(0, |values| values.ram_bytes(at))
                })
                .sum::<i64>()
    }

    /// `DocFieldProcessorPerField`: a field the thread meets first, as the
    /// options its first value carries (`None` when not indexed).
    pub(crate) fn field(
        &mut self,
        name: &str,
        options: Option<crate::index::lucene::codec::postings::IndexOptions>,
    ) {
        if self.fields.contains_key(name) {
            return;
        }
        let postings = Postings::new(options, &mut self.counted);
        self.fields.insert(
            name.to_owned(),
            FieldRam {
                postings,
                norms: None,
                values: None,
            },
        );
    }

    /// `TermsHashPerField.add` for each token of `name` in document
    /// `document`, in order.
    pub(crate) fn invert(&mut self, name: &str, document: i32, tokens: &[Occurrence]) {
        let Some(field) = self.fields.get_mut(name) else {
            return;
        };
        let postings = &mut field.postings;
        let counted = &mut self.counted;
        let pool = &mut self.pool;
        let flags = postings_flags(postings);
        for token in tokens {
            if let Some(state) = postings.terms.get_mut(&token.term) {
                add_term(flags, state, document, token, pool, counted);
                continue;
            }
            // `BytesRefHash.add` of a new term: its bytes, a larger posting
            // array when full, a larger table when half full.
            pool.term(token.term.len() as i64, counted);
            let count = postings.terms.len() as i64;
            if count >= postings.capacity {
                let grown = oversize(postings.capacity + 1, postings.per_posting);
                *counted += postings.per_posting * (grown - postings.capacity);
                postings.capacity = grown;
            }
            postings.hash.added(counted);
            let streams = postings.streams();
            if 2 * streams + self.int_upto > INT_BLOCK {
                *counted += INT_BLOCK * 4;
                self.int_upto = 0;
            }
            self.int_upto += streams;
            if BYTE_BLOCK - pool.upto < 2 * streams * LEVEL_SIZE[0] {
                pool.next_buffer(counted);
            }
            for _ in 0..streams {
                pool.slice(LEVEL_SIZE[0], counted);
            }
            let mut state = TermState::default();
            new_term(flags, &mut state, document, token, pool, counted);
            postings.terms.insert(token.term.clone(), state);
        }
    }

    /// `NormsConsumerPerField.finish`: the field's norm for `document`.
    pub(crate) fn norm(&mut self, name: &str, document: i32, norm: u8) {
        let Some(field) = self.fields.get_mut(name) else {
            return;
        };
        let norms = field.norms.get_or_insert_with(|| Values::Numeric {
            pending: Appending::new(true),
            documents: None,
        });
        if let Values::Numeric { pending, .. } = norms {
            while pending.size() < i64::from(document) {
                pending.add(0);
            }
            pending.add(i64::from(norm as i8));
        }
    }

    /// `DocValuesProcessor.addField`: one field's value for `document`.
    pub(crate) fn doc_value(&mut self, name: &str, document: i32, value: &DocValue) {
        let Some(field) = self.fields.get_mut(name) else {
            return;
        };
        let counted = &mut self.counted;
        let document = i64::from(document);
        let values = field
            .values
            .get_or_insert_with(|| Values::new(value, counted));
        match (values, value) {
            (Values::Numeric { pending, documents }, DocValue::Numeric(number)) => {
                while pending.size() < document {
                    pending.add(0);
                }
                pending.add(*number);
                if let Some(documents) = documents {
                    documents.ensure(document);
                }
            }
            (
                Values::Sorted {
                    dictionary,
                    pending,
                },
                DocValue::Sorted(bytes),
            ) => {
                while pending.size() < document {
                    pending.add(-1);
                }
                let id = dictionary.add(bytes, counted);
                pending.add(id);
            }
            (
                Values::SortedSet {
                    dictionary,
                    pending,
                    counts,
                    current,
                    capacity,
                    document: at,
                },
                DocValue::SortedSet(all),
            ) => {
                for bytes in all {
                    if document != *at {
                        finish_set(pending, counts, current, at);
                    }
                    while *at < document {
                        counts.add(0);
                        *at += 1;
                    }
                    let id = dictionary.add(bytes, counted);
                    if current.len() as i64 == *capacity {
                        let grown = oversize(*capacity + 1, 4);
                        *counted += (grown - current.len() as i64) * 8;
                        *capacity = grown;
                    }
                    current.push(id);
                }
            }
            (
                Values::Binary {
                    lengths,
                    blocks,
                    upto,
                    documents,
                    added,
                },
                DocValue::Binary(bytes),
            ) => {
                while *added < document {
                    *added += 1;
                    lengths.add(0);
                }
                *added += 1;
                lengths.add(bytes.len() as i64);
                copy_paged(bytes.len() as i64, blocks, upto);
                documents.ensure(document);
            }
            // A type change throws before the writer is reached.
            _ => {}
        }
    }
}

/// `PagedBytes.copy` of `length` bytes into 32 KiB blocks.
fn copy_paged(length: i64, blocks: &mut i64, upto: &mut i64) {
    let mut left = length;
    if left == 0 {
        return;
    }
    if *upto == BYTE_BLOCK {
        *blocks += 1;
        *upto = 0;
    }
    loop {
        let room = BYTE_BLOCK - *upto;
        if room < left {
            *blocks += 1;
            *upto = 0;
            left -= room;
        } else {
            *upto += left;
            break;
        }
    }
}

/// `SortedSetDocValuesWriter.finishCurrentDoc`.
fn finish_set(
    pending: &mut Appending,
    counts: &mut Appending,
    current: &mut Vec<i64>,
    at: &mut i64,
) {
    current.sort_unstable();
    current.dedup();
    for ord in current.iter() {
        pending.add(*ord);
    }
    counts.add(current.len() as i64);
    current.clear();
    *at += 1;
}

#[derive(Clone, Copy)]
struct Flags {
    frequencies: bool,
    positions: bool,
    offsets: bool,
}

const fn postings_flags(postings: &Postings) -> Flags {
    Flags {
        frequencies: postings.frequencies,
        positions: postings.positions,
        offsets: postings.offsets,
    }
}

/// `writeProx`.
fn prox(
    state: &mut TermState,
    code: i32,
    token: &Occurrence,
    pool: &mut BytePool,
    counted: &mut i64,
) {
    let stream = &mut state.streams[1];
    if token.payload > 0 {
        let length = token.payload as i32;
        stream.write(vint_length(code.wrapping_shl(1) | 1), pool, counted);
        stream.write(vint_length(length), pool, counted);
        stream.write(i64::from(length), pool, counted);
    } else {
        stream.write(vint_length(code.wrapping_shl(1)), pool, counted);
    }
    state.last_position = token.position;
}

/// `writeOffsets`.
fn offsets(state: &mut TermState, token: &Occurrence, pool: &mut BytePool, counted: &mut i64) {
    let stream = &mut state.streams[1];
    stream.write(
        vint_length(token.start.wrapping_sub(state.last_offset)),
        pool,
        counted,
    );
    stream.write(
        vint_length(token.end.wrapping_sub(token.start)),
        pool,
        counted,
    );
    state.last_offset = token.start;
}

/// `FreqProxTermsWriterPerField.newTerm`.
fn new_term(
    flags: Flags,
    state: &mut TermState,
    document: i32,
    token: &Occurrence,
    pool: &mut BytePool,
    counted: &mut i64,
) {
    state.last_document = document;
    if !flags.frequencies {
        state.last_code = document;
        return;
    }
    state.last_code = document.wrapping_shl(1);
    state.frequency = 1;
    if flags.positions {
        prox(state, token.position, token, pool, counted);
        if flags.offsets {
            offsets(state, token, pool, counted);
        }
    }
}

/// `FreqProxTermsWriterPerField.addTerm`.
fn add_term(
    flags: Flags,
    state: &mut TermState,
    document: i32,
    token: &Occurrence,
    pool: &mut BytePool,
    counted: &mut i64,
) {
    if !flags.frequencies {
        if document != state.last_document {
            state.streams[0].write(vint_length(state.last_code), pool, counted);
            state.last_code = document.wrapping_sub(state.last_document);
            state.last_document = document;
        }
        return;
    }
    if document != state.last_document {
        if state.frequency == 1 {
            state.streams[0].write(vint_length(state.last_code | 1), pool, counted);
        } else {
            state.streams[0].write(vint_length(state.last_code), pool, counted);
            state.streams[0].write(vint_length(state.frequency), pool, counted);
        }
        state.frequency = 1;
        state.last_code = document.wrapping_sub(state.last_document).wrapping_shl(1);
        state.last_document = document;
        if flags.positions {
            prox(state, token.position, token, pool, counted);
            if flags.offsets {
                state.last_offset = 0;
                offsets(state, token, pool, counted);
            }
        }
        return;
    }
    state.frequency = state.frequency.wrapping_add(1);
    if flags.positions {
        let code = token.position.wrapping_sub(state.last_position);
        prox(state, code, token, pool, counted);
    }
    if flags.offsets {
        offsets(state, token, pool, counted);
    }
}
