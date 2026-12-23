//! The shared exact memo: which nodes are claimed, which are done, and who
//! is waiting for the claimed ones.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError, RwLock};

use super::MemoScope;
use super::join::ParentLink;
use crate::packed_records::{RewrittenNodes, SegmentInterner};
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

    pub(super) fn key(&self, scope: MemoScope, record: RecordIdentifier) -> MemoKey {
        MemoKey {
            scope,
            packed: self.pack(record),
        }
    }

    fn pack(&self, record: RecordIdentifier) -> u64 {
        let known = self
            .segments
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .pack_existing(record);
        known.unwrap_or_else(|| {
            self.segments
                .write()
                .unwrap_or_else(PoisonError::into_inner)
                .pack(record)
        })
    }

    fn unpack(&self, packed: u64) -> RecordIdentifier {
        self.segments
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .unpack(packed)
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
    pub(super) fn claim(&self, key: MemoKey, waiter: impl FnOnce() -> ParentLink<Place>) -> Claim {
        let mut shard = self.shard(key);
        if let Some(packed) = shard.done(key) {
            drop(shard);
            return Claim::Done(self.unpack(packed));
        }
        if let Some(waiters) = shard.claimed.get_mut(&key) {
            waiters.push(waiter());
            return Claim::Waiting;
        }
        shard.claimed.insert(key, Vec::new());
        Claim::Fresh
    }

    /// The published result of a node, if it has one.
    pub(super) fn done(&self, key: MemoKey) -> Option<RecordIdentifier> {
        let packed = self.shard(key).done(key);
        packed.map(|packed| self.unpack(packed))
    }

    /// Records a published result and returns the parents that wait for it.
    pub(super) fn complete(
        &self,
        key: MemoKey,
        result: RecordIdentifier,
    ) -> Vec<ParentLink<Place>> {
        let packed = self.pack(result);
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
