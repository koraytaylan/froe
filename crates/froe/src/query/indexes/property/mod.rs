//! `PropertyIndex`: which definition answers a filter, its plan and plan
//! text, its cost from the mirror and unique strategies' counts, and the
//! exact walk of the index entries.
//!
//! QI §2.2–§2.4 and QE §6.2 specify it. Task 1335
//! `walk-property-index-entries` of plan 0013 filled the strategies' query
//! side (QI §2.3–§2.4), and task 1336 `plan-the-property-index` fills the
//! plan (QI §2.2).
//!
//! * [`mirror`] — `ContentMirrorStoreStrategy.query`, its `PathIterator`,
//!   and its `count`;
//! * [`unique`] — `UniqueEntryStoreStrategy.query` and `count`;
//! * [`counting`] — `CountingNodeVisitor`, `ApproximateCounter.getCountSync`
//!   and the `getValue(Type.LONG)` reads the counts make;
//! * `plan` — `PropertyIndex` and `PropertyIndexPlan` (task 1336);
//! * [`stored`] — `SegmentPropertyState.getValue(STRING|STRINGS)` of a
//!   definition's stored properties, binaries included.
//!
//! This module holds what the strategies share with every caller that
//! runs them — the property index, the node-type and reference indexes
//! (task 1337) and Lucene's synchronous property indexes (task 1357): a
//! Java `Iterator<String>` of index paths ([`IndexPaths`]), the
//! `Iterable` that makes one ([`PathIterable`]), commons-collections'
//! lazy chain of them ([`ChainedPaths`]) and Oak's distinct `PathCursor`
//! ([`PathCursor`]), together with the `PathUtils` operations the walk
//! uses with their exceptions.

#![allow(
    dead_code,
    reason = "the strategies are run by tasks 1336, 1337 and 1357 of plan 0013"
)]

use std::collections::HashSet;

use crate::query::QueryError;
use crate::query::model::index_api::{Cursor, IndexRow};
use crate::query::model::settings::Settings;

pub(crate) mod counting;
pub(crate) mod mirror;
pub(crate) mod plan;
pub(crate) mod stored;
pub(crate) mod unique;

/// `IndexConstants.INDEX_CONTENT_NODE_NAME`: the storage child both
/// strategies of a `property` definition default to.
pub(crate) const INDEX_CONTENT_NODE_NAME: &str = ":index";

/// `IndexConstants.ENTRY_COUNT_PROPERTY_NAME`.
pub(crate) const ENTRY_COUNT_PROPERTY_NAME: &str = "entryCount";

/// `IndexConstants.KEY_COUNT_PROPERTY_NAME`.
pub(crate) const KEY_COUNT_PROPERTY_NAME: &str = "keyCount";

/// The refusal for a record froe cannot read, or a node-record cycle a
/// corrupt store closes below an index node (ARCHITECTURE invariant 5).
/// Oak has no answer to give for either: it fails on the unreadable
/// segment, and loops on the cycle.
pub(crate) const STORE_UNREADABLE_RULE: &str = "R-query-store-unreadable";

/// `java.lang.IllegalStateException`.
pub(crate) const ILLEGAL_STATE_EXCEPTION: &str = "java.lang.IllegalStateException";
/// `java.lang.IllegalArgumentException`.
pub(crate) const ILLEGAL_ARGUMENT_EXCEPTION: &str = "java.lang.IllegalArgumentException";
/// `java.lang.NullPointerException`.
pub(crate) const NULL_POINTER_EXCEPTION: &str = "java.lang.NullPointerException";
/// `java.lang.NumberFormatException`.
pub(crate) const NUMBER_FORMAT_EXCEPTION: &str = "java.lang.NumberFormatException";
/// `java.util.NoSuchElementException`.
pub(crate) const NO_SUCH_ELEMENT_EXCEPTION: &str = "java.util.NoSuchElementException";
/// `java.lang.UnsupportedOperationException`.
pub(crate) const UNSUPPORTED_OPERATION_EXCEPTION: &str = "java.lang.UnsupportedOperationException";
/// `java.lang.IndexOutOfBoundsException`.
pub(crate) const INDEX_OUT_OF_BOUNDS_EXCEPTION: &str = "java.lang.IndexOutOfBoundsException";
/// `org.apache.jackrabbit.oak.query.RuntimeNodeTraversalException`, an
/// `UnsupportedOperationException` (QL §13.1).
pub(crate) const RUNTIME_NODE_TRAVERSAL_EXCEPTION: &str =
    "org.apache.jackrabbit.oak.query.RuntimeNodeTraversalException";

/// `org.apache.jackrabbit.oak.segment.SegmentNotFoundException`, an
/// `IllegalRepositoryStateException` (a `RuntimeException`), which no
/// layer between the segment store and the JCR caller catches or wraps.
pub(crate) const SEGMENT_NOT_FOUND_EXCEPTION: &str =
    "org.apache.jackrabbit.oak.segment.SegmentNotFoundException";

/// A store read that failed, as the query reports it.
///
/// A record in a segment no archive holds is what Oak's own read throws:
/// `SegmentNotFoundException("Segment <uuid> not found")` (its constructor
/// in `oak-segment-tar` 1.90.0, read from the image's jar; the id is
/// `SegmentId.toString()`, the canonical UUID). Any other failure — a
/// malformed record, which no store Oak wrote holds — stays the
/// `R-query-store-unreadable` refusal. The phase is the caller's to set.
pub(crate) fn unreadable<E: std::fmt::Display + 'static>(error: &E) -> QueryError {
    match missing_segment(error) {
        Some(segment) => QueryError::new(
            SEGMENT_NOT_FOUND_EXCEPTION,
            format!("Segment {segment} not found"),
        ),
        None => QueryError::refused(STORE_UNREADABLE_RULE, error.to_string()),
    }
}

/// The segment a failed read missed: a [`crate::Error::SegmentNotFound`],
/// directly, in an [`IndexError::Record`](crate::index::IndexError), or
/// carried by an I/O error.
fn missing_segment(error: &dyn std::any::Any) -> Option<String> {
    use crate::index::IndexError;
    let store = |error: &crate::Error| match error {
        crate::Error::SegmentNotFound { segment_identifier } => {
            Some(segment_identifier.to_string())
        }
        _ => None,
    };
    if let Some(error) = error.downcast_ref::<crate::Error>() {
        return store(error);
    }
    if let Some(IndexError::Record(error)) = error.downcast_ref::<IndexError>() {
        return store(error);
    }
    let inner = error.downcast_ref::<std::io::Error>()?.get_ref()?;
    if let Some(error) = inner.downcast_ref::<crate::Error>() {
        return store(error);
    }
    match inner.downcast_ref::<IndexError>() {
        Some(IndexError::Record(error)) => store(error),
        _ => None,
    }
}

/// `FilterIterators.checkReadLimit(count, settings)` (QL §13.1): the
/// `RuntimeNodeTraversalException` past `limitReads`, raised while the
/// rows are iterated.
pub(crate) fn check_read_limit(count: i64, settings: &Settings) -> Result<(), QueryError> {
    let limit = settings.limit_reads;
    if count > i64::try_from(limit).unwrap_or(i64::MAX) {
        return Err(QueryError::new(
            RUNTIME_NODE_TRAVERSAL_EXCEPTION,
            format!(
                "The query read or traversed more than {limit} nodes. To avoid affecting other \
                 tasks, processing was stopped."
            ),
        )
        .while_iterating());
    }
    Ok(())
}

/// `FilterIterators.checkMemoryLimit(count, settings)` (QL §13.1): the
/// `UnsupportedOperationException` past `limitInMemory`.
pub(crate) fn check_memory_limit(count: i64, settings: &Settings) -> Result<(), QueryError> {
    let limit = settings.limit_in_memory;
    if count > i64::try_from(limit).unwrap_or(i64::MAX) {
        return Err(QueryError::new(
            UNSUPPORTED_OPERATION_EXCEPTION,
            format!(
                "The query read more than {limit} nodes in memory. To avoid running out of \
                 memory, processing was stopped."
            ),
        )
        .while_iterating());
    }
    Ok(())
}

/// A Java `Iterator<String>` of index paths, with its two calls and the
/// exceptions either may throw. `next` without a preceding `has_next`
/// that answered `true` is the caller's error, as in Java.
pub(crate) trait IndexPaths {
    /// `hasNext()`.
    fn has_next(&mut self) -> Result<bool, QueryError>;
    /// `next()`.
    fn next(&mut self) -> Result<String, QueryError>;
}

/// A Java `Iterable<String>` of index paths: what a strategy's `query`
/// returns. Nothing is read until [`PathIterable::iterator`] is called,
/// which is when Java calls `iterator()` — for a chain, only once the
/// iterables before it are exhausted.
pub(crate) trait PathIterable<'a> {
    /// `iterator()`.
    fn iterator(&self) -> Result<Box<dyn IndexPaths + 'a>, QueryError>;
}

/// An exhausted iterator: `Collections.emptyIterator()`.
pub(crate) struct NoPaths;

impl IndexPaths for NoPaths {
    fn has_next(&mut self) -> Result<bool, QueryError> {
        Ok(false)
    }

    fn next(&mut self) -> Result<String, QueryError> {
        Err(QueryError::new(NO_SUCH_ELEMENT_EXCEPTION, String::new()).while_iterating())
    }
}

/// A list's iterator: the paths an `ArrayList` holds, in order.
pub(crate) struct ListPaths {
    paths: std::vec::IntoIter<String>,
}

impl ListPaths {
    /// `list.iterator()`.
    pub(crate) fn new(paths: Vec<String>) -> Self {
        Self {
            paths: paths.into_iter(),
        }
    }
}

impl IndexPaths for ListPaths {
    fn has_next(&mut self) -> Result<bool, QueryError> {
        Ok(self.paths.len() > 0)
    }

    fn next(&mut self) -> Result<String, QueryError> {
        self.paths
            .next()
            .ok_or_else(|| QueryError::new(NO_SUCH_ELEMENT_EXCEPTION, String::new()))
            .map_err(QueryError::while_iterating)
    }
}

/// commons-collections4 `IterableUtils.chainedIterable(iterables…)`'s
/// iterator, a `LazyIteratorChain`: each iterable's `iterator()` is taken
/// only when the one before it answers `hasNext() == false`, so a
/// strategy's lookups (and their exceptions) happen as the rows are read.
pub(crate) struct ChainedPaths<'a> {
    iterables: Vec<Box<dyn PathIterable<'a> + 'a>>,
    taken: usize,
    current: Option<Box<dyn IndexPaths + 'a>>,
    exhausted: bool,
}

impl<'a> ChainedPaths<'a> {
    /// `chainedIterable(iterables).iterator()`: nothing is read yet.
    pub(crate) fn new(iterables: Vec<Box<dyn PathIterable<'a> + 'a>>) -> Self {
        Self {
            iterables,
            taken: 0,
            current: None,
            exhausted: false,
        }
    }

    /// `nextIterator(++callCounter)`: the next iterable's iterator, or
    /// `None` past the last.
    fn next_iterator(&mut self) -> Result<Option<Box<dyn IndexPaths + 'a>>, QueryError> {
        let Some(iterable) = self.iterables.get(self.taken) else {
            return Ok(None);
        };
        self.taken += 1;
        iterable.iterator().map(Some)
    }

    /// `updateCurrentIterator()`.
    fn update_current_iterator(&mut self) -> Result<&mut Box<dyn IndexPaths + 'a>, QueryError> {
        if self.current.is_none() {
            let first = self.next_iterator()?;
            if first.is_none() {
                self.exhausted = true;
            }
            self.current = Some(first.unwrap_or_else(|| Box::new(NoPaths)));
        }
        loop {
            let current = self.current.as_mut().expect("set above");
            if self.exhausted || current.has_next()? {
                break;
            }
            match self.next_iterator()? {
                Some(next) => self.current = Some(next),
                None => self.exhausted = true,
            }
        }
        Ok(self.current.as_mut().expect("set above"))
    }
}

impl IndexPaths for ChainedPaths<'_> {
    fn has_next(&mut self) -> Result<bool, QueryError> {
        self.update_current_iterator()?.has_next()
    }

    fn next(&mut self) -> Result<String, QueryError> {
        self.update_current_iterator()?.next()
    }
}

/// `Cursors.newPathCursor` / `newPathCursorDistinct` — both build a
/// **distinct** `PathCursor` (QI §2.2.4): a commons-collections
/// `FilterIterator` over the paths whose predicate checks the memory limit
/// against the paths seen so far and then keeps a path only on its first
/// occurrence; each row's path is made absolute (`/` prepended to a
/// relative one). The dedup compares the paths as the strategies return
/// them, before they are made absolute.
pub(crate) struct PathCursor<'a, 's> {
    paths: Box<dyn IndexPaths + 'a>,
    settings: &'s Settings,
    known: HashSet<String>,
    next_path: Option<String>,
    rows: u64,
}

impl<'a, 's> PathCursor<'a, 's> {
    /// `new PathCursor(paths, true, settings)`.
    pub(crate) fn new(paths: Box<dyn IndexPaths + 'a>, settings: &'s Settings) -> Self {
        Self {
            paths,
            settings,
            known: HashSet::new(),
            next_path: None,
            rows: 0,
        }
    }

    /// `FilterIterator.setNextObject()`: advance to the next path the
    /// predicate keeps.
    fn set_next_object(&mut self) -> Result<bool, QueryError> {
        while self.paths.has_next()? {
            let path = self.paths.next()?;
            check_memory_limit(self.known.len() as i64, self.settings)?;
            if self.known.insert(path.clone()) {
                self.next_path = Some(path);
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// `hasNext()`.
    pub(crate) fn has_next(&mut self) -> Result<bool, QueryError> {
        Ok(self.next_path.is_some() || self.set_next_object()?)
    }
}

impl Cursor for PathCursor<'_, '_> {
    fn next_row(&mut self) -> Result<Option<IndexRow>, QueryError> {
        if !self.has_next()? {
            return Ok(None);
        }
        let path = self.next_path.take().expect("has_next answered true");
        self.rows += 1;
        Ok(Some(IndexRow {
            path: if path.starts_with('/') {
                path
            } else {
                format!("/{path}")
            },
            columns: Vec::new(),
            is_virtual: false,
            failing_columns: Vec::new(),
        }))
    }

    /// The rows this cursor has returned.
    fn read_count(&self) -> u64 {
        self.rows
    }
}

/// `PathUtils.concat(parentPath, subPath)`, with its
/// `IllegalArgumentException` for an absolute `subPath`.
pub(crate) fn concat(parent_path: &str, sub_path: &str) -> Result<String, QueryError> {
    if parent_path.is_empty() {
        Ok(sub_path.to_owned())
    } else if sub_path.is_empty() {
        Ok(parent_path.to_owned())
    } else if sub_path.starts_with('/') {
        Err(QueryError::new(
            ILLEGAL_ARGUMENT_EXCEPTION,
            format!("Cannot append absolute path {sub_path}"),
        ))
    } else if parent_path == "/" {
        Ok(format!("/{sub_path}"))
    } else {
        Ok(format!("{parent_path}/{sub_path}"))
    }
}

/// `PathUtils.getParentPath(path)`: `""` and `/` are their own parents;
/// a relative path with no `/` has the parent `""`.
pub(crate) fn parent_path(path: &str) -> &str {
    if path.is_empty() || path == "/" {
        return path;
    }
    match path.rfind('/') {
        Some(0) => "/",
        Some(position) => &path[..position],
        None => "",
    }
}

/// `PathUtils.elements(path).iterator().next()`: the first element, or the
/// `NoSuchElementException` of a path with none.
pub(crate) fn first_element(path: &str) -> Result<&str, QueryError> {
    let rest = path.strip_prefix('/').unwrap_or(path);
    if rest.is_empty() {
        return Err(QueryError::new(NO_SUCH_ELEMENT_EXCEPTION, String::new()));
    }
    Ok(rest.split('/').next().unwrap_or(rest))
}

/// `PathUtils.relativize(parentPath, path)`, with its
/// `IllegalArgumentException` when `path` is not below `parentPath`.
pub(crate) fn relativize(parent_path: &str, path: &str) -> Result<String, QueryError> {
    if parent_path == path {
        return Ok(String::new());
    }
    let prefix = if parent_path == "/" {
        parent_path.to_owned()
    } else {
        format!("{parent_path}/")
    };
    path.strip_prefix(prefix.as_str())
        .map(str::to_owned)
        .ok_or_else(|| {
            QueryError::new(
                ILLEGAL_ARGUMENT_EXCEPTION,
                format!("Cannot relativize {path} wrt. {parent_path}"),
            )
        })
}

/// `PathUtils.isAncestor(ancestor, path)`.
pub(crate) fn is_ancestor(ancestor: &str, path: &str) -> bool {
    if ancestor.is_empty() || path.is_empty() {
        return false;
    }
    if ancestor == "/" {
        return path != "/" && path.starts_with('/');
    }
    path.len() > ancestor.len()
        && path.starts_with(ancestor)
        && path.as_bytes()[ancestor.len()] == b'/'
}

/// Fixtures the strategies' tests share: stores, filters and the
/// mirror trees Oak's editor writes.
#[cfg(test)]
pub(crate) mod test_support {
    use crate::content::NodeState;
    use crate::java_hash::GenericJavaHashSet;
    use crate::query::model::ast::{QueryOptions, Selector};
    use crate::query::model::filter::{Filter, PathRestriction};
    use crate::writer::content_edit::fixture::{self, Node};

    /// Runs `check` over the store `root` is written to.
    pub(crate) fn with_root(root: &Node, check: impl FnOnce(&NodeState<'_>)) {
        let mut writer = fixture::writer();
        let record = fixture::write(&mut writer, root);
        let store = writer.finish().expect("segments");
        check(&NodeState::new(&store, record));
    }

    /// The node at `path` below `root`.
    pub(crate) fn at<'p>(root: &NodeState<'p>, path: &str) -> NodeState<'p> {
        path.split('/')
            .filter(|name| !name.is_empty())
            .fold(*root, |node, name| {
                node.child_node(name).expect("readable").expect("present")
            })
    }

    /// Runs `check` over a node whose only child `:index` is a node record
    /// with `match = true` that is its own child `self`: a node-record
    /// cycle, which no Oak writer produces and Oak walks forever.
    pub(crate) fn with_cyclic_index(check: impl FnOnce(&NodeState<'_>)) {
        with_cyclic_index_matching(true, check);
    }

    /// [`with_cyclic_index`], the cyclic node with a `match` property or,
    /// when `matched` is false, with none.
    pub(crate) fn with_cyclic_index_matching(matched: bool, check: impl FnOnce(&NodeState<'_>)) {
        use crate::content::provider::tests::MemorySegmentProvider;
        use crate::content::template::tests::{TemplateArity, template_record};
        use crate::segment::parsed_segment::tests::{
            data_segment_identifier, synthetic_data_segment,
        };
        use crate::segment::record::RecordIdentifier;
        let slots = |records: &[u32]| -> Vec<u8> {
            records
                .iter()
                .flat_map(|record| {
                    let mut bytes = [0u8; 6];
                    bytes[2..6].copy_from_slice(&record.to_be_bytes());
                    bytes
                })
                .collect()
        };
        let string = |text: &str| {
            let mut bytes = vec![u8::try_from(text.len()).expect("a short string")];
            bytes.extend_from_slice(text.as_bytes());
            bytes
        };
        let segment = data_segment_identifier(1);
        let records: Vec<(u32, u8, Vec<u8>)> = vec![
            (1, 4, string("self")),
            (2, 4, string("match")),
            (3, 4, string("true")),
            (4, 4, string(":index")),
            // One child named `self`, one BOOLEAN property named `match`.
            (
                21,
                6,
                if matched {
                    template_record(None, &[], &TemplateArity::One(1), Some(2), &[6])
                } else {
                    template_record(None, &[], &TemplateArity::One(1), None, &[])
                },
            ),
            (
                22,
                6,
                template_record(None, &[], &TemplateArity::One(4), None, &[]),
            ),
            // Stable id, template, the child (itself), the `match` value.
            (
                30,
                7,
                if matched {
                    slots(&[30, 21, 30, 3])
                } else {
                    slots(&[30, 21, 30])
                },
            ),
            (40, 7, slots(&[40, 22, 30])),
        ];
        let mut provider = MemorySegmentProvider::default();
        provider.insert(segment, synthetic_data_segment(&[], &records));
        check(&NodeState::new(
            &provider,
            RecordIdentifier::new(segment, 40),
        ));
    }

    /// A `[nt:base]` selector's filter with the path restriction given.
    pub(crate) fn filter(restriction: PathRestriction, path: &str) -> Filter {
        let selector = Selector {
            node_type: "nt:base".to_owned(),
            node_type_name: Some("nt:base".to_owned()),
            is_mixin: false,
            selector_name: "nt:base".to_owned(),
            matches_all_types: true,
            supertypes: GenericJavaHashSet::new(),
            primary_types: GenericJavaHashSet::new(),
            mixin_types: GenericJavaHashSet::new(),
        };
        let mut filter = Filter::new(&selector, String::new(), QueryOptions::default());
        path.clone_into(&mut filter.path);
        filter.path_restriction = restriction;
        filter
    }

    /// `new HashSet<>()` with `values` added in order, as iterated.
    pub(crate) fn hash_set_order(values: &[&str]) -> Vec<String> {
        let mut set = GenericJavaHashSet::new();
        for value in values {
            set.insert((*value).to_owned());
        }
        set.iter().cloned().collect()
    }

    /// A key node of a mirror index with `match = true` at every path
    /// given (relative, `""` for the key node itself), in the order given.
    pub(crate) fn mirror_key(paths: &[&str]) -> Node {
        let mut key = Node::default();
        for path in paths {
            insert(&mut key, path.split('/').filter(|name| !name.is_empty()));
        }
        key
    }

    fn insert<'n>(node: &mut Node, mut names: impl Iterator<Item = &'n str>) {
        let Some(name) = names.next() else {
            if !node
                .properties
                .iter()
                .any(|property| property.name == "match")
            {
                *node = std::mem::take(node).boolean("match", true);
            }
            return;
        };
        let position =
            if let Some(position) = node.children.iter().position(|(child, _)| child == name) {
                position
            } else {
                node.children.push((name.to_owned(), Node::default()));
                node.children.len() - 1
            };
        insert(&mut node.children[position].1, names);
    }

    /// Oak's order within one key, computed independently of the walk:
    /// pre-order, children in raw stored order, hidden names skipped.
    pub(crate) fn depth_first(node: &NodeState<'_>, path: &str, into: &mut Vec<String>) {
        let matched = node.property("match").expect("readable");
        if crate::index::strict_boolean(matched.as_ref()) {
            into.push(if path.is_empty() {
                "/".to_owned()
            } else {
                path.to_owned()
            });
        }
        for (name, child) in node.child_node_entries().expect("readable") {
            if !name.starts_with(':') {
                depth_first(&child, &format!("{path}/{name}"), into);
            }
        }
    }

    /// What the pinned image answered for one case of
    /// `tests/fixtures/query-exact/out/cases.tsv` (`ExactProbe`).
    #[derive(Debug, PartialEq, Eq)]
    pub(crate) enum ImageOutcome {
        /// The innermost exception of the chain: its class and message
        /// (`null` read as empty).
        Thrown(String, String),
        /// The rows: `EXPLAIN`'s plan text, newlines kept.
        Rows(String),
    }

    /// The image's outcome for the case `id`.
    pub(crate) fn image_outcome(id: &str) -> ImageOutcome {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/query-exact/out/cases.tsv"
        );
        let text = std::fs::read_to_string(path).expect("the probe output");
        let line = text
            .lines()
            .find(|line| line.split('\t').next() == Some(id))
            .unwrap_or_else(|| panic!("no case {id}"));
        let fields: Vec<&str> = line.splitn(3, '\t').collect();
        let outcome = unescape(fields[2].split_once(" => ").expect("an outcome").1);
        if fields[1] == "rows" {
            return ImageOutcome::Rows(outcome);
        }
        let innermost = outcome.rsplit(" <- ").next().expect("an exception");
        let (class, message) = innermost.split_once(": ").expect("class: message");
        let message = if message == "null" { "" } else { message };
        ImageOutcome::Thrown(class.to_owned(), message.to_owned())
    }

    /// The probe's escaping undone: `\uXXXX` is one UTF-16 unit.
    fn unescape(text: &str) -> String {
        let mut units = Vec::new();
        let mut rest = text;
        while let Some(at) = rest.find("\\u") {
            units.extend(rest[..at].encode_utf16());
            let unit = u16::from_str_radix(&rest[at + 2..at + 6], 16).expect("hex");
            units.push(unit);
            rest = &rest[at + 6..];
        }
        units.extend(rest.encode_utf16());
        String::from_utf16(&units).expect("no lone surrogate")
    }

    /// The image's outcome as froe reports it, for comparison.
    pub(crate) fn as_outcome<T>(
        result: &Result<T, crate::query::QueryError>,
        rows: impl FnOnce(&T) -> String,
    ) -> ImageOutcome {
        match result {
            Ok(value) => ImageOutcome::Rows(rows(value)),
            Err(error) => {
                assert!(error.refusal.is_none(), "refused: {error}");
                ImageOutcome::Thrown(error.java_class.clone(), error.message.clone().into_lossy())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    // Task 1365: a read that misses a segment is Oak's own
    // `SegmentNotFoundException` ("Segment <uuid> not found"), however it
    // reaches the query; any other failed read stays a refusal.
    #[test]
    fn a_missing_segment_is_oaks_segment_not_found_exception() {
        use crate::index::IndexError;
        use crate::segment::identifier::SegmentIdentifier;
        let missing = || crate::Error::SegmentNotFound {
            segment_identifier: SegmentIdentifier::new(
                0x0123_4567_89ab_4def,
                0xa123_4567_89ab_cdef,
            ),
        };
        let expected = "org.apache.jackrabbit.oak.segment.SegmentNotFoundException: \
                        Segment 01234567-89ab-4def-a123-456789abcdef not found";
        assert_eq!(super::unreadable(&missing()).to_string(), expected);
        assert_eq!(
            super::unreadable(&IndexError::Record(missing())).to_string(),
            expected
        );
        let io = std::io::Error::other(IndexError::Record(missing()));
        assert_eq!(super::unreadable(&io).to_string(), expected);
        let malformed = crate::Error::InvalidFormat {
            details: "x".to_owned(),
        };
        assert_eq!(
            super::unreadable(&malformed).refusal,
            Some(super::STORE_UNREADABLE_RULE)
        );
    }

    use super::{
        ChainedPaths, IndexPaths, ListPaths, PathCursor, PathIterable, concat, first_element,
        is_ancestor, parent_path, relativize,
    };
    use crate::query::QueryError;
    use crate::query::model::index_api::Cursor;
    use crate::query::model::settings::Settings;

    /// An iterable that records when its `iterator()` is taken.
    struct Recorded {
        paths: Vec<&'static str>,
        taken: Rc<Cell<u32>>,
    }

    impl<'a> PathIterable<'a> for Recorded {
        fn iterator(&self) -> Result<Box<dyn IndexPaths + 'a>, QueryError> {
            self.taken.set(self.taken.get() + 1);
            Ok(Box::new(ListPaths::new(
                self.paths.iter().map(|path| (*path).to_owned()).collect(),
            )))
        }
    }

    fn rows(cursor: &mut dyn Cursor) -> Result<Vec<String>, QueryError> {
        let mut rows = Vec::new();
        while let Some(row) = cursor.next_row()? {
            rows.push(row.path);
        }
        Ok(rows)
    }

    #[test]
    fn the_chain_takes_each_iterator_only_when_the_one_before_is_exhausted() {
        let first = Rc::new(Cell::new(0));
        let second = Rc::new(Cell::new(0));
        let mut chain = ChainedPaths::new(vec![
            Box::new(Recorded {
                paths: vec!["a"],
                taken: Rc::clone(&first),
            }),
            Box::new(Recorded {
                paths: vec!["b"],
                taken: Rc::clone(&second),
            }),
        ]);
        assert_eq!((first.get(), second.get()), (0, 0));
        assert!(chain.has_next().expect("has next"));
        assert_eq!((first.get(), second.get()), (1, 0));
        assert_eq!(chain.next().expect("next"), "a");
        assert_eq!(second.get(), 0);
        assert!(chain.has_next().expect("has next"));
        assert_eq!(second.get(), 1);
        assert_eq!(chain.next().expect("next"), "b");
        assert!(!chain.has_next().expect("has next"));
    }

    #[test]
    fn the_path_cursor_keeps_first_occurrences_and_makes_paths_absolute() {
        let settings = Settings::IMAGE;
        let chain = ChainedPaths::new(vec![
            Box::new(Recorded {
                paths: vec!["content/a", "", "content/b"],
                taken: Rc::default(),
            }),
            Box::new(Recorded {
                paths: vec!["content/a", "/content/a", "content/c"],
                taken: Rc::default(),
            }),
        ]);
        let mut cursor = PathCursor::new(Box::new(chain), &settings);
        // `/content/a` differs from `content/a` before it is made absolute,
        // so Oak returns both.
        assert_eq!(
            rows(&mut cursor).expect("rows"),
            ["/content/a", "/", "/content/b", "/content/a", "/content/c"]
        );
        assert_eq!(cursor.read_count(), 5);
    }

    #[test]
    fn the_path_cursor_checks_the_memory_limit_before_each_path() {
        let settings = Settings {
            limit_in_memory: 2,
            ..Settings::IMAGE
        };
        let paths = ListPaths::new(["a", "b", "c", "d"].map(str::to_owned).to_vec());
        let mut cursor = PathCursor::new(Box::new(paths), &settings);
        let mut delivered = Vec::new();
        let error = loop {
            match cursor.next_row() {
                Ok(Some(row)) => delivered.push(row.path),
                Ok(None) => panic!("the limit is past"),
                Err(error) => break error,
            }
        };
        // The check before the fourth path sees three known paths.
        assert_eq!(delivered, ["/a", "/b", "/c"]);
        assert_eq!(error.java_class, "java.lang.UnsupportedOperationException");
        assert_eq!(
            error.message,
            "The query read more than 2 nodes in memory. To avoid running out of memory, \
             processing was stopped."
        );
    }

    #[test]
    #[expect(
        clippy::cognitive_complexity,
        reason = "each assertion counts as a branch; the test is flat"
    )]
    fn path_utils_behave_as_oak_s() {
        assert_eq!(concat("", "a").expect("concat"), "a");
        assert_eq!(concat("a", "").expect("concat"), "a");
        assert_eq!(concat("/", "a").expect("concat"), "/a");
        assert_eq!(concat("a", "b").expect("concat"), "a/b");
        let error = concat("a", "/b").expect_err("absolute");
        assert_eq!(error.message, "Cannot append absolute path /b");
        assert_eq!(parent_path(""), "");
        assert_eq!(parent_path("/"), "/");
        assert_eq!(parent_path("a"), "");
        assert_eq!(parent_path("a/b"), "a");
        assert_eq!(parent_path("/a"), "/");
        assert_eq!(first_element("x/a/b").expect("element"), "x");
        assert_eq!(first_element("/x").expect("element"), "x");
        assert!(first_element("").is_err());
        assert_eq!(relativize("x", "x").expect("relative"), "");
        assert_eq!(relativize("x", "x/a").expect("relative"), "a");
        assert!(relativize("x", "/x/a").is_err());
        assert!(is_ancestor("/", "/a"));
        assert!(!is_ancestor("/", "/"));
        assert!(is_ancestor("/a", "/a/b"));
        assert!(!is_ancestor("/a", "/ab"));
        assert!(!is_ancestor("", "/a"));
    }
}
