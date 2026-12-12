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
//! `getBoolean`) and its refusal of a node-record cycle.

use std::collections::HashSet;

use crate::content::NodeState;
use crate::index::strict_boolean;
use crate::query::QueryError;
use crate::query::model::filter::{Filter, PathRestriction};
use crate::query::model::settings::Settings;
use crate::segment::record::RecordIdentifier;

use super::counting::{CountingNodeVisitor, count_sync, cycle, estimated_node_count, long_value};
use super::{
    ENTRY_COUNT_PROPERTY_NAME, IndexPaths, KEY_COUNT_PROPERTY_NAME, PathIterable, check_read_limit,
    concat, first_element, is_ancestor, parent_path, relativize, unreadable,
};

/// `ContentMirrorStoreStrategy.TRAVERSING_WARN` (`oak.traversing.warn`,
/// unset in the image): the read limit is checked at every multiple.
pub(crate) const TRAVERSING_WARN: i32 = 10_000;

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
            on_path: HashSet::new(),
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
                        let record = index.record_identifier();
                        iterator.on_path.insert(record);
                        let entries = index
                            .child_node_entries()
                            .map_err(|error| unreadable(&error))?;
                        iterator.enqueue(entries, Some(record));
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

/// `ContentMirrorStoreStrategy.PathIterator` (QI §2.3.2).
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors `PathIterator`'s fields one to one"
)]
pub(crate) struct PathIterator<'a> {
    frames: Vec<Frame<'a>>,
    on_path: HashSet<RecordIdentifier>,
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
                if !self.known_paths.insert(relative) {
                    continue;
                }
            }
            return Ok(());
        }
    }

    /// `fetchNextPossiblyDuplicate()`.
    fn fetch_next_possibly_duplicate(&mut self) -> Result<(), QueryError> {
        while let Some(frame) = self.frames.last_mut() {
            let Some((name, node)) = frame.entries.next() else {
                let frame = self.frames.pop().expect("the last frame");
                if let Some(record) = frame.record {
                    self.on_path.remove(&record);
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
            if !self.on_path.insert(record) {
                return Err(cycle(record));
            }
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

    /// The `ALL_CHILDREN` pruning test: whether the mirror node at
    /// `current` addresses content that is neither the filter path, nor an
    /// ancestor of it, nor below it.
    fn pruned(&self, current: &str) -> Result<bool, QueryError> {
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
        let path = concat(prefix, &path).map_err(QueryError::while_iterating)?;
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
mod tests {
    use super::{MirrorQuery, count};
    use crate::content::NodeState;
    use crate::content::property::PropertyType;
    use crate::query::QueryError;
    use crate::query::indexes::property::test_support::{
        at, depth_first, filter, hash_set_order, mirror_key, with_cyclic_index, with_root,
    };
    use crate::query::indexes::property::{ChainedPaths, PathCursor, PathIterable};
    use crate::query::model::filter::{Filter, PathRestriction};
    use crate::query::model::index_api::Cursor;
    use crate::query::model::settings::Settings;
    use crate::writer::content_edit::fixture::Node;

    /// The 30 `foo = 'x'` paths of QI §8.1 #1: varying depths and sibling
    /// names, `a` indexed above its own indexed descendants, and the
    /// multi-valued `m` of #3.
    const X_PATHS: [&str; 30] = [
        "content/t1/a",
        "content/t1/a/b",
        "content/t1/a/b/c",
        "content/t1/a/zz",
        "content/t1/m",
        "content/t1/n1",
        "content/t1/n2",
        "content/t1/n3",
        "content/t1/n4",
        "content/t1/n5",
        "content/t1/n6",
        "content/t1/n7",
        "content/t1/n8",
        "content/t1/n9",
        "content/t1/q/r",
        "content/t1/q/s",
        "content/t1/q/t",
        "content/t1/q/u/v",
        "content/t1/q/u/w",
        "content/t1/alpha",
        "content/t1/beta",
        "content/t1/gamma",
        "content/t1/delta",
        "content/t1/epsilon",
        "content/t1/zeta",
        "content/t1/eta",
        "content/t1/theta",
        "content/t1/iota",
        "content/t1/kappa",
        "content/t1/lambda",
    ];

    /// The five `foo = 'y'` paths, `m` among them.
    const Y_PATHS: [&str; 5] = [
        "content/t1/y1",
        "content/t1/m",
        "content/t1/y2/y3",
        "content/t1/a/y4",
        "content/t1/y5",
    ];

    /// `/oak:index/foo` with `:index` holding `keys`.
    fn store(keys: Vec<(&str, Node)>) -> Node {
        let mut index = Node::default();
        for (key, node) in keys {
            index = index.child(key, node);
        }
        let definition = Node::typed("oak:QueryIndexDefinition")
            .string("type", "property")
            .names("propertyNames", &["foo"])
            .child(":index", index);
        Node::default().child(
            "oak:index",
            Node::typed("nt:unstructured").child("foo", definition),
        )
    }

    fn x_and_y() -> Node {
        store(vec![
            ("x", mirror_key(&X_PATHS)),
            ("y", mirror_key(&Y_PATHS)),
        ])
    }

    fn definition<'p>(root: &NodeState<'p>) -> NodeState<'p> {
        at(root, "oak:index/foo")
    }

    /// The rows `PropertyIndexPlan.execute` would give for `values` over
    /// the mirror strategy alone: the strategy's iterable in a chain, in a
    /// distinct `PathCursor`.
    fn rows(
        root: &NodeState<'_>,
        filter: &Filter,
        values: Option<&[&str]>,
        settings: &Settings,
    ) -> Result<Vec<String>, QueryError> {
        let values = values.map(|values| values.iter().map(|value| (*value).to_owned()).collect());
        let query = MirrorQuery::new(filter, &definition(root), ":index", values, settings)?;
        let chain = ChainedPaths::new(vec![Box::new(query)]);
        let mut cursor = PathCursor::new(Box::new(chain), settings);
        let mut rows = Vec::new();
        while let Some(row) = cursor.next_row()? {
            rows.push(row.path);
        }
        Ok(rows)
    }

    fn no_restriction() -> Filter {
        filter(PathRestriction::NoRestriction, "/")
    }

    fn key_order(root: &NodeState<'_>, key: &str) -> Vec<String> {
        let mut expected = Vec::new();
        depth_first(
            &at(&definition(root), &format!(":index/{key}")),
            "",
            &mut expected,
        );
        expected
    }

    /// QI §8.1 #1: one key, depth-first in raw child order.
    #[test]
    fn equality_walks_one_key_depth_first_in_stored_order() {
        with_root(&x_and_y(), |root| {
            let rows =
                rows(root, &no_restriction(), Some(&["x"][..]), &Settings::IMAGE).expect("rows");
            assert_eq!(rows, key_order(root, "x"));
            assert_eq!(rows.len(), 30);
            let mut sorted = rows.clone();
            sorted.sort();
            assert_ne!(rows, sorted, "the map record's order is not sorted");
            let position = |path: &str| rows.iter().position(|row| row == path).expect("a row");
            assert!(position("/content/t1/a") < position("/content/t1/a/b"));
            assert!(position("/content/t1/a/b") < position("/content/t1/a/b/c"));
        });
    }

    /// QI §8.1 #2 and #3: keys in reverse `HashSet` order, whichever order
    /// the `IN` list was written in, and a path under both keys once, at
    /// its first (`y`) position.
    #[test]
    fn in_visits_keys_in_reverse_hash_set_order_and_returns_a_path_once() {
        let written = hash_set_order(&["x", "y"]);
        assert_eq!(written, hash_set_order(&["y", "x"]));
        assert_eq!(written, ["x", "y"], "the plan prints 'x', 'y'");
        with_root(&x_and_y(), |root| {
            let values: Vec<&str> = written.iter().map(String::as_str).collect();
            let rows = rows(
                root,
                &no_restriction(),
                Some(values.as_slice()),
                &Settings::IMAGE,
            )
            .expect("rows");
            let y_rows = key_order(root, "y");
            let x_rows: Vec<String> = key_order(root, "x")
                .into_iter()
                .filter(|path| !y_rows.contains(path))
                .collect();
            assert_eq!(rows, [y_rows.clone(), x_rows].concat());
            assert_eq!(rows.len(), 34);
            assert_eq!(rows.iter().filter(|row| *row == "/content/t1/m").count(), 1);
            let m = rows
                .iter()
                .position(|row| row == "/content/t1/m")
                .expect("m");
            assert!(m < y_rows.len(), "m is at its y-key position");
        });
    }

    /// QI §8.1 #4 and §2.3.2 consequence 3: `= ''` reaches the hidden `:`
    /// key; every-value walks skip it, strip the key, and drop repeats.
    #[test]
    fn the_empty_value_is_found_by_equality_only() {
        let root = store(vec![
            ("x", mirror_key(&["content/a", "content/both"])),
            (":", mirror_key(&["content/e"])),
            ("y", mirror_key(&["content/both", "content/b"])),
        ]);
        with_root(&root, |root| {
            let equal =
                rows(root, &no_restriction(), Some(&[":"][..]), &Settings::IMAGE).expect("rows");
            assert_eq!(equal, ["/content/e"]);
            let every = rows(root, &no_restriction(), None, &Settings::IMAGE).expect("rows");
            assert!(!every.contains(&"/content/e".to_owned()));
            let mut expected = Vec::new();
            for (key, _) in definition(root)
                .child_node(":index")
                .expect("readable")
                .expect("present")
                .child_node_entries()
                .expect("readable")
            {
                if key.starts_with(':') {
                    continue;
                }
                for path in key_order(root, &key) {
                    if !expected.contains(&path) {
                        expected.push(path);
                    }
                }
            }
            assert_eq!(every, expected);
            assert_eq!(every.len(), 3);
        });
    }

    /// QI §2.3.2 consequences 4 and 5: `ALL_CHILDREN` keeps the filter
    /// path, its ancestors and its descendants; a hit on the key node is
    /// the root.
    #[test]
    fn all_children_prunes_other_branches_and_the_key_node_is_the_root() {
        let key = mirror_key(&[
            "",
            "content",
            "content/t1",
            "content/t1/a/b",
            "content/t2/c",
            "other",
        ]);
        with_root(&store(vec![("x", key)]), |root| {
            let under = filter(PathRestriction::AllChildren, "/content/t1");
            let pruned = rows(root, &under, Some(&["x"][..]), &Settings::IMAGE).expect("rows");
            let mut kept = pruned.clone();
            kept.sort();
            assert_eq!(kept, ["/", "/content", "/content/t1", "/content/t1/a/b"]);
            let every = rows(root, &under, None, &Settings::IMAGE).expect("rows");
            assert_eq!(every, pruned);
            for restriction in [PathRestriction::Exact, PathRestriction::DirectChildren] {
                let unpruned = filter(restriction, "/content/t1");
                let all = rows(root, &unpruned, Some(&["x"][..]), &Settings::IMAGE).expect("rows");
                assert_eq!(all.len(), 6);
            }
        });
    }

    /// QI §2.3.2 consequence 6: the check at every 10000th hit throws once
    /// the count passes `limitReads`. The iterator fetches one path ahead,
    /// so the `next()` that would return the hit before the failing one
    /// throws instead.
    #[test]
    fn the_read_limit_fires_after_the_same_rows() {
        let paths: Vec<String> = (0..10_001).map(|index| format!("n{index}")).collect();
        let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
        let settings = Settings {
            limit_reads: 9_999,
            ..Settings::IMAGE
        };
        with_root(&store(vec![("x", mirror_key(&paths))]), |root| {
            let query = MirrorQuery::new(
                &no_restriction(),
                &definition(root),
                ":index",
                Some(vec!["x".to_owned()]),
                &settings,
            )
            .expect("query");
            let mut iterator = query.iterator().expect("iterator");
            let mut delivered = 0;
            let error = loop {
                match iterator.has_next().and_then(|more| {
                    assert!(more, "the limit is reached first");
                    iterator.next()
                }) {
                    Ok(_) => delivered += 1,
                    Err(error) => break error,
                }
            };
            assert_eq!(delivered, 9_998);
            assert_eq!(
                error.java_class,
                "org.apache.jackrabbit.oak.query.RuntimeNodeTraversalException"
            );
            assert_eq!(
                error.message,
                "The query read or traversed more than 9999 nodes. To avoid affecting other \
                 tasks, processing was stopped."
            );
            assert_eq!(error.phase, crate::query::ErrorPhase::WhileIterating);
        });
    }

    #[test]
    fn a_path_prefix_is_prepended_and_pruned_against() {
        with_root(&store(vec![("x", mirror_key(&["a", "b/c"]))]), |root| {
            let under = filter(PathRestriction::AllChildren, "/p/b");
            let query = MirrorQuery::new(
                &under,
                &definition(root),
                ":index",
                Some(vec!["x".to_owned()]),
                &Settings::IMAGE,
            )
            .expect("query")
            .with_path_prefix("/p", true);
            let mut iterator = query.iterator().expect("iterator");
            let mut paths = Vec::new();
            while iterator.has_next().expect("has next") {
                paths.push(iterator.next().expect("next"));
            }
            assert_eq!(paths, ["/p/b/c"]);
        });
    }

    fn long(node: Node, name: &str, value: i64) -> Node {
        node.prop(name, PropertyType::Long, &value.to_string())
    }

    fn count_of(root: &NodeState<'_>, filter: Option<&Filter>, values: Option<&[&str]>) -> i64 {
        let values: Option<Vec<String>> =
            values.map(|values| values.iter().map(|value| (*value).to_owned()).collect());
        count(
            filter,
            root,
            &definition(root),
            ":index",
            values.as_deref(),
            100,
        )
        .expect("a count")
    }

    /// QI §8.1 #12: `entryCount` and `keyCount` on the definition.
    #[test]
    fn entry_and_key_counts_decide_the_count() {
        let mut root = x_and_y();
        let foo = &mut root.children[0].1.children[0].1;
        *foo = long(
            long(std::mem::take(foo), "entryCount", 1_000_000),
            "keyCount",
            100,
        );
        with_root(&root, |root| {
            assert_eq!(count_of(root, None, Some(&["x"][..])), 10_001);
            assert_eq!(count_of(root, None, Some(&["x", "y"][..])), 10_002);
            assert_eq!(count_of(root, None, None), 1_000_000);
            assert_eq!(count_of(root, None, Some(&[][..])), 0);
        });
    }

    /// QI §8.1 #1 and #11: no counters, so the visitor counts; at the
    /// maximum the estimate scales by `Math.pow(1.1, averageDepth)`.
    #[test]
    fn the_visitor_counts_keys_without_counters() {
        with_root(&x_and_y(), |root| {
            assert_eq!(count_of(root, None, Some(&["x"][..])), 30);
            assert_eq!(count_of(root, None, Some(&["x", "y"][..])), 35);
            assert_eq!(count_of(root, None, Some(&["absent"][..])), 0);
            // From `:index`, every `match` node of both keys: 30 + 5.
            assert_eq!(count_of(root, None, None), 35);
        });
        let paths: Vec<String> = (0..150)
            .map(|index| format!("content/t1/n{index}/leaf"))
            .collect();
        let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
        with_root(&store(vec![("x", mirror_key(&paths))]), |root| {
            // 100 found at depth 4 below the key: 100 * 1.1^4 = 146.41.
            assert_eq!(count_of(root, None, Some(&["x"][..])), 146);
            // From `:index` they are at depth 5: 100 * 1.1^5 = 161.05, then
            // ten times that for "is not null".
            assert_eq!(count_of(root, None, None), 1_610);
        });
    }

    /// QI §2.3.3 step 3: the approximate counts, where a key without one
    /// adds 10000 only after a key with one.
    #[test]
    fn approximate_counts_are_summed_in_set_order() {
        let index_counter = |node: Node| long(node, ":count_1", 1_000);
        let mut root = store(vec![
            ("x", mirror_key(&["content/a"])),
            ("y", long(mirror_key(&["content/b"]), ":count_7", 50)),
        ]);
        let index = &mut root.children[0].1.children[0].1.children[0].1;
        *index = index_counter(std::mem::take(index));
        with_root(&root, |root| {
            assert_eq!(count_of(root, None, Some(&["x", "y"][..])), 50);
            assert_eq!(count_of(root, None, Some(&["y", "x"][..])), 10_050);
            assert_eq!(count_of(root, None, None), 1_000);
        });
    }

    /// QI §2.3.3 path scaling and §8.1 #6: by the counter's estimates.
    #[test]
    fn all_children_scales_the_count_by_the_counter_index() {
        let mut root = x_and_y();
        let foo = &mut root.children[0].1.children[0].1;
        *foo = long(std::mem::take(foo), "entryCount", 1_000_000);
        let counter_data = long(
            Node::default().child(
                "content",
                Node::default().child("t1", long(Node::default(), ":cnt", 1_000)),
            ),
            ":cnt",
            10_000,
        );
        let counter = Node::typed("oak:QueryIndexDefinition")
            .string("type", "counter")
            .child(":index", counter_data);
        root.children[0].1 = std::mem::take(&mut root.children[0].1).child("counter", counter);
        root = root.child("content", Node::default().child("t1", Node::default()));
        with_root(&root, |root| {
            let under = filter(PathRestriction::AllChildren, "/content/t1");
            // 10001 entries; the subtree holds 1100 of 10100 nodes:
            // min(10001, 880) = 880, max(880, 1089) = 1089.
            assert_eq!(count_of(root, Some(&under), Some(&["x"][..])), 1_089);
            let nowhere = filter(PathRestriction::AllChildren, "/nowhere");
            assert_eq!(count_of(root, Some(&nowhere), Some(&["x"][..])), 0);
            let exact = filter(PathRestriction::Exact, "/content/t1");
            assert_eq!(count_of(root, Some(&exact), Some(&["x"][..])), 10_001);
        });
    }

    #[test]
    fn a_missing_storage_node_has_no_paths() {
        with_root(&store(vec![]), |root| {
            let empty = definition(root);
            assert!(empty.child_node(":index").expect("readable").is_some());
        });
        let root = Node::default().child(
            "oak:index",
            Node::default().child("foo", Node::typed("oak:QueryIndexDefinition")),
        );
        with_root(&root, |root| {
            let query = MirrorQuery::new(
                &no_restriction(),
                &definition(root),
                ":index",
                None,
                &Settings::IMAGE,
            )
            .expect("query");
            assert!(
                !query
                    .iterator()
                    .expect("iterator")
                    .has_next()
                    .expect("has next")
            );
            assert_eq!(count_of(root, None, None), 0);
        });
    }

    /// A node record that is its own child: Oak's iterator walks it
    /// forever; froe refuses at the record that closes the cycle.
    #[test]
    fn a_node_record_cycle_is_refused() {
        with_cyclic_index(|meta| {
            let query = MirrorQuery::new(&no_restriction(), meta, ":index", None, &Settings::IMAGE)
                .expect("query");
            let mut iterator = query.iterator().expect("iterator");
            let mut delivered = 0;
            let error = loop {
                assert!(delivered < 50, "no refusal after {delivered} paths");
                match iterator.has_next().and_then(|more| {
                    assert!(more, "the cycle never ends");
                    iterator.next()
                }) {
                    Ok(_) => delivered += 1,
                    Err(error) => break error,
                }
            };
            assert_eq!(error.refusal, Some("R-query-store-unreadable"), "{error}");
            assert!(error.message.lossy().contains("form a cycle"), "{error}");
        });
    }
}
