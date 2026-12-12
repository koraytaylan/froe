//! `ContentMirrorStoreStrategy` at query time (QI §2.3): `query`, the
//! exact `PathIterator` walk, and `count`.
//!
//! Every order here is the store's: the key nodes and the mirror nodes are
//! visited in raw `getChildNodeEntries()` order — the map record's hash
//! order (`record-layer.md` §7), never sorted and never `:childOrder` —
//! and the keys of a lookup in **reverse** of the `values` set's iteration
//! order, because each key's one-element iterator is pushed onto the back
//! of a deque that is always read from the back.
//!
//! The storage reader of plans 0007 and 0011–0012
//! ([`crate::index::property::mirror`]) sorts what it reads for
//! comparison, so this walk reads the nodes directly; it shares that
//! reader's `match` test ([`crate::index::strict_boolean`], Oak's
//! `getBoolean`).
//!
//! **A node-record cycle** below the storage node (a node record that is
//! its own descendant, which no store Oak writes holds) is walked as Oak
//! walks it: `PathIterator` keeps no record of where it has been, so each
//! lap of the cycle repeats below the last with a longer path (review
//! follow-up 3 of task 1375, probed over a cyclic node state in
//! `tests/fixtures/query-review-1375-3/out/cycle-*.tsv`). As in the image:
//!
//! * a lap the `ALL_CHILDREN` pruning cuts ends the walk normally;
//! * a lap that reaches a `match` node counts reads, so the read limit
//!   stops the walk (`RuntimeNodeTraversalException` at the multiple of
//!   `TRAVERSING_WARN` past `limitReads`) unless the heap runs out first:
//!   every path the cursor returns is kept (`PathCursor`'s distinct set,
//!   and `knownPaths` when the path contains the value), each longer than
//!   the last. froe refuses as `R-query-heap` once the paths a cyclic walk
//!   has kept exceed [`CYCLE_RETAINED_LIMIT`], far below the probed
//!   failure;
//! * a lap that reaches no `match` and that pruning can no longer cut
//!   counts and returns nothing, so Oak walks on, its path and iterator
//!   stack deepening, until its heap is exhausted (the probe was still
//!   walking after 120 s); froe refuses it as `R-query-heap` at the record
//!   that closes the second such lap.

use std::collections::{HashMap, HashSet};

use crate::content::NodeState;
use crate::index::strict_boolean;
use crate::query::QueryError;
use crate::query::model::filter::{Filter, PathRestriction};
use crate::query::model::settings::Settings;
use crate::segment::record::RecordIdentifier;

use super::counting::{CountingNodeVisitor, count_sync, estimated_node_count, long_value};
use super::{
    ENTRY_COUNT_PROPERTY_NAME, IndexPaths, KEY_COUNT_PROPERTY_NAME, PathIterable, check_read_limit,
    concat, first_element, is_ancestor, parent_path, relativize, unreadable,
};

/// `ContentMirrorStoreStrategy.TRAVERSING_WARN` (`oak.traversing.warn`,
/// unset in the image): the read limit is checked at every multiple.
pub(crate) const TRAVERSING_WARN: i32 = 10_000;

/// The refusal of a walk whose memory grows past the image's heap.
const HEAP_RULE: &str = "R-query-heap";

/// The path bytes a walk that has met a node-record cycle may keep in the
/// cursor's distinct set and `knownPaths` before froe refuses it as
/// `R-query-heap` (module docs). A 768 MiB heap in the image ran out after
/// keeping about 773 million characters of such paths (27 802 rows,
/// `tests/fixtures/query-review-1375-3/out/cycle-self.tsv`), while the
/// probed cycle that reaches the read limit kept 12 527 454
/// (`cycle-wide.tsv`); 32 MiB sits between, far below the failure.
pub(crate) const CYCLE_RETAINED_LIMIT: u64 = 32 * 1024 * 1024;

/// `10 * NodeCounterEditor.DEFAULT_RESOLUTION`: the entries assumed per
/// key, and what a key without an approximate count adds.
const ENTRIES_PER_KEY: i64 = 10 * 1000;

/// `ContentMirrorStoreStrategy.query(filter, indexName, indexMeta,
/// indexStorageNodeName, values)`: the lazily evaluated `Iterable` of the
/// paths the index holds for `values` (QI §2.3.1).
pub(crate) struct MirrorQuery<'a> {
    filter_path: String,
    index: Option<NodeState<'a>>,
    values: Option<Vec<String>>,
    path_prefix: String,
    prepend_path_prefix: bool,
    settings: &'a Settings,
}

impl<'a> MirrorQuery<'a> {
    /// The strategy of a property index (`pathPrefix = ""`,
    /// `prependPathPrefix = true`) over the storage child `storage_name`
    /// of the definition node `index_meta`. `values` are the encoded keys
    /// in the set's iteration order; `None` is "every value" (`IS NOT
    /// NULL`, ranges, `LIKE`).
    pub(crate) fn new(
        filter: &Filter,
        index_meta: &NodeState<'a>,
        storage_name: &str,
        values: Option<Vec<String>>,
        settings: &'a Settings,
    ) -> Result<Self, QueryError> {
        Ok(Self {
            filter_path: filter_path(filter),
            index: index_meta
                .child_node(storage_name)
                .map_err(|error| unreadable(&error))?,
            values,
            path_prefix: String::new(),
            prepend_path_prefix: true,
            settings,
        })
    }

    /// `new ContentMirrorStoreStrategy(name, pathPrefix,
    /// prependPathPrefix)`: the form Lucene's synchronous property indexes
    /// use (QI §3.6.3). Pruning compares `pathPrefix` + the mirrored path
    /// with the filter path, and each path is returned with the prefix
    /// when `prepend_path_prefix` is set.
    #[must_use]
    pub(crate) fn with_path_prefix(mut self, path_prefix: &str, prepend_path_prefix: bool) -> Self {
        path_prefix.clone_into(&mut self.path_prefix);
        self.prepend_path_prefix = prepend_path_prefix;
        self
    }
}

/// `filterPath`: the filter's path under `ALL_CHILDREN`, `""` for the root
/// and for every other restriction.
fn filter_path(filter: &Filter) -> String {
    if filter.path_restriction == PathRestriction::AllChildren && filter.path != "/" {
        // Pruning compares paths; a lone surrogate reads as U+FFFD here.
        filter.path.lossy().to_owned()
    } else {
        String::new()
    }
}

impl<'a> PathIterable<'a> for MirrorQuery<'a> {
    fn iterator(&self) -> Result<Box<dyn IndexPaths + 'a>, QueryError> {
        let mut iterator = PathIterator {
            frames: Vec::new(),
            on_path: HashMap::new(),
            cyclic: false,
            retained: 0,
            filter_path: self.filter_path.clone(),
            path_prefix: self.path_prefix.clone(),
            prepend_path_prefix: self.prepend_path_prefix,
            path_contains_value: false,
            parent_path: String::new(),
            current_path: Some("/".to_owned()),
            known_paths: HashSet::new(),
            read_count: 0,
            intermediate_node_read_count: 0,
            init: false,
            closed: false,
            settings: self.settings,
        };
        match &self.values {
            None => {
                iterator.path_contains_value = true;
                match &self.index {
                    Some(index) => {
                        // The storage node is not entered (its `match` is
                        // never read), so it starts no lap.
                        let entries = index
                            .child_node_entries()
                            .map_err(|error| unreadable(&error))?;
                        iterator.enqueue(entries, None);
                    }
                    None => iterator.enqueue(Vec::new(), None),
                }
            }
            Some(values) => {
                for value in values {
                    let Some(index) = &self.index else { break };
                    if let Some(key) = index
                        .child_node(value)
                        .map_err(|error| unreadable(&error))?
                    {
                        iterator.enqueue(vec![(String::new(), key)], None);
                    }
                }
            }
        }
        Ok(Box::new(iterator))
    }
}

/// One iterator of `nodeIterators`, with the record of the node whose
/// children it iterates (`None` for a key's one-element iterator).
struct Frame<'a> {
    entries: std::vec::IntoIter<(String, NodeState<'a>)>,
    record: Option<RecordIdentifier>,
}

/// The entry of a node record on the walk's current path.
#[derive(Clone, Copy)]
struct Lap {
    /// `readCount` when the node was entered, before its own `match`.
    read_count: i32,
    /// Whether pruning can cut nothing below it: there is no filter path,
    /// or its mirrored path is the filter path or below it.
    settled: bool,
}

/// `ContentMirrorStoreStrategy.PathIterator` (QI §2.3.2).
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors `PathIterator`'s fields one to one"
)]
pub(crate) struct PathIterator<'a> {
    frames: Vec<Frame<'a>>,
    /// The entries of each node record on the current path (a record met
    /// again below itself has several).
    on_path: HashMap<RecordIdentifier, Vec<Lap>>,
    /// Whether the walk has re-entered a node record (a cycle).
    cyclic: bool,
    /// The path bytes kept by the cursor's distinct set and `knownPaths`
    /// ([`CYCLE_RETAINED_LIMIT`]).
    retained: u64,
    filter_path: String,
    path_prefix: String,
    prepend_path_prefix: bool,
    path_contains_value: bool,
    parent_path: String,
    current_path: Option<String>,
    known_paths: HashSet<String>,
    read_count: i32,
    intermediate_node_read_count: i32,
    init: bool,
    closed: bool,
    settings: &'a Settings,
}

impl<'a> PathIterator<'a> {
    /// `enqueue(it)`: `nodeIterators.addLast(it)`.
    fn enqueue(&mut self, entries: Vec<(String, NodeState<'a>)>, record: Option<RecordIdentifier>) {
        self.frames.push(Frame {
            entries: entries.into_iter(),
            record,
        });
    }

    /// The `match` nodes reached so far (`readCount`).
    pub(crate) fn read_count(&self) -> i32 {
        self.read_count
    }

    /// The nodes passed without `match` (`intermediateNodeReadCount`).
    pub(crate) fn intermediate_node_read_count(&self) -> i32 {
        self.intermediate_node_read_count
    }

    /// `fetchNext()`: the next path, the key stripped and repeats skipped
    /// when the path contains the value.
    fn fetch_next(&mut self) -> Result<(), QueryError> {
        loop {
            self.fetch_next_possibly_duplicate()?;
            if self.closed {
                return Ok(());
            }
            if self.path_contains_value {
                let current = self.current_path.take().unwrap_or_default();
                let value = first_element(&current)
                    .map_err(QueryError::while_iterating)?
                    .to_owned();
                let relative = relativize(&value, &current).map_err(QueryError::while_iterating)?;
                self.current_path = Some(relative.clone());
                let length = relative.len() as u64;
                if !self.known_paths.insert(relative) {
                    continue;
                }
                self.retain(length)?;
            }
            return Ok(());
        }
    }

    /// `fetchNextPossiblyDuplicate()`.
    fn fetch_next_possibly_duplicate(&mut self) -> Result<(), QueryError> {
        while let Some(frame) = self.frames.last_mut() {
            let Some((name, node)) = frame.entries.next() else {
                let frame = self.frames.pop().expect("the last frame");
                if let Some(record) = frame.record
                    && let Some(laps) = self.on_path.get_mut(&record)
                {
                    laps.pop();
                }
                self.parent_path = parent_path(&self.parent_path).to_owned();
                continue;
            };
            // `NodeStateUtils.isHidden`.
            if name.starts_with(':') {
                continue;
            }
            let current = concat(&self.parent_path, &name).map_err(QueryError::while_iterating)?;
            self.current_path = Some(current.clone());
            if !self.filter_path.is_empty() && self.pruned(&current)? {
                continue;
            }
            let record = node.record_identifier();
            self.enter(record, &current)?;
            let entries = node
                .child_node_entries()
                .map_err(|error| unreadable(&error))?;
            self.enqueue(entries, Some(record));
            self.parent_path = current;
            let matched = node.property("match").map_err(|error| unreadable(&error))?;
            if strict_boolean(matched.as_ref()) {
                self.read_count = self.read_count.wrapping_add(1);
                if self.read_count % TRAVERSING_WARN == 0 {
                    check_read_limit(i64::from(self.read_count), self.settings)?;
                }
                return Ok(());
            }
            self.intermediate_node_read_count = self.intermediate_node_read_count.wrapping_add(1);
        }
        self.current_path = None;
        self.closed = true;
        Ok(())
    }

    /// Puts the node record entered at `current` on the path. Met again
    /// below an entry from which pruning could cut nothing and since which
    /// no read was counted, the lap between the two repeats forever
    /// without a read or a row: Oak walks on until its heap is exhausted
    /// (module docs).
    fn enter(&mut self, record: RecordIdentifier, current: &str) -> Result<(), QueryError> {
        let settled = self.settled(current)?;
        let read_count = self.read_count;
        let laps = self.on_path.entry(record).or_default();
        if let Some(previous) = laps.last() {
            if previous.settled && previous.read_count == read_count {
                return Err(QueryError::refused(
                    HEAP_RULE,
                    format!(
                        "node record {record} lies in its own subtree below an index node and a \
                         lap of the cycle reaches no match: the image walks it lap after lap, its \
                         path and stack growing, without end"
                    ),
                )
                .while_iterating());
            }
            self.cyclic = true;
        }
        laps.push(Lap {
            read_count,
            settled,
        });
        Ok(())
    }

    /// Counts `length` more path bytes kept for a returned path, and
    /// refuses a cyclic walk past [`CYCLE_RETAINED_LIMIT`].
    fn retain(&mut self, length: u64) -> Result<(), QueryError> {
        self.retained = self.retained.saturating_add(length);
        if self.cyclic && self.retained > CYCLE_RETAINED_LIMIT {
            return Err(QueryError::refused(
                HEAP_RULE,
                format!(
                    "an index node's records form a cycle whose paths grow with every lap: the \
                     image keeps each returned path until its heap is exhausted (froe stops past \
                     {CYCLE_RETAINED_LIMIT} bytes)"
                ),
            )
            .while_iterating());
        }
        Ok(())
    }

    /// Whether pruning can cut nothing at or below `current`: no filter
    /// path, or the mirrored path is the filter path or below it.
    fn settled(&self, current: &str) -> Result<bool, QueryError> {
        if self.filter_path.is_empty() {
            return Ok(true);
        }
        let path = self.mirrored(current)?;
        Ok(path == self.filter_path || is_ancestor(&self.filter_path, &path))
    }

    /// The content path the mirror node at `current` addresses, as the
    /// pruning test spells it.
    fn mirrored(&self, current: &str) -> Result<String, QueryError> {
        let mut path = current.to_owned();
        if self.path_contains_value {
            let value = first_element(&path)
                .map_err(QueryError::while_iterating)?
                .to_owned();
            path = relativize(&value, &path).map_err(QueryError::while_iterating)?;
        }
        let prefix = if self.path_prefix.is_empty() {
            "/"
        } else {
            &self.path_prefix
        };
        concat(prefix, &path).map_err(QueryError::while_iterating)
    }

    /// The `ALL_CHILDREN` pruning test: whether the mirror node at
    /// `current` addresses content that is neither the filter path, nor an
    /// ancestor of it, nor below it.
    fn pruned(&self, current: &str) -> Result<bool, QueryError> {
        let path = self.mirrored(current)?;
        Ok(!path.is_empty()
            && path != self.filter_path
            && !is_ancestor(&path, &self.filter_path)
            && !is_ancestor(&self.filter_path, &path))
    }
}

impl IndexPaths for PathIterator<'_> {
    fn has_next(&mut self) -> Result<bool, QueryError> {
        if !self.closed && !self.init {
            self.fetch_next()?;
            self.init = true;
        }
        Ok(!self.closed)
    }

    fn next(&mut self) -> Result<String, QueryError> {
        if self.closed {
            return Err(
                QueryError::new(super::ILLEGAL_STATE_EXCEPTION, "This iterator is closed")
                    .while_iterating(),
            );
        }
        if !self.init {
            self.fetch_next()?;
            self.init = true;
        }
        let current = self.current_path.clone().unwrap_or_default();
        let result = if self.prepend_path_prefix {
            concat(&self.path_prefix, &current).map_err(QueryError::while_iterating)?
        } else {
            current
        };
        // `PathCursor` keeps every path it is given.
        self.retain(result.len() as u64)?;
        self.fetch_next()?;
        Ok(result)
    }
}

/// `ContentMirrorStoreStrategy.count(filter, root, indexMeta,
/// indexStorageNodeName, values, max)` (QI §2.3.3): the estimated entry
/// count, in Java's `long`, `int` and `double` arithmetic. `root` is the
/// repository root the counter index is read from; `filter` is `None` for
/// the four-argument `count`, which never scales by the path.
#[allow(
    clippy::cast_precision_loss,
    reason = "Java's long-to-double widening rounds the same way"
)]
pub(crate) fn count(
    filter: Option<&Filter>,
    root: &NodeState<'_>,
    index_meta: &NodeState<'_>,
    storage_name: &str,
    values: Option<&[String]>,
    max: i32,
) -> Result<i64, QueryError> {
    let index = index_meta
        .child_node(storage_name)
        .map_err(|error| unreadable(&error))?;
    let entry_count = index_meta
        .property(ENTRY_COUNT_PROPERTY_NAME)
        .map_err(|error| unreadable(&error))?;
    let mut count;
    if let Some(values) = values {
        let size = values.len() as i32;
        if size == 0 {
            return Ok(0);
        }
        count = -1;
        if let Some(entry_count) = entry_count {
            count = long_value(index_meta, &entry_count)?;
            if count >= 0 {
                let mut key_count = count / ENTRIES_PER_KEY;
                if let Some(stored) = index_meta
                    .property(KEY_COUNT_PROPERTY_NAME)
                    .map_err(|error| unreadable(&error))?
                {
                    key_count = long_value(index_meta, &stored)?;
                }
                let key_count = key_count.max(1);
                count = ((count as f64 / key_count as f64) as i64).wrapping_add(i64::from(size));
            }
        } else if count_sync(index.as_ref())? != -1 {
            count = approximate_key_counts(index.as_ref(), values)?.unwrap_or(count);
        }
        if count < 0 {
            count = visited_key_counts(index.as_ref(), values, max)?;
        }
    } else {
        count = match entry_count {
            Some(entry_count) => long_value(index_meta, &entry_count)?,
            None => count_sync(index.as_ref())?,
        };
        if count < 0 {
            let mut visitor = CountingNodeVisitor::new(max);
            visitor.visit(index.as_ref())?;
            count = i64::from(visitor.estimated_count()?);
            if count >= i64::from(max) {
                count = count.wrapping_mul(10);
            }
        }
    }
    match filter {
        Some(filter) if filter.path_restriction == PathRestriction::AllChildren => {
            scale_by_path(root, &filter.path, count)
        }
        _ => Ok(count),
    }
}

/// The approximate counts of the keys that exist, summed in set order; a
/// key without one adds `10000` once something was added. `None` unless
/// the sum is positive.
fn approximate_key_counts(
    index: Option<&NodeState<'_>>,
    values: &[String],
) -> Result<Option<i64>, QueryError> {
    let Some(index) = index else {
        return Ok(None);
    };
    let mut approximate_max = 0i64;
    for value in values {
        let Some(key) = index
            .child_node(value)
            .map_err(|error| unreadable(&error))?
        else {
            continue;
        };
        let approximate = count_sync(Some(&key))?;
        if approximate != -1 {
            approximate_max = approximate_max.wrapping_add(approximate);
        } else if approximate_max > 0 {
            approximate_max = approximate_max.wrapping_add(ENTRIES_PER_KEY);
        }
    }
    Ok((approximate_max > 0).then_some(approximate_max))
}

/// The visitor counts of the keys, in set order, extrapolated once more
/// than three were read and the count passed `max(10, max / size)`.
fn visited_key_counts(
    index: Option<&NodeState<'_>>,
    values: &[String],
    max: i32,
) -> Result<i64, QueryError> {
    let size = values.len() as i32;
    let max = 10.max(max / size);
    let mut count = 0i64;
    for (i, value) in values.iter().enumerate() {
        let i = i as i32;
        if count > i64::from(max) && i > 3 {
            return Ok(count.wrapping_mul(i64::from(size)) / i64::from(i));
        }
        let key = match index {
            Some(index) => index
                .child_node(value)
                .map_err(|error| unreadable(&error))?,
            None => None,
        };
        if let Some(key) = key {
            let mut visitor = CountingNodeVisitor::new(max);
            visitor.visit(Some(&key))?;
            count = count.wrapping_add(i64::from(visitor.estimated_count()?));
        }
    }
    Ok(count)
}

/// The `ALL_CHILDREN` scaling by the counter index's estimates of `/` and
/// of the filter path, skipped when either is unknown (`-1`).
#[allow(
    clippy::cast_precision_loss,
    reason = "Java's long-to-double widening rounds the same way"
)]
fn scale_by_path(
    root: &NodeState<'_>,
    filter_root_path: &crate::query::model::values::JavaText,
    count: i64,
) -> Result<i64, QueryError> {
    let total = estimated_node_count(root, "/")?;
    if total == -1 {
        return Ok(count);
    }
    // A path holding an unpaired surrogate names no node: `0`.
    let filter_path_count = match filter_root_path.as_str() {
        Some(path) => estimated_node_count(root, path)?,
        None => 0,
    };
    if filter_path_count == -1 {
        return Ok(count);
    }
    let scaled_down = (count as f64 / total as f64 * filter_path_count as f64) as i64;
    let most_from_subtree = (filter_path_count as f64 * 0.8) as i64;
    Ok(count.min(most_from_subtree).max(scaled_down))
}

#[cfg(test)]
mod tests;
