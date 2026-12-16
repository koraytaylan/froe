//! Turning the paths a diff reports into dirty ranges: the spans of the
//! old export a refresh replaces, and the lookup the merge asks whether
//! a row falls inside one.

use std::collections::HashMap;

use super::{HashSet, NodeDifference, PathDifference};

/// One dirty path range: the old rows it replaces and the replacement
/// to re-export, if any.
pub(crate) struct DirtyRange {
    /// The range's root path.
    pub(crate) path: String,
    /// Whether the range covers the whole subtree below `path` or only
    /// the node's own rows.
    pub(crate) subtree: bool,
    /// What replaces the range's old rows.
    pub(crate) replacement: Replacement,
}

/// What replaces a dirty range's old rows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Replacement {
    /// Nothing: the rows are excised without replacement (a removed
    /// node).
    Excise,
    /// Re-export the range's root with this depth limit — `None` for
    /// the whole subtree, `Some(0)` for just the node's own rows.
    ReExport { depth: Option<usize> },
}

/// How many path segments a normalized absolute path carries: `/` is 0,
/// `/a/b` is 2.
pub(crate) fn path_depth(path: &str) -> usize {
    path.split('/')
        .filter(|segment| !segment.is_empty())
        .count()
}

/// Maps a diff to dirty ranges, sorted by path. Ranges beyond the
/// export's depth limit carry no rows — the old file has none there
/// and a full re-export would write none — so they are dropped; an
/// added subtree inside the limit re-exports with its remaining depth.
#[cfg(test)]
pub(crate) fn dirty_ranges(
    differences: &[NodeDifference],
    root_path: &str,
    depth_limit: Option<usize>,
) -> Vec<DirtyRange> {
    let mut ranges: Vec<DirtyRange> = differences
        .iter()
        .cloned()
        .filter_map(|difference| {
            dirty_range_for(PathDifference::Node(difference), root_path, depth_limit)
        })
        .collect();
    normalize_dirty_ranges(&mut ranges);
    ranges
}

/// The dirty range one difference implies, or `None` when the change falls
/// outside the export's depth limit.
///
/// Split out from [`dirty_ranges`] so a refresh can fold each difference as
/// the diff produces it. Holding the whole change set only to reduce it to
/// ranges meant both collections were live at once, and the change set is
/// far the larger of the two — every entry carries full before and after
/// property state.
pub(crate) fn dirty_range_for(
    difference: PathDifference,
    root_path: &str,
    depth_limit: Option<usize>,
) -> Option<DirtyRange> {
    let same_name_children = matches!(&difference, PathDifference::SubtreeChanged { .. });
    let (path, subtree, replacement) = match difference {
        PathDifference::Node(NodeDifference::NodeAdded { path })
        | PathDifference::SubtreeChanged { path } => {
            (path, true, Replacement::ReExport { depth: None })
        }
        PathDifference::Node(NodeDifference::NodeRemoved { path }) => {
            (path, true, Replacement::Excise)
        }
        PathDifference::Node(NodeDifference::PropertyChanged { path, .. }) => {
            (path, false, Replacement::ReExport { depth: Some(0) })
        }
    };
    let range_depth = path_depth(&path).saturating_sub(path_depth(root_path));
    // A subtree change for same-name children only affects rows below
    // the parent. Its own property changes are reported separately.
    let change_depth = range_depth + usize::from(same_name_children);
    if depth_limit.is_some_and(|limit| change_depth > limit) {
        return None;
    }
    let replacement = match (replacement, depth_limit) {
        (Replacement::ReExport { depth: None }, Some(limit)) => Replacement::ReExport {
            depth: Some(limit - range_depth),
        },
        (replacement, _) => replacement,
    };
    Some(DirtyRange {
        path,
        subtree,
        replacement,
    })
}

/// Sorts and folds dirty ranges into the canonical set the refresh applies.
pub(crate) fn normalize_dirty_ranges(ranges: &mut Vec<DirtyRange>) {
    ranges.sort_by(|first, second| first.path.cmp(&second.path));
    // A parent re-export for same-name children also covers its own
    // property changes. The diff skips changes below these parents, so
    // only ranges with the same path need to be folded.
    ranges.dedup_by(|later, retained| {
        if later.path != retained.path {
            return false;
        }
        if retained.replacement == Replacement::Excise
            || (later.subtree && matches!(later.replacement, Replacement::ReExport { .. }))
        {
            retained.replacement = later.replacement;
        }
        retained.subtree |= later.subtree;
        true
    });
}

/// Whether `path` lies inside `range`: the range root itself, or — for
/// subtree ranges — any descendant. The descendant test respects the
/// `/` boundary, so `/a/bc` is not under `/a/b`.
pub(crate) fn path_in_range(path: &str, range: &DirtyRange) -> bool {
    path == range.path || (range.subtree && path_under(path, &range.path))
}

/// Whether `path` is a proper descendant of `ancestor`.
pub(crate) fn path_under(path: &str, ancestor: &str) -> bool {
    if ancestor == "/" {
        return path.starts_with('/') && path != "/";
    }
    path.strip_prefix(ancestor)
        .is_some_and(|rest| rest.starts_with('/'))
}

#[derive(Default)]
struct SubtreeNode<'ranges> {
    terminal: bool,
    children: HashMap<&'ranges str, usize>,
}

/// Segment-level prefix trie of subtree dirty ranges.
#[derive(Default)]
pub(crate) struct SubtreeTrie<'ranges> {
    nodes: Vec<SubtreeNode<'ranges>>,
}

impl<'ranges> SubtreeTrie<'ranges> {
    fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    fn insert(&mut self, path: &'ranges str) {
        if self.nodes.is_empty() {
            self.nodes.push(SubtreeNode::default());
        }
        let mut current = 0usize;
        for segment in path.split('/').filter(|segment| !segment.is_empty()) {
            if self.nodes[current].terminal {
                return;
            }
            if let Some(&next) = self.nodes[current].children.get(segment) {
                current = next;
            } else {
                let next = self.nodes.len();
                self.nodes.push(SubtreeNode::default());
                self.nodes[current].children.insert(segment, next);
                current = next;
            }
        }
        self.nodes[current].terminal = true;
    }

    fn contains_prefix(&self, path: &str, mut probe: impl FnMut(&str)) -> bool {
        if self.nodes.is_empty() {
            return false;
        }
        let mut current = 0usize;
        for segment in path.split('/').filter(|segment| !segment.is_empty()) {
            probe(segment);
            let Some(&next) = self.nodes[current].children.get(segment) else {
                return false;
            };
            if self.nodes[next].terminal {
                return true;
            }
            current = next;
        }
        false
    }
}

/// The dirty ranges indexed for containment queries: a path is dirty
/// when it is an exact range root or has a subtree range root among its
/// ancestors (itself included).
pub(crate) struct RangeIndex<'ranges> {
    pub(crate) exact: HashSet<&'ranges str>,
    pub(crate) root_dirty: bool,
    pub(crate) subtree_trie: SubtreeTrie<'ranges>,
}

impl<'ranges> RangeIndex<'ranges> {
    pub(crate) fn new(ranges: &'ranges [DirtyRange]) -> Self {
        let mut index = Self {
            exact: HashSet::new(),
            root_dirty: false,
            subtree_trie: SubtreeTrie::default(),
        };
        for range in ranges {
            if range.subtree {
                if range.path.split('/').all(str::is_empty) {
                    index.root_dirty = true;
                } else {
                    index.subtree_trie.insert(range.path.as_str());
                }
            } else {
                index.exact.insert(range.path.as_str());
            }
        }
        index
    }

    /// Whether `path` falls inside any dirty range.
    pub(crate) fn contains(&self, path: &str) -> bool {
        self.contains_with_probe(path, |_| {})
    }

    fn contains_with_probe(&self, path: &str, probe: impl FnMut(&str)) -> bool {
        if self.root_dirty || self.exact.contains(path) {
            return true;
        }
        if self.subtree_trie.is_empty() {
            return false;
        }
        self.subtree_trie.contains_prefix(path, probe)
    }
}

#[cfg(test)]
mod tests {
    use super::{DirtyRange, RangeIndex, Replacement, dirty_ranges, path_in_range, path_under};
    use froe::content::{PropertyState, PropertyType, PropertyValue, PropertyValues};
    use froe::tooling::diff::{NodeDifference, PropertyChange};

    // ---- pure-logic unit tests --------------------------------------

    fn property_change(path: &str) -> NodeDifference {
        NodeDifference::PropertyChanged {
            path: path.to_owned(),
            change: PropertyChange::Added(PropertyState {
                name: "p".to_owned(),
                property_type: PropertyType::String,
                values: PropertyValues::Single(PropertyValue::String("v".to_owned())),
            }),
        }
    }

    fn range_paths(ranges: &[DirtyRange]) -> Vec<(&str, bool, Replacement)> {
        ranges
            .iter()
            .map(|range| (range.path.as_str(), range.subtree, range.replacement))
            .collect()
    }

    #[test]
    fn dirty_ranges_map_the_difference_kinds() {
        let differences = vec![
            property_change("/root/b"),
            NodeDifference::NodeRemoved {
                path: "/root/a".to_owned(),
            },
            NodeDifference::NodeAdded {
                path: "/root/c".to_owned(),
            },
        ];
        let ranges = dirty_ranges(&differences, "/root", None);
        assert_eq!(
            range_paths(&ranges),
            vec![
                ("/root/a", true, Replacement::Excise),
                ("/root/b", false, Replacement::ReExport { depth: Some(0) }),
                ("/root/c", true, Replacement::ReExport { depth: None }),
            ],
            "sorted by path; removals excise, changes re-export the node, additions the subtree"
        );
    }

    #[test]
    fn dirty_ranges_apply_the_depth_limit() {
        let differences = vec![
            NodeDifference::NodeAdded {
                path: "/root/a".to_owned(),
            },
            NodeDifference::NodeAdded {
                path: "/root/a/b".to_owned(),
            },
            property_change("/root/a/b/c"),
        ];
        let ranges = dirty_ranges(&differences, "/root", Some(1));
        assert_eq!(
            range_paths(&ranges),
            vec![("/root/a", true, Replacement::ReExport { depth: Some(0) })],
            "an addition at the limit keeps its root only; deeper ranges carry no rows"
        );
        let wider = dirty_ranges(&differences, "/root", Some(2));
        assert_eq!(
            range_paths(&wider),
            vec![
                ("/root/a", true, Replacement::ReExport { depth: Some(1) }),
                ("/root/a/b", true, Replacement::ReExport { depth: Some(0) }),
            ],
            "additions inside the limit re-export with their remaining depth"
        );
    }

    #[test]
    fn dirty_ranges_drop_out_of_depth_removals() {
        let differences = vec![NodeDifference::NodeRemoved {
            path: "/root/a/b".to_owned(),
        }];
        assert!(
            dirty_ranges(&differences, "/root", Some(1)).is_empty(),
            "a removal beyond the limit touches no exported row"
        );
        assert_eq!(
            range_paths(&dirty_ranges(&differences, "/root", Some(2))),
            vec![("/root/a/b", true, Replacement::Excise)],
            "at the limit it excises"
        );
    }

    #[test]
    fn dirty_ranges_fold_duplicates_defensively() {
        let differences = vec![
            NodeDifference::NodeRemoved {
                path: "/root/a".to_owned(),
            },
            property_change("/root/a"),
        ];
        let ranges = dirty_ranges(&differences, "/root", None);
        assert_eq!(
            range_paths(&ranges),
            vec![("/root/a", true, Replacement::ReExport { depth: Some(0) })],
        );
    }

    #[test]
    fn range_containment_respects_the_slash_boundary() {
        let subtree = DirtyRange {
            path: "/a/b".to_owned(),
            subtree: true,
            replacement: Replacement::Excise,
        };
        let exact = DirtyRange {
            path: "/a/b".to_owned(),
            subtree: false,
            replacement: Replacement::Excise,
        };
        assert!(path_in_range("/a/b", &exact));
        assert!(path_in_range("/a/b/c", &subtree));
        assert!(!path_in_range("/a/b/c", &exact));
        assert!(!path_in_range("/a/bc", &subtree), "/a/bc is not under /a/b");
        assert!(!path_in_range("/a", &subtree));
        assert!(path_under("/anything", "/"));
        assert!(!path_under("/", "/"));
    }

    #[test]
    fn the_range_index_finds_containing_ranges() {
        let ranges = [
            DirtyRange {
                path: "/a".to_owned(),
                subtree: true,
                replacement: Replacement::Excise,
            },
            DirtyRange {
                path: "/b/c".to_owned(),
                subtree: false,
                replacement: Replacement::Excise,
            },
            DirtyRange {
                path: "/".to_owned(),
                subtree: true,
                replacement: Replacement::Excise,
            },
        ];
        let index = RangeIndex::new(&ranges[..2]);
        assert!(index.contains("/a/deep/path"));
        assert!(index.contains("/b/c"));
        assert!(!index.contains("/b/c/d"));
        assert!(!index.contains("/b"));
        let root_index = RangeIndex::new(&ranges[2..]);
        assert!(root_index.contains("/anything/at/all"));
        assert!(root_index.contains("/"));
    }

    #[test]
    fn range_index_covers_siblings_nested_subtrees_and_slash_boundaries() {
        let ranges = [
            DirtyRange {
                path: "/a".to_owned(),
                subtree: true,
                replacement: Replacement::Excise,
            },
            DirtyRange {
                path: "/x/y".to_owned(),
                subtree: true,
                replacement: Replacement::Excise,
            },
            DirtyRange {
                path: "/x/z/deep".to_owned(),
                subtree: true,
                replacement: Replacement::Excise,
            },
            DirtyRange {
                path: "/x/z".to_owned(),
                subtree: true,
                replacement: Replacement::Excise,
            },
        ];
        let index = RangeIndex::new(&ranges);
        assert!(index.contains("/a"));
        assert!(index.contains("/a/child"));
        assert!(!index.contains("/ab"), "/ab must not match /a subtree");
        assert!(!index.contains("/ab/c"));
        assert!(!index.contains("/"));
        assert!(!index.contains("/x"), "parent of siblings is not dirty");
        assert!(index.contains("/x/y"));
        assert!(index.contains("/x/y/leaf"));
        assert!(index.contains("/x/z"));
        assert!(index.contains("/x/z/deep/leaf"));
        assert!(!index.contains("/x/other"));
    }

    #[test]
    fn range_index_exact_only_and_exact_root_do_not_match_descendants() {
        let exact_only = [DirtyRange {
            path: "/a/b".to_owned(),
            subtree: false,
            replacement: Replacement::ReExport { depth: Some(0) },
        }];
        let index = RangeIndex::new(&exact_only);
        assert!(!index.root_dirty);
        assert!(index.subtree_trie.is_empty());
        assert!(index.contains("/a/b"));
        assert!(!index.contains("/a"));
        assert!(!index.contains("/a/b/c"));

        let exact_root = [DirtyRange {
            path: "/".to_owned(),
            subtree: false,
            replacement: Replacement::ReExport { depth: Some(0) },
        }];
        let root_exact_index = RangeIndex::new(&exact_root);
        assert!(!root_exact_index.root_dirty);
        assert!(root_exact_index.contains("/"));
        assert!(!root_exact_index.contains("/a"));
    }

    #[test]
    fn range_index_handles_deep_10000_level_chain_linearly() {
        use std::fmt::Write as _;

        let mut deep_subtree = String::with_capacity(60_000);
        for level in 0..10_000 {
            let _ = write!(deep_subtree, "/n{level}");
        }
        let deep_descendant = format!("{deep_subtree}/leaf");
        let deep_sibling_miss = format!("{deep_subtree}_other/leaf");

        let ranges = [
            DirtyRange {
                path: deep_subtree.clone(),
                subtree: true,
                replacement: Replacement::Excise,
            },
            DirtyRange {
                path: "/exact/only".to_owned(),
                subtree: false,
                replacement: Replacement::ReExport { depth: Some(0) },
            },
        ];
        let index = RangeIndex::new(&ranges);

        // Measure actual trie work, independent of runner load. A descendant
        // must stop at the terminal node and a sibling at the first miss.
        assert_eq!(index.subtree_trie.nodes.len(), 10_001);
        for (path, expected) in [
            (&deep_subtree, true),
            (&deep_descendant, true),
            (&deep_sibling_miss, false),
        ] {
            let mut probes = 0;
            let mut bytes = 0;
            let found = index.contains_with_probe(path, |segment| {
                probes += 1;
                bytes += segment.len();
            });
            assert_eq!(found, expected);
            assert_eq!(probes, 10_000);
            assert!(bytes <= path.len());
        }
    }
}
