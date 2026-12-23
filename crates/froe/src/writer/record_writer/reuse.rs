//! Memos of records already written, so a repetition references the first.
//!
//! One writer keeps its own. Several writers that fill one generation share
//! one, as Oak's pooled writers take their caches from one
//! `WriterCacheManager` per generation (`DefaultSegmentWriter`,
//! `SegmentWriteOperation`): memos of their own would each miss what the
//! others wrote, and the store would hold a value once per writer instead of
//! once. A segment must be written after every segment it references, so a
//! record enters the shared memo only once its segment has been written.

use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::{BuildHasher, Hash, RandomState};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::cache::{BoundedCache, CacheWeight};

/// Enough that eight writers rarely meet on one lock.
const SHARDS: usize = 64;

/// A key [`BoundedCache`] can hold, with its own way of charging for it.
pub(crate) trait ReuseKey: Eq + Hash + Clone {
    fn insert_into<Value: Clone + CacheWeight>(
        self,
        cache: &mut BoundedCache<Self, Value>,
        value: Value,
    );
}

impl<Key: Eq + Hash + CacheWeight + ?Sized> ReuseKey for Arc<Key> {
    fn insert_into<Value: Clone + CacheWeight>(
        self,
        cache: &mut BoundedCache<Self, Value>,
        value: Value,
    ) {
        cache.insert_shared(self, value);
    }
}

/// Records written by several writers, all in segments already written.
pub(crate) struct SharedRecords<Key, Value> {
    shards: Vec<Mutex<BoundedCache<Key, Value>>>,
    hasher: RandomState,
}

impl<Key: ReuseKey, Value: Clone + CacheWeight> SharedRecords<Key, Value> {
    /// `budget_bytes` bounds all shards together.
    pub(crate) fn new(budget_bytes: usize) -> Arc<Self> {
        Arc::new(Self {
            shards: (0..SHARDS)
                .map(|_| Mutex::new(BoundedCache::new(budget_bytes / SHARDS)))
                .collect(),
            hasher: RandomState::new(),
        })
    }

    fn shard<Query: Hash + ?Sized>(&self, key: &Query) -> MutexGuard<'_, BoundedCache<Key, Value>> {
        self.shards[self.hasher.hash_one(key) as usize % SHARDS]
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn get<Query: Eq + Hash + ?Sized>(&self, key: &Query) -> Option<Value>
    where
        Key: Borrow<Query>,
    {
        self.shard(key).get(key)
    }

    fn insert(&self, key: Key, value: Value) {
        let mut shard = self.shard(&key);
        key.insert_into(&mut shard, value);
    }
}

/// One writer's view of the records it may reference again.
pub(crate) enum RecordReuse<Key, Value> {
    /// This writer's own records, which it may reference at once.
    Own(BoundedCache<Key, Value>),
    /// The records of several writers.
    Shared {
        published: Arc<SharedRecords<Key, Value>>,
        /// Records of segments this writer had not written at `sequence`.
        /// Bounded by what one segment holds.
        unpublished: HashMap<Key, Value>,
        /// The writer's segment sequence at the last insertion.
        sequence: u32,
    },
}

impl<Key: ReuseKey, Value: Clone + CacheWeight> RecordReuse<Key, Value> {
    pub(crate) fn own(budget_bytes: usize) -> Self {
        Self::Own(BoundedCache::new(budget_bytes))
    }

    pub(crate) fn shared(published: &Arc<SharedRecords<Key, Value>>) -> Self {
        Self::Shared {
            published: Arc::clone(published),
            unpublished: HashMap::new(),
            sequence: 0,
        }
    }

    pub(crate) fn get<Query: Eq + Hash + ?Sized>(&self, key: &Query) -> Option<Value>
    where
        Key: Borrow<Query>,
    {
        match self {
            Self::Own(records) => records.get(key),
            Self::Shared {
                published,
                unpublished,
                ..
            } => unpublished.get(key).cloned().or_else(|| published.get(key)),
        }
    }

    /// Remembers a record. `segment_sequence` is the writer's current one:
    /// once it moves, every segment before it has been written, because a
    /// writer whose segment could not be written is not used again.
    pub(crate) fn insert(&mut self, key: Key, value: Value, segment_sequence: u32) {
        match self {
            Self::Own(records) => key.insert_into(records, value),
            Self::Shared {
                published,
                unpublished,
                sequence,
            } => {
                if *sequence != segment_sequence {
                    for (key, value) in unpublished.drain() {
                        published.insert(key, value);
                    }
                    *sequence = segment_sequence;
                }
                unpublished.insert(key, value);
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn used_bytes(&self) -> usize {
        match self {
            Self::Own(records) => records.used_bytes(),
            Self::Shared { .. } => panic!("only a writer's own records are measured"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{RecordReuse, SharedRecords};

    #[test]
    fn a_record_reaches_other_writers_only_after_its_segment() {
        let shared = SharedRecords::<Arc<[u8]>, usize>::new(1 << 20);
        let mut first = RecordReuse::shared(&shared);
        let second = RecordReuse::shared(&shared);
        let key = |text: &str| Arc::<[u8]>::from(text.as_bytes());

        first.insert(key("a"), 1, 1);
        first.insert(key("b"), 2, 1);
        assert_eq!(first.get(b"a".as_slice()), Some(1), "its own at once");
        assert_eq!(second.get(b"a".as_slice()), None, "not another's");

        first.insert(key("c"), 3, 2);
        assert_eq!(second.get(b"a".as_slice()), Some(1));
        assert_eq!(second.get(b"b".as_slice()), Some(2));
        assert_eq!(second.get(b"c".as_slice()), None, "the open segment");
        assert_eq!(first.get(b"c".as_slice()), Some(3));
    }
}
