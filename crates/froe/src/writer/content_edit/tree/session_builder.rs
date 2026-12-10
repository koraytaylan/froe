//! What Oak's session builder remembers about the children a session
//! touched, and nothing else: the model behind the order
//! `getChildNodeNames()` returns inside a session (specification
//! `write-session-semantics.md` §4.3–§4.4).
//!
//! The session's root builder is a `SegmentNodeBuilder`, a
//! `MemoryNodeBuilder` whose touched nodes are `MutableNodeState`s
//! (`oak-store-spi` `plugins/memory/MutableNodeState.java`). Each holds a
//! `HashMap<String, MutableNodeState> nodes`: a child's name is inserted
//! the first time the child is *connected* — `getMutableNodeState()` on
//! its builder or a descendant's, which every write calls — and is never
//! removed: a removed child stays as a key whose state is missing, and a
//! `setChildNode` on an existing key resets that state but keeps its own
//! keys. A node's child names are then its base's names that are not keys
//! (in the base's canonical order), followed by the keys whose child exists
//! in the iteration order of `new HashMap<>(nodes)`
//! (`ModifiedNodeState.getChildNodeNames`).
//!
//! Because every change to a node's child set goes through a key, the base
//! names that are not keys are exactly the current names that are not
//! keys; so this model keeps only the keys, as a tree of
//! [`JavaHashMap`]s replaying Java's insertions, and reads existence and
//! the remaining names from the overlay.
//!
//! Three things discard the keys. `getNodeState()` on the root builder (a
//! *root flush*) writes the session's state and starts a new root
//! `MutableNodeState`; `SegmentNodeBuilder.updated()` performs one
//! whenever the session's update count exceeds `update.limit` (10 000,
//! unset in the pinned image); and a query run while the session has
//! pending changes performs one, because `MutableRoot.getQueryEngine`
//! reads `getRootState()` for its `UUIDDiffIndexProviderWrapper`. A save
//! boundary does the same; each segment of a batch starts with a fresh
//! model.

use crate::java_hash::JavaHashMap;
use crate::writer::content_edit::model::ContentPath;

/// `SegmentNodeBuilder.UPDATE_LIMIT`: `Integer.getInteger("update.limit",
/// 10000)`.
const UPDATE_LIMIT: u32 = 10_000;

/// The keys of one `MutableNodeState.nodes`, each with its own.
#[derive(Debug, Default)]
struct TouchedChildren {
    nodes: JavaHashMap<TouchedChildren>,
}

/// The touched-children model of one session (one segment of a batch).
#[derive(Debug, Default)]
pub(crate) struct SessionBuilder {
    root: TouchedChildren,
    update_count: u32,
    /// `MutableRoot.hasPendingChanges()`: a write since the session began.
    pending: bool,
    /// The root flushes so far: each writes the session's state, which a
    /// name only Java holds does not survive ([`crate::java_name`]).
    flushes: u32,
}

impl SessionBuilder {
    /// `getMutableNodeState()` on the builder at `path`: connects every
    /// node from the root down, inserting each name into its parent's
    /// `nodes` the first time.
    pub(crate) fn connect(&mut self, path: &ContentPath) {
        let mut state = &mut self.root;
        for name in path.segments() {
            if !state.nodes.contains_key(name) {
                state
                    .nodes
                    .insert(name.to_owned(), TouchedChildren::default());
            }
            state = state
                .nodes
                .get_mut(name)
                .unwrap_or_else(|| unreachable!("the name was just inserted"));
        }
    }

    /// One counted builder write at `path`: `setProperty`, a
    /// `removeProperty` that removed something, `setChildNode` of the child
    /// at `path` (a child flush is one), or `remove()` of the node at
    /// `path`. Each connects `path` and then calls `updated()`.
    pub(crate) fn update(&mut self, path: &ContentPath) {
        self.connect(path);
        self.pending = true;
        self.update_count += 1;
        if self.update_count > UPDATE_LIMIT {
            self.flush_root();
        }
    }

    /// `getNodeState()` on the root builder: every `nodes` map is
    /// discarded and the update count restarts.
    pub(crate) fn flush_root(&mut self) {
        self.root = TouchedChildren::default();
        self.update_count = 0;
        self.flushes += 1;
    }

    /// The root flushes the session has made.
    pub(crate) fn flushes(&self) -> u32 {
        self.flushes
    }

    /// A query on the session's root: with pending changes,
    /// `getExecutionContext` reads `getRootState()`, a root flush.
    pub(crate) fn query(&mut self) {
        if self.pending {
            self.flush_root();
        }
    }

    /// The keys of the `nodes` map at `path`, in the iteration order of
    /// the copy `ModifiedNodeState.getChildNodeNames` makes; empty when no
    /// state exists there (the node's names are then its base order).
    pub(crate) fn touched_names(&self, path: &ContentPath) -> Vec<String> {
        let mut state = &self.root;
        for name in path.segments() {
            match state.nodes.get(name) {
                Some(child) => state = child,
                None => return Vec::new(),
            }
        }
        state
            .nodes
            .copy_with(|_| ())
            .keys()
            .map(str::to_owned)
            .collect()
    }

    /// The updates counted since the last root flush.
    #[cfg(test)]
    pub(crate) fn update_count(&self) -> u32 {
        self.update_count
    }
}

#[cfg(test)]
mod tests {
    use super::{SessionBuilder, UPDATE_LIMIT};
    use crate::java_hash::JavaHashMap;
    use crate::writer::content_edit::model::ContentPath;

    fn path(text: &str) -> ContentPath {
        ContentPath::parse(text).unwrap()
    }

    #[test]
    fn a_query_flushes_the_root_only_with_pending_changes() {
        let mut session = SessionBuilder::default();
        session.connect(&path("/a/b"));
        session.query();
        assert_eq!(session.touched_names(&ContentPath::root()), ["a"]);
        session.update(&path("/a/b"));
        session.query();
        assert!(session.touched_names(&ContentPath::root()).is_empty());
        assert_eq!(session.update_count(), 0);
        // The changes stay pending after the flush.
        session.connect(&path("/c"));
        session.query();
        assert!(session.touched_names(&ContentPath::root()).is_empty());
    }

    #[test]
    fn a_write_connects_every_ancestor_and_keeps_the_names_touched() {
        let mut session = SessionBuilder::default();
        session.update(&path("/a/b/c"));
        session.update(&path("/a/d"));
        session.connect(&path("/a/b/e"));
        assert_eq!(session.touched_names(&ContentPath::root()), ["a"]);
        // `nodes` iterates b (bucket 2 of 16) before d (bucket 4), but its
        // copy has 4 buckets, where d (0) comes before b (2): the copy's
        // order is the one Oak reads.
        let mut nodes = JavaHashMap::new();
        nodes.insert("b".to_owned(), ());
        nodes.insert("d".to_owned(), ());
        assert_eq!(nodes.keys().collect::<Vec<_>>(), ["b", "d"]);
        assert_eq!(session.touched_names(&path("/a")), ["d", "b"]);
        assert_eq!(session.touched_names(&path("/a/b")).len(), 2);
        assert!(session.touched_names(&path("/a/x")).is_empty());
        assert_eq!(session.update_count(), 2);
    }

    #[test]
    fn exceeding_the_update_limit_flushes_the_root() {
        let mut session = SessionBuilder::default();
        for _ in 0..UPDATE_LIMIT {
            session.update(&path("/a/b"));
        }
        assert_eq!(session.update_count(), UPDATE_LIMIT);
        assert_eq!(session.touched_names(&path("/a")), ["b"]);
        // `updated()` connects first, then counts past the limit and
        // flushes: nothing stays touched.
        session.update(&path("/a/c"));
        assert_eq!(session.update_count(), 0);
        assert!(session.touched_names(&path("/a")).is_empty());
        assert!(session.touched_names(&ContentPath::root()).is_empty());
    }
}
