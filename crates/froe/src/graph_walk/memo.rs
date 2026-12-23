//! The shared exact memo: which nodes are claimed, which are done, and who
//! is waiting for the claimed ones.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError, RwLock};

use super::MemoScope;
use super::join::ParentLink;
use crate::packed_records::{RewrittenNodes, SegmentInterner};
use crate::segment::identifier::SegmentIdentifier;
use crate::segment::record::RecordIdentifier;

/// Enough that eight workers rarely meet on one lock.
const SHARDS: usize = 64;

/// One node in one scope, packed like every exact memo in froe.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct MemoKey {
    scope: MemoScope,
    packed: u64,
}

/// What a worker that wants a node's result must do.
pub(super) enum Claim {
    /// Nobody has this node: visit it.
    Fresh,
    /// Another visit has it: the waiter is registered.
    Waiting,
    /// It is done and published.
    Done(RecordIdentifier),
}

struct Shard<Place> {
    /// Claimed and not yet published, with the parents waiting: the live
    /// paths, one publication's worth of nodes per worker, and every node
    /// suspended behind a child that is still being visited elsewhere.
    claimed: HashMap<MemoKey, Vec<ParentLink<Place>>>,
    done: RewrittenNodes,
    /// Done nodes outside the shared scope, of which there are few.
    done_in_scope: HashMap<MemoKey, u64>,
}

impl<Place> Shard<Place> {
    fn done(&self, key: MemoKey) -> Option<u64> {
        if key.scope == MemoScope::SHARED {
            self.done.get(key.packed)
        } else {
            self.done_in_scope.get(&key).copied()
        }
    }
}

/// Slots of each table in a [`SegmentLookup`]. A power of two.
const LOOKUP_SLOTS: usize = 4096;

/// One worker's record of indices the shared interner already issued.
///
/// Every reference in the graph is packed, and unpacked when its node is
/// done. Doing that through the one lock all workers share made a walk over
/// many references slower with eight workers than with one. An index never
/// changes, so a copy needs no lock. Each segment has one possible slot: the
/// size is constant, and a collision only costs a turn at the lock.
pub(super) struct SegmentLookup {
    indices: Vec<(SegmentIdentifier, u32)>,
    identifiers: Vec<(SegmentIdentifier, u32)>,
}

impl SegmentLookup {
    pub(super) fn new() -> Self {
        // The interner never issues index 0, so it marks an empty slot.
        let nothing = SegmentIdentifier {
            most_significant_bits: 0,
            least_significant_bits: 0,
        };
        Self {
            indices: vec![(nothing, 0); LOOKUP_SLOTS],
            identifiers: vec![(nothing, 0); LOOKUP_SLOTS],
        }
    }

    fn slot_of(segment: SegmentIdentifier) -> usize {
        // Identifiers are random apart from a few marker bits at the top.
        segment.least_significant_bits as usize % LOOKUP_SLOTS
    }

    fn pack(&self, record: RecordIdentifier) -> Option<u64> {
        let (segment, index) = self.indices[Self::slot_of(record.segment)];
        (index != 0 && segment == record.segment)
            .then(|| u64::from(index) << 32 | u64::from(record.record_number))
    }

    fn unpack(&self, packed: u64) -> Option<RecordIdentifier> {
        let wanted = (packed >> 32) as u32;
        let (segment, index) = self.identifiers[wanted as usize % LOOKUP_SLOTS];
        (index == wanted).then_some(RecordIdentifier {
            segment,
            record_number: packed as u32,
        })
    }

    fn remember(&mut self, record: RecordIdentifier, packed: u64) {
        let index = (packed >> 32) as u32;
        let entry = (record.segment, index);
        self.indices[Self::slot_of(record.segment)] = entry;
        self.identifiers[index as usize % LOOKUP_SLOTS] = entry;
    }
}

pub(super) struct SharedMemo<Place> {
    segments: RwLock<SegmentInterner>,
    shards: Vec<Mutex<Shard<Place>>>,
}

impl<Place> SharedMemo<Place> {
    pub(super) fn new() -> Self {
        Self {
            segments: RwLock::new(SegmentInterner::new()),
            shards: (0..SHARDS)
                .map(|_| {
                    Mutex::new(Shard {
                        claimed: HashMap::new(),
                        done: RewrittenNodes::new(),
                        done_in_scope: HashMap::new(),
                    })
                })
                .collect(),
        }
    }

    pub(super) fn key(
        &self,
        lookup: &mut SegmentLookup,
        scope: MemoScope,
        record: RecordIdentifier,
    ) -> MemoKey {
        MemoKey {
            scope,
            packed: self.pack(lookup, record),
        }
    }

    fn pack(&self, lookup: &mut SegmentLookup, record: RecordIdentifier) -> u64 {
        if let Some(packed) = lookup.pack(record) {
            return packed;
        }
        let known = self
            .segments
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .pack_existing(record);
        let packed = known.unwrap_or_else(|| {
            self.segments
                .write()
                .unwrap_or_else(PoisonError::into_inner)
                .pack(record)
        });
        lookup.remember(record, packed);
        packed
    }

    fn unpack(&self, lookup: &mut SegmentLookup, packed: u64) -> RecordIdentifier {
        if let Some(record) = lookup.unpack(packed) {
            return record;
        }
        let record = self
            .segments
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .unpack(packed);
        lookup.remember(record, packed);
        record
    }

    fn shard(&self, key: MemoKey) -> MutexGuard<'_, Shard<Place>> {
        // The top bits of the same mix whose middle bits place the key in the
        // shard's own table, so the two choices stay independent.
        let mixed = key.packed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        self.shards[(mixed >> 58) as usize % SHARDS]
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Claims a node, or registers `waiter` with the visit that has it.
    /// `waiter` runs under the shard's lock, so the result cannot be
    /// published between the answer and the registration.
    pub(super) fn claim(
        &self,
        lookup: &mut SegmentLookup,
        key: MemoKey,
        waiter: impl FnOnce() -> ParentLink<Place>,
    ) -> Claim {
        let mut shard = self.shard(key);
        if let Some(packed) = shard.done(key) {
            drop(shard);
            return Claim::Done(self.unpack(lookup, packed));
        }
        if let Some(waiters) = shard.claimed.get_mut(&key) {
            waiters.push(waiter());
            return Claim::Waiting;
        }
        shard.claimed.insert(key, Vec::new());
        Claim::Fresh
    }

    /// The published result of a node, if it has one.
    pub(super) fn done(
        &self,
        lookup: &mut SegmentLookup,
        key: MemoKey,
    ) -> Option<RecordIdentifier> {
        let packed = self.shard(key).done(key);
        packed.map(|packed| self.unpack(lookup, packed))
    }

    /// Records a published result and returns the parents that wait for it.
    pub(super) fn complete(
        &self,
        lookup: &mut SegmentLookup,
        key: MemoKey,
        result: RecordIdentifier,
    ) -> Vec<ParentLink<Place>> {
        let packed = self.pack(lookup, result);
        let mut shard = self.shard(key);
        let waiters = shard
            .claimed
            .remove(&key)
            .expect("only a claimed node is completed, and only once");
        if key.scope == MemoScope::SHARED {
            shard.done.insert(key.packed, packed);
        } else {
            shard.done_in_scope.insert(key, packed);
        }
        waiters
    }

    /// Done nodes, recounted from the tables rather than read from a counter.
    pub(super) fn occupied(&self) -> u64 {
        self.shards
            .iter()
            .map(|shard| {
                let shard = shard.lock().unwrap_or_else(PoisonError::into_inner);
                (shard.done.occupied_slots() + shard.done_in_scope.len()) as u64
            })
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::{LOOKUP_SLOTS, MemoScope, SegmentLookup, SharedMemo};
    use crate::segment::identifier::SegmentIdentifier;
    use crate::segment::record::RecordIdentifier;

    fn record(segment: u64, record_number: u32) -> RecordIdentifier {
        RecordIdentifier {
            segment: SegmentIdentifier {
                most_significant_bits: segment,
                least_significant_bits: segment,
            },
            record_number,
        }
    }

    #[test]
    fn a_known_segment_needs_no_turn_at_the_shared_lock() {
        let memo = SharedMemo::<()>::new();
        let mut lookup = SegmentLookup::new();
        let first = memo.pack(&mut lookup, record(1, 1));
        let (sender, receiver) = mpsc::channel();
        std::thread::scope(|scope| {
            let locked = memo.segments.write().expect("lock");
            let (memo, lookup) = (&memo, &mut lookup);
            scope.spawn(move || {
                let second = memo.key(lookup, MemoScope::SHARED, record(1, 2));
                let unpacked = memo.unpack(lookup, second.packed);
                sender.send((second.packed, unpacked)).expect("send");
            });
            let answer = receiver.recv_timeout(Duration::from_secs(10));
            drop(locked);
            let (second, unpacked) = answer.expect("answered while the lock was taken");
            assert_eq!(second, first + 1);
            assert_eq!(unpacked, record(1, 2));
        });
    }

    #[test]
    fn segments_that_share_a_slot_keep_their_own_indices() {
        let memo = SharedMemo::<()>::new();
        let mut lookup = SegmentLookup::new();
        // Every segment has the slot of another one, in both tables.
        let records: Vec<_> = (0..3 * LOOKUP_SLOTS as u64).map(|n| record(n, 7)).collect();
        let packed: Vec<_> = records
            .iter()
            .map(|&record| memo.pack(&mut lookup, record))
            .collect();
        for (&record, &packed) in records.iter().zip(&packed) {
            assert_eq!(memo.pack(&mut lookup, record), packed);
            assert_eq!(memo.unpack(&mut lookup, packed), record);
            assert_eq!(memo.unpack(&mut SegmentLookup::new(), packed), record);
        }
    }
}
