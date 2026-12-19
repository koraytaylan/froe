//! Revision differencing: what changed between two content states.
//!
//! `diff_revisions` compares the content tree at two revisions and
//! reports added, changed, and removed nodes and properties. Nodes are
//! compared by record identifier first — an unchanged subtree shares its
//! record and is skipped in one step — so the diff visits only the
//! divergent spine, exactly as Oak's stable-identifier diff does.

use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;

use crate::content::node::{ChildNodeEntry, NodeState, PropertyState, PropertyValues};
use crate::content::provider::SegmentProvider;
use crate::error::Result;
use crate::journal::{
    HeadSelection, JournalReader, JournalTipSelection, parse_record_identifier_text,
};
use crate::progress::{DiscardedProgress, ProgressObserver, Step, WorkUnit};
use crate::segment::record::RecordIdentifier;
use crate::store::{ArchiveSet, Repository};

/// The total node pairs one diff may visit. A depth bound alone cannot
/// stop corrupt records shaped as a wide DAG, whose distinct paths grow
/// exponentially while staying shallow; real diffs — even a whole-tree
/// diff across a compaction — stay far below this.
const MAXIMUM_DIFF_VISITS: u64 = 1_000_000_000;

/// How many node pairs the walk compares between progress reports.
const DIFF_VISIT_REPORT_STRIDE: u64 = 512;

/// A property-level change within a node.
#[derive(Debug, Clone, PartialEq)]
pub enum PropertyChange {
    /// A property present only in the newer state.
    Added(PropertyState),
    /// A property present only in the older state.
    Removed(PropertyState),
    /// A property whose value or type changed. The states carry the
    /// type as well as the values: a `String` retyped to a `Name`, or
    /// an empty `String[]` to an empty `Long[]`, changes no value bytes
    /// but is a change — the exported type column depends on it.
    Changed {
        /// The property in the older state.
        before: PropertyState,
        /// The property in the newer state.
        after: PropertyState,
    },
}

/// A node-level difference.
#[derive(Debug, Clone, PartialEq)]
pub enum NodeDifference {
    /// A node added in the newer state (its whole subtree is new).
    NodeAdded {
        /// The node's path.
        path: String,
    },
    /// A node removed in the newer state.
    NodeRemoved {
        /// The node's path.
        path: String,
    },
    /// A property change on an existing node.
    PropertyChanged {
        /// The node's path.
        path: String,
        /// The change.
        change: PropertyChange,
    },
}

/// A difference for consumers whose rows are identified by content path.
#[derive(Debug, Clone, PartialEq)]
pub enum PathDifference {
    /// A change at an unambiguous path.
    Node(NodeDifference),
    /// A changed group of same-name children. The path is their parent,
    /// whose whole subtree must be treated as changed. Node differences
    /// on the parent itself can precede this event.
    SubtreeChanged {
        /// The unambiguous path of the parent.
        path: String,
    },
}

/// Computes the differences between two revisions of the content tree
/// under `filter_path`. The revisions are record identifier strings in
/// either journal form (`<uuid>:<decimal>`) or diagnostic form
/// (`<uuid>.<hex8>`); `"head"` resolves to the newest journal revision.
pub fn diff_revisions(
    directory: &std::path::Path,
    before_revision: &str,
    after_revision: &str,
    filter_path: &str,
) -> Result<Vec<NodeDifference>> {
    diff_revisions_with_progress(
        directory,
        before_revision,
        after_revision,
        filter_path,
        &mut DiscardedProgress,
    )
}

/// Compares exactly like [`diff_revisions`], reporting the archive scan
/// and the comparison walk to `observer`.
pub fn diff_revisions_with_progress(
    directory: &std::path::Path,
    before_revision: &str,
    after_revision: &str,
    filter_path: &str,
    observer: &mut dyn ProgressObserver,
) -> Result<Vec<NodeDifference>> {
    let mut differences = Vec::new();
    diff_revisions_visiting(
        directory,
        before_revision,
        after_revision,
        filter_path,
        observer,
        &mut |difference| differences.push(difference),
    )?;
    Ok(differences)
}

/// Compares exactly like [`diff_revisions_with_progress`], handing each
/// difference to `emit` as the walk finds it instead of collecting them.
///
/// Prefer this wherever differences are folded into something smaller than
/// themselves. The collecting form holds the entire change set, and each
/// entry carries full before and after property state, so a diff against a
/// stale base — a refresh weeks behind, a repository-wide property rewrite —
/// buffers a result the caller was only going to reduce anyway.
pub fn diff_revisions_visiting(
    directory: &std::path::Path,
    before_revision: &str,
    after_revision: &str,
    filter_path: &str,
    observer: &mut dyn ProgressObserver,
    emit: &mut dyn FnMut(NodeDifference),
) -> Result<()> {
    diff_revisions_visiting_with_head(
        directory,
        before_revision,
        after_revision,
        filter_path,
        observer,
        emit,
    )?;
    Ok(())
}

/// The journal revision selected for a symbolic `head` argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedHead {
    /// The selected super-root record.
    pub record: RecordIdentifier,
    /// Newer journal revisions skipped because their segments were absent.
    pub missing_revisions: usize,
}

/// Streams differences as [`diff_revisions_visiting`] does and reports the
/// resolved journal head when either argument requested it.
pub fn diff_revisions_visiting_with_head(
    directory: &std::path::Path,
    before_revision: &str,
    after_revision: &str,
    filter_path: &str,
    observer: &mut dyn ProgressObserver,
    emit: &mut dyn FnMut(NodeDifference),
) -> Result<Option<ResolvedHead>> {
    let mut resolved = None;
    diff_revisions_visiting_with_selection(
        directory,
        before_revision,
        after_revision,
        filter_path,
        observer,
        &mut |selection| {
            resolved = selection.record.map(|record| ResolvedHead {
                record,
                missing_revisions: selection.missing_revisions,
            });
            Ok(())
        },
        emit,
    )?;
    Ok(resolved)
}

/// Inspect the selected symbolic head before any differences are emitted.
/// Returning an error from `inspect` cancels the comparison. Two explicit
/// record identifiers require no journal and never invoke `inspect`.
pub fn diff_revisions_visiting_with_selection(
    directory: &std::path::Path,
    before_revision: &str,
    after_revision: &str,
    filter_path: &str,
    observer: &mut dyn ProgressObserver,
    inspect: &mut dyn FnMut(HeadSelection) -> Result<()>,
    emit: &mut dyn FnMut(NodeDifference),
) -> Result<()> {
    diff_revisions_visiting_with_tip(
        directory,
        before_revision,
        after_revision,
        filter_path,
        observer,
        &mut |tip| inspect(tip.selection),
        emit,
    )
}

/// Streams differences as [`diff_revisions_visiting_with_selection`] does,
/// including the completeness of the symbolic head in the pinned snapshot.
pub fn diff_revisions_visiting_with_tip(
    directory: &std::path::Path,
    before_revision: &str,
    after_revision: &str,
    filter_path: &str,
    observer: &mut dyn ProgressObserver,
    inspect: &mut dyn FnMut(JournalTipSelection) -> Result<()>,
    emit: &mut dyn FnMut(NodeDifference),
) -> Result<()> {
    visit_revision_differences(
        directory,
        before_revision,
        after_revision,
        DiffScope {
            path: filter_path,
            depth_limit: None,
        },
        observer,
        inspect,
        &mut DiffVisitor::Nodes(emit),
    )
}

/// Compares two revisions for a consumer that resolves changes by path.
///
/// If a group of same-name children has different records in the two
/// revisions, this reports their parent as a subtree change and skips
/// differences beneath it. One lookup of a shared path cannot retrieve
/// every stored entry that a full traversal would visit.
pub fn diff_revisions_visiting_paths(
    directory: &std::path::Path,
    before_revision: &str,
    after_revision: &str,
    filter_path: &str,
    observer: &mut dyn ProgressObserver,
    emit: &mut dyn FnMut(PathDifference),
) -> Result<()> {
    diff_revisions_visiting_paths_with_depth_limit(
        directory,
        before_revision,
        after_revision,
        filter_path,
        None,
        observer,
        emit,
    )
}

/// Streams path differences within `depth_limit` levels of `filter_path`.
/// `Some(0)` compares the selected node alone, and `None` is unlimited.
/// At the limit, the walk compares properties without reading child maps.
/// An added node still represents the new subtree within the same limit.
pub fn diff_revisions_visiting_paths_with_depth_limit(
    directory: &std::path::Path,
    before_revision: &str,
    after_revision: &str,
    filter_path: &str,
    depth_limit: Option<usize>,
    observer: &mut dyn ProgressObserver,
    emit: &mut dyn FnMut(PathDifference),
) -> Result<()> {
    visit_revision_differences(
        directory,
        before_revision,
        after_revision,
        DiffScope {
            path: filter_path,
            depth_limit,
        },
        observer,
        &mut |_| Ok(()),
        &mut DiffVisitor::Paths(&mut |difference| {
            emit(difference);
            ControlFlow::Continue(())
        }),
    )?;
    Ok(())
}

enum DiffVisitor<'emit> {
    Nodes(&'emit mut dyn FnMut(NodeDifference)),
    Paths(&'emit mut dyn FnMut(PathDifference) -> ControlFlow<()>),
    Stopped,
}

impl DiffVisitor<'_> {
    fn emit_node(&mut self, difference: NodeDifference) {
        match self {
            Self::Nodes(emit) => emit(difference),
            Self::Paths(_) => self.emit_path(PathDifference::Node(difference)),
            Self::Stopped => {}
        }
    }

    fn emit_path(&mut self, difference: PathDifference) {
        if let Self::Paths(emit) = self
            && emit(difference).is_break()
        {
            *self = Self::Stopped;
        }
    }
}

#[derive(Clone, Copy)]
struct DiffScope<'path> {
    path: &'path str,
    depth_limit: Option<usize>,
}

fn visit_revision_differences(
    directory: &std::path::Path,
    before_revision: &str,
    after_revision: &str,
    scope: DiffScope<'_>,
    observer: &mut dyn ProgressObserver,
    inspect: &mut dyn FnMut(JournalTipSelection) -> Result<()>,
    visitor: &mut DiffVisitor<'_>,
) -> Result<()> {
    let archives =
        crate::store::open_regular_archives_no_follow_with_progress(directory, observer)?;
    let provider = ArchiveSet::new(archives);

    let mut journal_head = None;
    let before_head = resolve_revision(directory, before_revision, &provider, &mut journal_head)?;
    let after_head = resolve_revision(directory, after_revision, &provider, &mut journal_head)?;

    if let Some(selection) = journal_head {
        inspect(selection)?;
    }
    visit_differences(
        &provider,
        before_head,
        after_head,
        scope,
        InlineComparison::Content(&provider),
        observer,
        visitor,
    )
}

/// Visits changes from the explicit base revision to the head pinned by
/// `repository`, for an export identified by paths and a depth limit.
/// Inline binaries compare by exported length alone. External references
/// retain their full identifier. For byte-exact differences use
/// [`diff_revisions_visiting_paths_with_depth_limit`].
/// Open with [`Repository::open_regular_with_journal_limit`] to share its
/// verified archive mappings and caches without scanning the store again.
pub fn diff_export_paths(
    repository: &Repository,
    before: RecordIdentifier,
    path: &str,
    depth_limit: Option<usize>,
    emit: &mut dyn FnMut(PathDifference),
) -> Result<()> {
    diff_export_paths_until(repository, before, path, depth_limit, &mut |difference| {
        emit(difference);
        ControlFlow::Continue(())
    })
}

/// Like [`diff_export_paths`], but a caller that has decided to replace
/// the entire projection can stop at the first sufficient change.
/// After [`ControlFlow::Break`] the remaining subtrees are not checked.
pub fn diff_export_paths_until(
    repository: &Repository,
    before: RecordIdentifier,
    path: &str,
    depth_limit: Option<usize>,
    emit: &mut dyn FnMut(PathDifference) -> ControlFlow<()>,
) -> Result<()> {
    // A permissive open may have followed links. Retain the directory
    // diff's regular-file checks for these callers.
    let archives;
    let provider: &dyn SegmentProvider = if repository.require_regular_files {
        repository
    } else {
        archives = ArchiveSet::new(crate::store::open_regular_archives_no_follow_with_progress(
            repository.directory(),
            &mut DiscardedProgress,
        )?);
        &archives
    };
    visit_differences(
        provider,
        before,
        repository.head_record_identifier(),
        DiffScope { path, depth_limit },
        InlineComparison::Length,
        &mut DiscardedProgress,
        &mut DiffVisitor::Paths(emit),
    )
}

fn visit_differences(
    provider: &dyn SegmentProvider,
    before_head: RecordIdentifier,
    after_head: RecordIdentifier,
    scope: DiffScope<'_>,
    binaries: InlineComparison<'_>,
    observer: &mut dyn ProgressObserver,
    visitor: &mut DiffVisitor<'_>,
) -> Result<()> {
    let before_node = content_node_at(provider, before_head, scope.path)?;
    let after_node = content_node_at(provider, after_head, scope.path)?;

    let base_path = normalized_filter_path(scope.path);
    let mut visits = 0u64;
    crate::progress::observe(
        observer,
        &Step::new("comparing revisions", WorkUnit::Nodes),
        |observer| {
            let compared = diff_nodes(
                binaries,
                before_node.as_ref(),
                after_node.as_ref(),
                DiffScope {
                    path: &base_path,
                    depth_limit: scope.depth_limit,
                },
                visitor,
                &mut visits,
                observer,
            );
            // The stride suppressed the last partial batch; report the
            // exact number of pairs the walk reached, failure included.
            observer.step_advanced(visits);
            compared
        },
    )
}

/// Resolves a revision string to a head record identifier. `"head"`
/// rewinds past journal lines whose segment is missing, exactly like the
/// repository open — a syntactically valid line pointing at a lost
/// segment must not shadow the newest revision that actually resolves.
fn resolve_revision(
    directory: &std::path::Path,
    revision: &str,
    provider: &ArchiveSet,
    journal_head: &mut Option<JournalTipSelection>,
) -> Result<RecordIdentifier> {
    if revision.eq_ignore_ascii_case("head") {
        let tip = if let Some(tip) = *journal_head {
            tip
        } else {
            let (summary, selection, _) =
                JournalReader::open(&directory.join("journal.log"), true)?.select_head(
                    |record| provider.contains_segment(record.segment),
                    |_, _| {},
                )?;
            let tip = summary.tip_selection(selection);
            *journal_head = Some(tip);
            tip
        };
        return tip
            .selection
            .record
            .ok_or_else(|| crate::error::Error::InvalidFormat {
                details: "the journal has no resolvable head".to_owned(),
            });
    }
    parse_record_identifier_text(revision).ok_or_else(|| crate::error::Error::InvalidFormat {
        details: format!("{revision:?} is not a valid record identifier"),
    })
}

/// Navigates to `filter_path` under the content root of a super-root.
fn content_node_at<'provider>(
    provider: &'provider dyn SegmentProvider,
    head: RecordIdentifier,
    filter_path: &str,
) -> Result<Option<NodeState<'provider>>> {
    let super_root = NodeState::new(provider, head);
    let Some(mut current) = super_root.child_node("root")? else {
        return Ok(None);
    };
    for name in filter_path.split('/').filter(|segment| !segment.is_empty()) {
        match current.child_node(name)? {
            Some(child) => current = child,
            None => return Ok(None),
        }
    }
    Ok(Some(current))
}

/// Normalizes a filter path to a leading-slash form for reporting.
fn normalized_filter_path(path: &str) -> String {
    let segments: Vec<&str> = path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    if segments.is_empty() {
        String::new()
    } else {
        format!("/{}", segments.join("/"))
    }
}

/// One pair of records on the current path, so a self-referential graph is
/// refused exactly instead of walked until a work budget notices.
type PairOnPath = (Option<RecordIdentifier>, Option<RecordIdentifier>);

/// One unit of diff work.
enum DiffWork<'provider> {
    /// Compare this pair and schedule its children.
    Visit {
        before: Option<NodeState<'provider>>,
        after: Option<NodeState<'provider>>,
        // Siblings share the path buffer. Keep just the suffix and the
        // boundary to restore after visiting an earlier sibling's subtree.
        child: Option<(usize, String)>,
        remaining_depth: Option<usize>,
    },
    /// The pair's subtree finished; take it off the ancestor set.
    Leave(PairOnPath),
}

/// Charge skipped siblings in bulk while preserving progress at each
/// stride and rejecting a pathological graph at the same visit bound.
fn count_visits(visits: &mut u64, count: u64, observer: &mut dyn ProgressObserver) -> Result<()> {
    let end = (*visits + count).min(MAXIMUM_DIFF_VISITS + 1);
    let first = visits.next_multiple_of(DIFF_VISIT_REPORT_STRIDE);
    for completed in (first..end).step_by(DIFF_VISIT_REPORT_STRIDE as usize) {
        observer.step_advanced(completed);
    }
    *visits = end;
    if end > MAXIMUM_DIFF_VISITS {
        return Err(crate::error::Error::InvalidFormat {
            details: format!(
                "diff exceeds {MAXIMUM_DIFF_VISITS} visited nodes; \
                 the records probably form a pathological graph"
            ),
        });
    }
    Ok(())
}

/// Diffs two node states, passing differences to the visitor.
///
/// The walk carries its own stack on the heap so repository depth is
/// independent of the thread's call stack. A caller can choose a depth
/// limit to compare a projection of each revision.
fn diff_nodes<'provider>(
    binaries: InlineComparison<'_>,
    before: Option<&NodeState<'provider>>,
    after: Option<&NodeState<'provider>>,
    scope: DiffScope<'_>,
    visitor: &mut DiffVisitor<'_>,
    visits: &mut u64,
    observer: &mut dyn ProgressObserver,
) -> Result<()> {
    let mut ancestors: std::collections::HashSet<PairOnPath> = std::collections::HashSet::new();
    let mut path = scope.path.to_owned();
    let mut stack = vec![DiffWork::Visit {
        before: before.copied(),
        after: after.copied(),
        child: None,
        remaining_depth: scope.depth_limit,
    }];

    while let Some(work) = stack.pop() {
        if matches!(visitor, DiffVisitor::Stopped) {
            break;
        }
        let (before, after, remaining_depth) = match work {
            DiffWork::Leave(pair) => {
                ancestors.remove(&pair);
                continue;
            }
            DiffWork::Visit {
                before,
                after,
                child,
                remaining_depth,
            } => {
                if let Some((parent_len, name)) = child {
                    path.truncate(parent_len);
                    path.push('/');
                    path.push_str(&name);
                }
                (before, after, remaining_depth)
            }
        };
        count_visits(visits, 1, observer)?;
        match (before, after) {
            (None, None) => {}
            (None, Some(_)) => visitor.emit_node(NodeDifference::NodeAdded {
                path: display_path(&path),
            }),
            (Some(_), None) => visitor.emit_node(NodeDifference::NodeRemoved {
                path: display_path(&path),
            }),
            (Some(before_node), Some(after_node)) => {
                // Identical records mean an identical subtree — skip it whole.
                if before_node.record_identifier() == after_node.record_identifier() {
                    continue;
                }
                let pair = (
                    Some(before_node.record_identifier()),
                    Some(after_node.record_identifier()),
                );
                // A pair reachable from itself is corruption in one of the
                // two stores, refused at the records that close the cycle.
                if !ancestors.insert(pair) {
                    return Err(crate::error::Error::InvalidFormat {
                        details: format!(
                            "node records {} and {} are contained in their own subtree; \
                             the records form a cycle",
                            pair.0.expect("a matched pair"),
                            pair.1.expect("a matched pair"),
                        ),
                    });
                }
                diff_properties(
                    binaries,
                    &before_node,
                    &after_node,
                    &path,
                    &mut |difference| visitor.emit_node(difference),
                )?;
                if matches!(visitor, DiffVisitor::Stopped) {
                    break;
                }
                stack.push(DiffWork::Leave(pair));
                if remaining_depth == Some(0) {
                    continue;
                }
                let (skipped, children) = child_pairs_to_visit(
                    &before_node,
                    &after_node,
                    path.len(),
                    matches!(visitor, DiffVisitor::Paths(_)),
                    remaining_depth.map(|depth| depth - 1),
                )?;
                count_visits(visits, skipped as u64, observer)?;
                match children {
                    Some(children) => {
                        // Push in reverse so they are visited in storage order.
                        stack.extend(children.into_iter().rev());
                    }
                    None => {
                        visitor.emit_path(PathDifference::SubtreeChanged {
                            path: display_path(&path),
                        });
                    }
                }
            }
        }
    }
    Ok(())
}

/// Remove matching runs at the ends of the lists before indexing. An
/// insertion, deletion or replacement in a wide map often leaves just
/// one entry. Keep the full lists if a name straddles the cut: its exact
/// matches and storage order must be considered together.
fn changed_window<'a, 'p>(
    before: &'a [ChildNodeEntry<'p>],
    after: &'a [ChildNodeEntry<'p>],
) -> (&'a [ChildNodeEntry<'p>], &'a [ChildNodeEntry<'p>]) {
    let same = |(old, new): &(&ChildNodeEntry<'_>, &ChildNodeEntry<'_>)| {
        old.1.record_identifier() == new.1.record_identifier() && old.0 == new.0
    };
    let start = before.iter().zip(after).take_while(same).count();
    let tail = before[start..]
        .iter()
        .rev()
        .zip(after[start..].iter().rev())
        .take_while(same)
        .count();
    let old = &before[start..before.len() - tail];
    let new = &after[start..after.len() - tail];
    if old.is_empty() && new.is_empty() {
        return (old, new);
    }
    // Only build this extra index if it is smaller than what it saves.
    if old.len() + new.len() >= start + tail {
        return (before, after);
    }
    let names: HashSet<_> = old
        .iter()
        .chain(new)
        .map(|(name, _)| name.as_str())
        .collect();
    if before[..start]
        .iter()
        .chain(&before[before.len() - tail..])
        .any(|(name, _)| names.contains(name.as_str()))
    {
        return (before, after);
    }
    (old, new)
}

/// Match occurrences in storage order, first by name and record, then
/// by name alone. Link equal keys by index instead of allocating a vector
/// per name. The two passes never hold both indexes at once.
fn pair_children<'a, 'p>(
    before: &'a [ChildNodeEntry<'p>],
    after: &'a [ChildNodeEntry<'p>],
    paired: &mut [Option<usize>],
    used: &mut [bool],
    exact: bool,
) {
    let key = |entry: &'a ChildNodeEntry<'p>| {
        (entry.0.as_str(), exact.then(|| entry.1.record_identifier()))
    };
    let mut heads = HashMap::new();
    let mut next = vec![None; before.len()];
    for (i, entry) in before.iter().enumerate().rev() {
        if !used[i] {
            next[i] = heads.insert(key(entry), i);
        }
    }
    for (entry, pair) in after.iter().zip(paired) {
        if pair.is_none()
            && let Some(i) = heads.remove(&key(entry))
        {
            *pair = Some(i);
            used[i] = true;
            if let Some(j) = next[i] {
                heads.insert(key(entry), j);
            }
        }
    }
}

/// The first result counts record-identical children, charged to the
/// visit budget without creating paths or work items. The remaining work
/// follows after's storage order, then removals in before's order.
/// If a changed name occurs more than once on either side, path-based
/// consumers must replace the parent instead.
fn child_pairs_to_visit<'provider>(
    before: &NodeState<'provider>,
    after: &NodeState<'provider>,
    parent_len: usize,
    require_unique_paths: bool,
    remaining_depth: Option<usize>,
) -> Result<(usize, Option<Vec<DiffWork<'provider>>>)> {
    let before_children = before.child_node_entries()?;
    let after_children = after.child_node_entries()?;
    let (old, new) = changed_window(&before_children, &after_children);
    let mut skipped = before_children.len() - old.len();
    let mut paired = vec![None; new.len()];
    let mut used = vec![false; old.len()];
    pair_children(old, new, &mut paired, &mut used, true);
    let exact = paired.iter().flatten().count();
    skipped += exact;
    if exact < old.len().min(new.len()) {
        pair_children(old, new, &mut paired, &mut used, false);
    }

    let mut seen = HashMap::new();
    let mut ambiguous_change = |name, changed| {
        use std::collections::hash_map::Entry;
        if !require_unique_paths || (old.len() <= 1 && new.len() <= 1) {
            return false;
        }
        match seen.entry(name) {
            Entry::Occupied(previous) => changed || *previous.get(),
            Entry::Vacant(entry) => {
                entry.insert(changed);
                false
            }
        }
    };
    let mut pairs = Vec::new();
    for ((name, after_child), position) in new.iter().zip(paired) {
        let before = position.map(|i| old[i].1);
        let changed =
            before.is_none_or(|node| node.record_identifier() != after_child.record_identifier());
        if ambiguous_change(name.as_str(), changed) {
            return Ok((skipped, None));
        }
        if changed {
            pairs.push(DiffWork::Visit {
                before,
                after: Some(*after_child),
                child: Some((parent_len, name.clone())),
                remaining_depth,
            });
        }
    }
    for ((name, before_child), matched) in old.iter().zip(used) {
        if !matched {
            if ambiguous_change(name.as_str(), true) {
                return Ok((skipped, None));
            }
            pairs.push(DiffWork::Visit {
                before: Some(*before_child),
                after: None,
                child: Some((parent_len, name.clone())),
                remaining_depth,
            });
        }
    }
    Ok((skipped, Some(pairs)))
}

/// Only a byte-exact diff needs access to the binary payload.
#[derive(Clone, Copy)]
enum InlineComparison<'a> {
    Content(&'a dyn SegmentProvider),
    Length,
}

/// Diffs the properties of two nodes.
fn diff_properties(
    binaries: InlineComparison<'_>,
    before: &NodeState<'_>,
    after: &NodeState<'_>,
    path: &str,
    emit: &mut dyn FnMut(NodeDifference),
) -> Result<()> {
    let before_properties = before.properties()?;
    let after_properties = after.properties()?;
    // Pair occurrences in storage order. Decoded names can repeat, so each
    // old property must be consumed at most once. Link equal names by index
    // to avoid allocating a separate vector for every unique property.
    let mut first = std::collections::HashMap::with_capacity(before_properties.len());
    let mut next = vec![None; before_properties.len()];
    for (index, property) in before_properties.iter().enumerate().rev() {
        next[index] = first.insert(property.name.as_str(), index);
    }

    let mut matched = vec![false; before_properties.len()];
    for after_property in &after_properties {
        let name = after_property.name.as_str();
        let previous = first.remove(name).map(|index| {
            matched[index] = true;
            if let Some(following) = next[index] {
                first.insert(name, following);
            }
            &before_properties[index]
        });
        match previous {
            None => emit(NodeDifference::PropertyChanged {
                path: display_path(path),
                change: PropertyChange::Added(after_property.clone()),
            }),
            Some(before_property)
                if before_property.property_type != after_property.property_type
                    || !property_values_equal(
                        binaries,
                        &before_property.values,
                        &after_property.values,
                    )? =>
            {
                emit(NodeDifference::PropertyChanged {
                    path: display_path(path),
                    change: PropertyChange::Changed {
                        before: before_property.clone(),
                        after: after_property.clone(),
                    },
                });
            }
            Some(_) => {}
        }
    }
    for (before_property, paired) in before_properties.into_iter().zip(matched) {
        if !paired {
            emit(NodeDifference::PropertyChanged {
                path: display_path(path),
                change: PropertyChange::Removed(before_property),
            });
        }
    }
    Ok(())
}

/// Compare in storage order, applying the same binary policy to each
/// element of a multi-valued property as to a single-valued property.
fn property_values_equal(
    binaries: InlineComparison<'_>,
    before: &PropertyValues,
    after: &PropertyValues,
) -> Result<bool> {
    match (before, after) {
        (PropertyValues::Single(before_value), PropertyValues::Single(after_value)) => {
            property_value_equal(binaries, before_value, after_value)
        }
        (PropertyValues::Multiple(before_values), PropertyValues::Multiple(after_values)) => {
            if before_values.len() != after_values.len() {
                return Ok(false);
            }
            for (before_value, after_value) in before_values.iter().zip(after_values) {
                if !property_value_equal(binaries, before_value, after_value)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}

/// Whether two values are equal for this comparison.
fn property_value_equal(
    binaries: InlineComparison<'_>,
    before: &crate::content::property::PropertyValue,
    after: &crate::content::property::PropertyValue,
) -> Result<bool> {
    use crate::content::property::PropertyValue;
    use crate::content::value::BinaryValue;
    if let (
        PropertyValue::Binary(BinaryValue::Inline {
            length: before_length,
            record_identifier: before_record,
        }),
        PropertyValue::Binary(BinaryValue::Inline {
            length: after_length,
            record_identifier: after_record,
        }),
    ) = (before, after)
    {
        if before_length != after_length {
            return Ok(false);
        }
        let InlineComparison::Content(provider) = binaries else {
            return Ok(true);
        };
        return crate::content::value::inline_binary_contents_equal(
            provider,
            *before_record,
            *after_record,
            *before_length,
        );
    }
    // Doubles compare like Java's Double.equals — by bits, so NaN equals
    // NaN and -0.0 differs from 0.0 — where the derived f64 equality
    // would report a NaN property as perpetually changed and a sign flip
    // of zero as unchanged.
    if let (PropertyValue::Double(before_value), PropertyValue::Double(after_value)) =
        (before, after)
    {
        return Ok(
            double_bits_for_equality(*before_value) == double_bits_for_equality(*after_value)
        );
    }
    Ok(before == after)
}

/// The bit pattern Java's `Double.equals` compares: `doubleToLongBits`,
/// which collapses every NaN payload to the canonical quiet NaN. Stored
/// text can only ever parse to the canonical NaN, but exactness costs
/// nothing.
fn double_bits_for_equality(value: f64) -> u64 {
    if value.is_nan() {
        0x7FF8_0000_0000_0000
    } else {
        value.to_bits()
    }
}

/// Renders a path, using `/` for the empty root path.
fn display_path(path: &str) -> String {
    if path.is_empty() {
        "/".to_owned()
    } else {
        path.to_owned()
    }
}

#[cfg(test)]
#[path = "diff_tests.rs"]
mod tests;
