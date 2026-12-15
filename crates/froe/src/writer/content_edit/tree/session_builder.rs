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
//! Two things discard the keys. `getNodeState()` on the root builder (a
//! *root flush*) writes the session's state and starts a new root
//! `MutableNodeState`, and `SegmentNodeBuilder.updated()` performs one
//! whenever the session's update count exceeds `update.limit` (10 000,
//! unset in the pinned image). A query does the same once the session has
//! pending changes (`MutableRoot.getQueryEngine` reads `getRootState()`
//! when `modCount > 0`): the user manager's and the principal manager's
//! lookups, which the access control manager makes too (verified in the
//! image, `write-user-management.md` §2.3). A save boundary does the same;
//! each segment of a batch starts with a fresh model.
//!
//! A flush writes the authorizable roots' child maps from their keys, and
//! where a name only Java holds lands decides what the session finds
//! afterwards ([`crate::java_name`]); so each flush keeps those roots' keys
//! for the tree to replay (`EditTree::replay_flushes`).

use crate::java_hash::JavaHashMap;
use crate::writer::content_edit::model::ContentPath;
use crate::writer::content_edit::users::{GROUPS_PATH, USERS_PATH};

/// The keys of the authorizable roots at one root flush.
pub(crate) type FlushedKeys = Vec<(&'static str, Vec<String>)>;

/// `SegmentNodeBuilder.UPDATE_LIMIT`: `Integer.getInteger("update.limit",
/// 10000)`.
pub(crate) const UPDATE_LIMIT: u32 = 10_000;

/// The keys of one `MutableNodeState.nodes`, each with its own.
#[derive(Debug, Default)]
struct TouchedChildren {
    nodes: JavaHashMap<TouchedChildren>,
}

impl Drop for TouchedChildren {
    fn drop(&mut self) {
        if self.nodes.is_empty() {
            return;
        }
        let mut stack = vec![std::mem::take(&mut self.nodes)];
        while let Some(nodes) = stack.pop() {
            for mut child in nodes.into_values() {
                if !child.nodes.is_empty() {
                    stack.push(std::mem::take(&mut child.nodes));
                }
            }
        }
    }
}

/// The touched-children model of one session (one segment of a batch).
#[derive(Debug, Default)]
pub(crate) struct SessionBuilder {
    root: TouchedChildren,
    /// The batch's file inputs for child-order conversions.
    pub(super) binary_files: super::BinaryFiles,
    update_count: u32,
    /// The root flushes so far: each writes the session's state, which a
    /// name only Java holds does not survive ([`crate::java_name`]).
    flushes: u32,
    /// `MutableRoot.modCount > 0`: the session wrote since it started.
    modified: bool,
    /// The authorizable roots' keys at each flush not yet replayed.
    flushed: Vec<FlushedKeys>,
}

impl SessionBuilder {
    /// `getMutableNodeState()` on the builder at `path`: connects every
    /// node from the root down, inserting each name into its parent's
    /// `nodes` the first time.
    pub(crate) fn connect(&mut self, path: &ContentPath) {
        self.modified = true;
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
        self.update_count += 1;
        if self.update_count > UPDATE_LIMIT {
            self.flush_root();
        }
    }

    /// `getNodeState()` on the root builder: every `nodes` map is
    /// discarded and the update count restarts.
    pub(crate) fn flush_root(&mut self) {
        let keys = [USERS_PATH, GROUPS_PATH]
            .into_iter()
            .map(|root| {
                let path = ContentPath::parse(root)
                    .unwrap_or_else(|_| unreachable!("an authorizable root is a valid path"));
                (root, self.touched_names(&path))
            })
            .collect();
        self.flushed.push(keys);
        self.root = TouchedChildren::default();
        self.update_count = 0;
        self.flushes += 1;
    }

    /// The root flushes the session has made.
    pub(crate) fn flushes(&self) -> u32 {
        self.flushes
    }

    /// A query: `getRootState()` flushes the root when the session has
    /// pending changes, and reads it as it is otherwise.
    pub(crate) fn query(&mut self) {
        if self.modified {
            self.flush_root();
        }
    }

    /// The authorizable roots' keys at each flush since the last call,
    /// oldest first.
    pub(crate) fn take_flushed(&mut self) -> Vec<FlushedKeys> {
        std::mem::take(&mut self.flushed)
    }

    /// Whether the `count`-th next counted update flushes the root.
    pub(crate) fn flushes_at_update(&self, count: u32) -> bool {
        self.update_count + count == UPDATE_LIMIT + 1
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
        assert_eq!(session.touched_names(&path("/a/x")), Vec::<String>::new());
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
        assert_eq!(session.touched_names(&path("/a")), Vec::<String>::new());
        assert_eq!(
            session.touched_names(&ContentPath::root()),
            Vec::<String>::new()
        );
    }

    #[test]
    fn dropping_a_deep_touched_children_tree_is_iterative() {
        std::thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(|| {
                let deep_path = path(&"/n".repeat(5_000));
                let mut session = SessionBuilder::default();
                session.connect(&deep_path);
                session.flush_root();
                assert_eq!(session.flushes(), 1);
                session.connect(&deep_path);
                drop(session);
            })
            .expect("thread spawn should succeed")
            .join()
            .expect("deep TouchedChildren drop should not overflow the stack");
    }
}
