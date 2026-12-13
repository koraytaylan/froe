//! `TraversingCursor` (`oak-core` `plugins/index/cursor/TraversingCursor.java`,
//! Oak 1.90.0, Apache-2.0): the rows a traversal yields, in Oak's order,
//! with the reads counted as Oak counts them (QE §6.1, QL §13.1–§13.2).
//!
//! * The walk starts at the filter's path, reached from the root by
//!   `getChildNode`: a missing node gives no rows. `NO_RESTRICTION`,
//!   `EXACT` and `ALL_CHILDREN` start with the node itself, `PARENT` with
//!   its parent (none for `/`), `DIRECT_CHILDREN` with its children.
//! * It is a pre-order walk over an explicit stack of child iterators,
//!   children in the persisted child-map order (`getChildNodeEntries()`
//!   of the base state, never `:childOrder`). Only `ALL_CHILDREN` and
//!   `NO_RESTRICTION` descend.
//! * Every entry read counts, a hidden one (`:`-prefixed) too; a hidden
//!   entry is then skipped and not descended. Each thousandth read but the
//!   20000th checks the read limit, so the image's first failure is at the
//!   101000th entry.
//! * `next()` returns the row fetched before and then fetches the next
//!   one, so the read that fails the limit loses the row before it: with
//!   no hidden entries, the image delivers 100998 rows and then throws.
//!
//! For a corrupt store, neither reachable from a store Oak wrote: an empty
//! child name is not hidden (`NodeStateUtils.isHidden` tests
//! `!name.isEmpty()` first) and `PathUtils.concat(parent, "")` is the
//! parent, so the entry yields its parent's path again, and the walk below
//! it — and every later sibling, once `getParentPath` has climbed one
//! level too far — carries the shifted paths Oak gives (task 1375); a
//! missing segment is Oak's
//! `SegmentNotFoundException` and any other record froe cannot read is
//! refused as `R-query-store-unreadable` (`property::unreadable`). One
//! departure: the child lists of the nodes on the walk's stack are shared
//! by record, so a node-record cycle — which Oak walks until the read
//! limit stops it — costs memory once per distinct record rather than once
//! per level.

use std::collections::HashMap;
use std::rc::Rc;

use crate::content::NodeState;
use crate::query::QueryError;
use crate::query::indexes::property::{
    ILLEGAL_ARGUMENT_EXCEPTION, check_read_limit, concat, parent_path, unreadable,
};

use crate::query::model::filter::{Filter, PathRestriction};
use crate::query::model::index_api::{Cursor, IndexRow};
use crate::query::model::settings::Settings;
use crate::query::model::values::conversion::NO_STORE;
use crate::segment::record::RecordIdentifier;

/// `QueryConstants.REP_FACET`.
pub(super) const REP_FACET: &str = "rep:facet";

/// A node's children as `getChildNodeEntries()` lists them.
type Entries<'a> = Rc<[(String, NodeState<'a>)]>;

/// One iterator of `nodeIterators`.
enum Level<'a> {
    /// `Collections.singleton(new MemoryChildNodeEntry(path, node))`: the
    /// start entry, named by its absolute path.
    Start(Option<(String, NodeState<'a>)>),
    /// `node.getChildNodeEntries().iterator()`.
    Children {
        /// The node's record, the key of the shared list.
        record: RecordIdentifier,
        entries: Entries<'a>,
        next: usize,
    },
}

/// The rows of a traversal (QE §6.1).
pub(crate) struct TraversingCursor<'a> {
    settings: &'a Settings,
    restriction: PathRestriction,
    /// `nodeIterators`, the last one on top.
    levels: Vec<Level<'a>>,
    /// The child lists the levels hold, by node record.
    shared: HashMap<RecordIdentifier, Entries<'a>>,
    /// `parentPath`.
    parent_path: String,
    /// `currentPath`: the row `next()` returns.
    current_path: Option<String>,
    /// `readCount`: the entries read, hidden ones included.
    read_count: i64,
    /// The rows `next()` has returned.
    rows: u64,
    init: bool,
    closed: bool,
}

impl<'a> TraversingCursor<'a> {
    /// `new TraversingCursor(filter, rootState)`.
    ///
    /// # Errors
    ///
    /// Oak's `IllegalArgumentException` for a `rep:facet` restriction,
    /// thrown when the selector executes; a store read that fails.
    pub(crate) fn new(
        filter: &Filter,
        root: NodeState<'a>,
        settings: &'a Settings,
    ) -> Result<Self, QueryError> {
        let mut cursor = Self {
            settings,
            restriction: filter.path_restriction,
            levels: Vec::new(),
            shared: HashMap::new(),
            parent_path: String::new(),
            current_path: Some("/".to_owned()),
            read_count: 0,
            rows: 0,
            init: false,
            closed: false,
        };
        // OAK-4313: a native query no other index answers matches nothing.
        if filter.contains_native_constraint() || filter.always_false {
            return Ok(cursor);
        }
        if let Some(facet) = filter.property_restriction(REP_FACET) {
            return Err(QueryError::new(
                ILLEGAL_ARGUMENT_EXCEPTION,
                format!(
                    "{} can't be evaluated by traversal",
                    facet.to_java_string(NO_STORE)?
                ),
            ));
        }
        let mut parent_path = None::<String>;
        let mut current_path = "/".to_owned();
        let mut parent = None::<NodeState<'a>>;
        let mut node = Some(root);
        // No node's name holds an unpaired surrogate: such a path walks
        // to no node.
        let Some(filter_path) = filter.path.as_str() else {
            return Ok(cursor);
        };
        if filter_path != "/" {
            for name in java_split(filter_path.get(1..).unwrap_or_default()) {
                let next_path = concat(&current_path, name)?;
                parent_path = Some(std::mem::replace(&mut current_path, next_path));
                parent = node;
                node = match node {
                    Some(state) if !name.is_empty() => {
                        state.child_node(name).map_err(|error| unreadable(&error))?
                    }
                    _ => None,
                };
            }
            if node.is_none() {
                return Ok(cursor);
            }
        }
        let node = node.expect("present");
        match filter.path_restriction {
            PathRestriction::NoRestriction
            | PathRestriction::Exact
            | PathRestriction::AllChildren => {
                cursor
                    .levels
                    .push(Level::Start(Some((current_path.clone(), node))));
            }
            PathRestriction::Parent => {
                if let (Some(parent), Some(path)) = (parent, parent_path) {
                    cursor.levels.push(Level::Start(Some((path, parent))));
                }
            }
            PathRestriction::DirectChildren => {
                cursor.push_children(&node)?;
                cursor.parent_path.clone_from(&current_path);
            }
        }
        cursor.current_path = Some(current_path);
        Ok(cursor)
    }

    /// `readCount`: the entries read so far, hidden ones included — what
    /// the read limit counts (QL §13.1).
    #[cfg(test)]
    pub(crate) fn entries_read(&self) -> i64 {
        self.read_count
    }

    /// `nodeIterators.addLast(node.getChildNodeEntries().iterator())`.
    fn push_children(&mut self, node: &NodeState<'a>) -> Result<(), QueryError> {
        let record = node.record_identifier();
        let entries = if let Some(entries) = self.shared.get(&record) {
            Rc::clone(entries)
        } else {
            let entries: Entries<'a> = node
                .child_node_entries()
                .map_err(|error| unreadable(&error).while_iterating())?
                .into();
            self.shared.insert(record, Rc::clone(&entries));
            entries
        };
        self.levels.push(Level::Children {
            record,
            entries,
            next: 0,
        });
        Ok(())
    }

    /// `nodeIterators.removeLast()`, releasing a child list no level holds.
    fn pop_level(&mut self) {
        if let Some(Level::Children {
            record, entries, ..
        }) = self.levels.pop()
        {
            // The shared map holds one reference and this level the other.
            if Rc::strong_count(&entries) == 2 {
                self.shared.remove(&record);
            }
        }
    }

    /// `fetchNext()`.
    fn fetch_next(&mut self) -> Result<(), QueryError> {
        while let Some(level) = self.levels.last_mut() {
            let entry = match level {
                Level::Start(entry) => entry.take(),
                Level::Children { entries, next, .. } => {
                    let entry = entries.get(*next).cloned();
                    *next += 1;
                    entry
                }
            };
            let Some((name, node)) = entry else {
                self.pop_level();
                self.parent_path = parent_path(&self.parent_path).to_owned();
                continue;
            };
            self.read_count += 1;
            if self.read_count % 1000 == 0 && self.read_count != 20000 {
                check_read_limit(self.read_count, self.settings)?;
            }
            // `NodeStateUtils.isHidden`: `!name.isEmpty() && name.charAt(0)
            // == ':'`, so an empty name is visible.
            if name.starts_with(':') {
                continue;
            }
            let path = concat(&self.parent_path, &name).map_err(QueryError::while_iterating)?;
            if matches!(
                self.restriction,
                PathRestriction::AllChildren | PathRestriction::NoRestriction
            ) {
                self.push_children(&node)?;
                self.parent_path.clone_from(&path);
            }
            self.current_path = Some(path);
            return Ok(());
        }
        self.current_path = None;
        self.closed = true;
        Ok(())
    }
}

/// `String.split("/")`: the elements, trailing empty ones removed.
fn java_split(text: &str) -> Vec<&str> {
    let mut parts: Vec<&str> = text.split('/').collect();
    while parts.len() > 1 && parts.last().is_some_and(|part| part.is_empty()) {
        parts.pop();
    }
    if parts == [""] && !text.is_empty() {
        parts.clear();
    }
    parts
}

impl Cursor for TraversingCursor<'_> {
    /// `hasNext()` then `next()`: the row fetched before, then the next
    /// one fetched — an error there loses the row (QE §6.1).
    fn next_row(&mut self) -> Result<Option<IndexRow>, QueryError> {
        if !self.closed && !self.init {
            self.fetch_next()?;
            self.init = true;
        }
        if self.closed {
            return Ok(None);
        }
        let path = self.current_path.take().expect("an open cursor has a row");
        self.fetch_next()?;
        self.rows += 1;
        Ok(Some(IndexRow {
            path,
            columns: Vec::new(),
            is_virtual: false,
            failing_columns: Vec::new(),
        }))
    }

    /// The rows returned, which the selector's `scanCount` counts (QL
    /// §12.5); [`TraversingCursor::entries_read`] is the read limit's count.
    fn read_count(&self) -> u64 {
        self.rows
    }
}

#[cfg(test)]
mod tests {
    use super::{TraversingCursor, java_split};
    use crate::content::NodeState;
    use crate::query::QueryError;
    use crate::query::indexes::property::test_support::{at, filter, with_root};
    use crate::query::model::ast::Operator;
    use crate::query::model::filter::{Filter, PathRestriction};
    use crate::query::model::index_api::Cursor;
    use crate::query::model::settings::Settings;
    use crate::query::model::values::conversion::NO_STORE;
    use crate::query::model::values::{PropertyType, PropertyValue, Value};
    use crate::writer::content_edit::fixture::Node;

    /// Every row, or the error after the rows before it.
    fn drain(cursor: &mut TraversingCursor<'_>) -> (Vec<String>, Option<QueryError>) {
        let mut rows = Vec::new();
        loop {
            match cursor.next_row() {
                Ok(Some(row)) => rows.push(row.path),
                Ok(None) => return (rows, None),
                Err(error) => return (rows, Some(error)),
            }
        }
    }

    fn rows(root: &NodeState<'_>, filter: &Filter) -> Vec<String> {
        let settings = Settings::IMAGE;
        let mut cursor = TraversingCursor::new(filter, *root, &settings).expect("cursor");
        let (rows, error) = drain(&mut cursor);
        assert!(error.is_none(), "{error:?}");
        assert_eq!(cursor.read_count(), rows.len() as u64);
        rows
    }

    /// Oak's walk, computed independently: every entry in stored order,
    /// pre-order, as `(path, hidden)`; hidden entries are not descended.
    fn pre_order(node: &NodeState<'_>, path: &str, into: &mut Vec<(String, bool)>) {
        for (name, child) in node.child_node_entries().expect("readable") {
            let child_path = if path == "/" {
                format!("/{name}")
            } else {
                format!("{path}/{name}")
            };
            let hidden = name.starts_with(':');
            into.push((child_path.clone(), hidden));
            if !hidden {
                pre_order(&child, &child_path, into);
            }
        }
    }

    fn stored_children(node: &NodeState<'_>, path: &str) -> Vec<String> {
        node.child_node_entries()
            .expect("readable")
            .into_iter()
            .filter(|(name, _)| !name.starts_with(':'))
            .map(|(name, _)| format!("{path}/{name}"))
            .collect()
    }

    /// F1 of QE §14, with a hidden child and `:childOrder` on `t`.
    fn f1() -> Node {
        let a = Node::typed("nt:unstructured")
            .child("a1", Node::typed("nt:unstructured"))
            .child("a2", Node::typed("nt:unstructured"));
        let t = Node::typed("nt:unstructured")
            .child("b", Node::typed("sling:Folder"))
            .child("a", a)
            .child("c", Node::typed("nt:unstructured"))
            .ordered()
            .child(":hidden", Node::default().child("x", Node::default()));
        Node::default().child(
            "content",
            Node::default().child("qe", Node::default().child("t", t)),
        )
    }

    // QE §14 #1: the children in child-map order, not creation order.
    #[test]
    fn direct_children_come_in_child_map_order() {
        with_root(&f1(), |root| {
            let t = at(root, "/content/qe/t");
            let found = rows(
                root,
                &filter(PathRestriction::DirectChildren, "/content/qe/t"),
            );
            assert_eq!(found, stored_children(&t, "/content/qe/t"));
            let mut sorted = found.clone();
            sorted.sort();
            assert_eq!(
                sorted,
                ["/content/qe/t/a", "/content/qe/t/b", "/content/qe/t/c"]
            );
        });
    }

    // QE §14 #2: pre-order from the start node, hidden subtrees skipped.
    #[test]
    fn all_children_walk_pre_order_from_the_start_node() {
        with_root(&f1(), |root| {
            let t = at(root, "/content/qe/t");
            let mut expected = vec![("/content/qe/t".to_owned(), false)];
            pre_order(&t, "/content/qe/t", &mut expected);
            let settings = Settings::IMAGE;
            let filter = filter(PathRestriction::AllChildren, "/content/qe/t");
            let mut cursor = TraversingCursor::new(&filter, *root, &settings).expect("cursor");
            let (found, error) = drain(&mut cursor);
            assert!(error.is_none());
            let visible: Vec<String> = expected
                .iter()
                .filter(|(_, hidden)| !hidden)
                .map(|(path, _)| path.clone())
                .collect();
            assert_eq!(found, visible);
            assert_eq!(found.len(), 6);
            assert!(found.iter().all(|path| !path.contains("/:")));
            // The hidden entry is read, its child is not.
            assert_eq!(cursor.entries_read(), 7);
        });
    }

    // Review finding F7a (task 1375): an empty child name is not hidden
    // (`isHidden` tests `!name.isEmpty()` first) and `PathUtils.concat(p,
    // "")` is `p`: the entry repeats its parent's path, and once its level
    // is done `getParentPath` climbs one level too far, so later siblings
    // land one level up — Oak's own walk, replayed here from the stored
    // child order.
    #[test]
    fn an_empty_child_name_repeats_its_parent_path() {
        let e = Node::typed("nt:unstructured")
            .child("", Node::default().child("y", Node::default()))
            .child("x", Node::default());
        let root = Node::default().child("e", e);
        with_root(&root, |root| {
            let e = at(root, "/e");
            let names: Vec<String> = e
                .child_node_entries()
                .expect("readable")
                .into_iter()
                .map(|(name, _)| name)
                .collect();
            let expected: &[&str] = if names == ["", "x"] {
                &["/", "/e", "/e", "/e/y", "/x"]
            } else {
                assert_eq!(names, ["x", ""]);
                &["/", "/e", "/e/x", "/e", "/e/y"]
            };
            assert_eq!(
                rows(root, &filter(PathRestriction::NoRestriction, "/")),
                expected
            );
        });
    }

    // QE §14 #3, #4: EXACT yields the node, or nothing when it is missing.
    #[test]
    fn exact_yields_the_node_or_nothing() {
        with_root(&f1(), |root| {
            assert_eq!(
                rows(root, &filter(PathRestriction::Exact, "/content/qe/t/a")),
                ["/content/qe/t/a"]
            );
            assert_eq!(
                rows(root, &filter(PathRestriction::Exact, "/content/qe/t/zz")),
                Vec::<String>::new()
            );
            assert_eq!(
                rows(root, &filter(PathRestriction::Exact, "/nope/t/a")),
                Vec::<String>::new()
            );
        });
    }

    #[test]
    fn parent_yields_the_parent_of_an_existing_node() {
        with_root(&f1(), |root| {
            assert_eq!(
                rows(root, &filter(PathRestriction::Parent, "/content/qe/t/a")),
                ["/content/qe/t"]
            );
            assert_eq!(
                rows(root, &filter(PathRestriction::Parent, "/content")),
                ["/"]
            );
            assert_eq!(
                rows(root, &filter(PathRestriction::Parent, "/")),
                Vec::<String>::new()
            );
            // The node itself must exist, not only its parent.
            assert_eq!(
                rows(root, &filter(PathRestriction::Parent, "/content/qe/t/zz")),
                Vec::<String>::new()
            );
        });
    }

    #[test]
    fn no_restriction_walks_the_whole_tree_from_the_root() {
        with_root(&f1(), |root| {
            let mut expected = vec![("/".to_owned(), false)];
            pre_order(root, "/", &mut expected);
            let visible: Vec<String> = expected
                .into_iter()
                .filter(|(_, hidden)| !hidden)
                .map(|(path, _)| path)
                .collect();
            assert_eq!(
                rows(root, &filter(PathRestriction::NoRestriction, "/")),
                visible
            );
        });
    }

    // QE §14 #44: a path inside an index definition never yields `:index`.
    #[test]
    fn hidden_index_content_is_never_returned() {
        let definition = Node::typed("oak:QueryIndexDefinition")
            .string("type", "property")
            .child(
                ":index",
                Node::default().child("x", Node::default().child("content", Node::default())),
            );
        let tree = Node::default().child("oak:index", Node::default().child("qeKind", definition));
        with_root(&tree, |root| {
            assert_eq!(
                rows(
                    root,
                    &filter(PathRestriction::AllChildren, "/oak:index/qeKind")
                ),
                ["/oak:index/qeKind"]
            );
            assert_eq!(
                rows(
                    root,
                    &filter(PathRestriction::DirectChildren, "/oak:index/qeKind")
                ),
                Vec::<String>::new()
            );
        });
    }

    #[test]
    fn native_and_always_false_filters_yield_nothing() {
        with_root(&f1(), |root| {
            let mut native = filter(PathRestriction::NoRestriction, "/");
            native
                .restrict_property(
                    "native*lucene",
                    Operator::Equal,
                    Some(text("x")),
                    None,
                    NO_STORE,
                )
                .expect("restricted");
            assert_eq!(rows(root, &native), Vec::<String>::new());
            let mut never = filter(PathRestriction::NoRestriction, "/");
            never.set_always_false();
            assert_eq!(rows(root, &never), Vec::<String>::new());
        });
    }

    fn text(value: &str) -> PropertyValue {
        PropertyValue::single(PropertyType::String, Value::String(value.into()))
    }

    #[test]
    fn a_facet_restriction_cannot_be_traversed() {
        with_root(&f1(), |root| {
            let settings = Settings::IMAGE;
            let mut facet = filter(PathRestriction::NoRestriction, "/");
            facet
                .restrict_property(
                    "rep:facet",
                    Operator::Equal,
                    Some(text("rep:facet(tags)")),
                    None,
                    NO_STORE,
                )
                .expect("restricted");
            let error = TraversingCursor::new(&facet, *root, &settings)
                .err()
                .expect("refused by Oak");
            assert_eq!(error.java_class, "java.lang.IllegalArgumentException");
            assert_eq!(
                error.message,
                "rep:facet(tags) can't be evaluated by traversal"
            );
        });
    }

    /// `/big/n<i>/c<j>`: `outer × inner` leaves under `outer` nodes, with a
    /// hidden child under the first.
    fn wide(outer: usize, inner: usize) -> Node {
        let mut big = Node::default();
        for i in 0..outer {
            let mut node = Node::default();
            for j in 0..inner {
                node = node.child(&format!("c{j}"), Node::default());
            }
            if i == 0 {
                node = node.child(":h", Node::default());
            }
            big = big.child(&format!("n{i}"), node);
        }
        Node::default().child("big", big)
    }

    /// The rows Oak returns before the read that fails at `failing_read`:
    /// the visible entries before it, less the row that read loses.
    fn rows_before(root: &NodeState<'_>, failing_read: usize) -> Vec<String> {
        let mut entries = vec![("/".to_owned(), false)];
        pre_order(root, "/", &mut entries);
        assert!(entries.len() >= failing_read, "the tree is too small");
        let mut visible: Vec<String> = entries[..failing_read - 1]
            .iter()
            .filter(|(_, hidden)| !hidden)
            .map(|(path, _)| path.clone())
            .collect();
        visible.pop();
        visible
    }

    fn walk_to_the_limit(
        root: &NodeState<'_>,
        settings: &Settings,
    ) -> (Vec<String>, QueryError, i64) {
        let filter = filter(PathRestriction::NoRestriction, "/");
        let mut cursor = TraversingCursor::new(&filter, *root, settings).expect("cursor");
        let (rows, error) = drain(&mut cursor);
        (
            rows,
            error.expect("the read limit fires"),
            cursor.entries_read(),
        )
    }

    // QE §14 #42, QL §13.1: the image's limit fails the 101000th read,
    // which loses the row before it.
    #[test]
    fn the_read_limit_fires_after_the_same_rows() {
        with_root(&wide(102, 1000), |root| {
            let settings = Settings::IMAGE;
            let (rows, error, read) = walk_to_the_limit(root, &settings);
            assert_eq!(read, 101_000);
            assert_eq!(rows, rows_before(root, 101_000));
            // One hidden entry among the reads.
            assert_eq!(rows.len(), 100_997);
            assert_eq!(
                error.java_class,
                "org.apache.jackrabbit.oak.query.RuntimeNodeTraversalException"
            );
            assert_eq!(
                error.message,
                "The query read or traversed more than 100000 nodes. To avoid affecting other \
                 tasks, processing was stopped."
            );
            assert_eq!(error.phase, crate::query::ErrorPhase::WhileIterating);
        });
    }

    // The 20000th read is only logged, never checked.
    #[test]
    fn the_twenty_thousandth_read_is_not_checked() {
        with_root(&wide(22, 1000), |root| {
            let settings = Settings {
                limit_reads: 19_500,
                ..Settings::IMAGE
            };
            let (rows, _, read) = walk_to_the_limit(root, &settings);
            assert_eq!(read, 21_000);
            assert_eq!(rows, rows_before(root, 21_000));
        });
    }

    // Hidden entries count: the first `hasNext` can read a thousand.
    #[test]
    fn a_limit_failing_on_the_first_fetch_returns_no_row() {
        let mut parent = Node::default();
        for i in 0..1000 {
            parent = parent.child(&format!(":h{i}"), Node::default());
        }
        with_root(&Node::default().child("p", parent), |root| {
            let settings = Settings {
                limit_reads: 999,
                ..Settings::IMAGE
            };
            let filter = filter(PathRestriction::DirectChildren, "/p");
            let mut cursor = TraversingCursor::new(&filter, *root, &settings).expect("cursor");
            let (rows, error) = drain(&mut cursor);
            assert_eq!(rows, Vec::<String>::new());
            assert_eq!(
                error.expect("the limit fires").java_class,
                "org.apache.jackrabbit.oak.query.RuntimeNodeTraversalException"
            );
            assert_eq!(cursor.entries_read(), 1000);
        });
    }

    #[test]
    fn java_split_drops_trailing_empty_elements() {
        assert_eq!(java_split("a/b"), ["a", "b"]);
        assert_eq!(java_split("a/b/"), ["a", "b"]);
        assert_eq!(java_split("a//b"), ["a", "", "b"]);
        assert_eq!(java_split("a"), ["a"]);
    }
}
