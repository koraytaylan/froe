//! Oak's synchronous `IndexUpdate` inside one commit, as
//! `docs/analysis/write-index-lifecycle.md` specifies it: the definitions
//! the commit judges, at every owner its diff enters (§1.3, §4), by the
//! per-definition procedure S1–S9 (§2); the rebuilds a new or flagged
//! definition earns (§2.5, §3); the incremental maintenance of every other
//! selected definition (§6, and `write-content-edits.md` §3.6, §4); the
//! disabler (§5); and the commits Oak cannot make (§8), refused before the
//! head moves and named by the exception Oak throws.
//!
//! Every editor reads `after` — the state the earlier hooks produced — and
//! every write goes to an overlay over it, so no editor sees another's
//! writes or `IndexUpdate`'s own definition rewrites (§2.2, invariant 2).
//! Owners are visited root first, then in path order; within an owner the
//! definitions are judged in the stored order of its `oak:index` (§2.6),
//! and a disabler's rewrite is seen by every definition judged after it.
//!
//! The submodules, in the order a commit reaches them:
//!
//! * [`lifecycle`] — S1–S9 and the definition rewrites (§2, §2.4, §2.5);
//! * [`providers`] — the editors each `type` gets at S6 (§2.3);
//! * [`disabler`] — `supersedes` (§5);
//! * [`rebuild`] — the owner-scoped rebuild (§2.5, §9 item 1);
//! * [`property`], [`references`], [`counter`], [`hybrid`] — incremental
//!   maintenance per provider (§6), over [`storage`]'s strategies;
//! * [`fulltext`] — a Lucene definition without `async`, rebuilt whole by
//!   plan 0010's reindex (§6.6, the user's decision on question 1), with
//!   [`old_format`] writing the rules Oak synthesizes for one without
//!   `indexRules`.

mod counter;
mod disabler;
mod fulltext;
mod fulltext_incremental;
mod fulltext_reindex;
mod hybrid;
mod indexed_nodes;
mod lifecycle;
mod node_text;
pub(crate) mod old_format;
mod property;
mod providers;
mod rebuild;
mod references;
mod storage;
mod suggest_maintenance;

#[cfg(test)]
mod data_store_lucene_tests;
#[cfg(test)]
mod definition_settings_tests;
#[cfg(test)]
mod document_order_tests;
#[cfg(test)]
mod editor_paths_tests;
#[cfg(test)]
mod hybrid_aggregate_tests;
#[cfg(test)]
mod incremental_lucene_tests;
#[cfg(test)]
mod lifecycle_failure_tests;
#[cfg(test)]
mod lifecycle_lucene_tests;
#[cfg(test)]
mod lifecycle_tests;
#[cfg(test)]
mod old_format_tests;
#[cfg(test)]
mod sync_lucene_binary_tests;
#[cfg(test)]
mod term_lookup_tests;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use crate::content::node::NodeState;
use crate::content::provider::SegmentProvider;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::changes::{NodeChange, for_each_node_change};
use crate::writer::content_edit::model::ContentPath;
use crate::writer::content_edit::problem::{EditError, EditResult};
use crate::writer::content_edit::session::values::SessionValues;
use crate::writer::content_edit::snapshot::node_at;
use crate::writer::content_edit::tree::{ContentChange, EditTree};
use crate::writer::record_writer::{RecordWriter, SegmentSink};

pub use storage::IndexEntry;

/// Opens a writer whose records the provider reads once it is finished.
pub(crate) type NewWriter<'open, Sink> =
    dyn FnMut() -> crate::error::Result<RecordWriter<Sink>> + 'open;

/// What the batch does to one maintained definition.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DefinitionDelta {
    /// The definition's path.
    pub path: String,
    /// Entries removed, as `(key, path)`.
    pub removed: Vec<IndexEntry>,
    /// Entries added, as `(key, path)`.
    pub added: Vec<IndexEntry>,
}

/// A definition the commit rebuilt from its owner's whole subtree, which
/// is a traversal of that subtree — of the whole repository for a
/// root-owned definition — exactly as Oak's own commit makes it
/// (`write-index-lifecycle.md`, question 4).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RebuiltIndex {
    /// The definition's path.
    pub path: String,
    /// The node whose subtree was traversed.
    pub owner: String,
    /// The nodes the traversal entered.
    pub nodes_visited: u64,
    /// The entries (documents, for Lucene; credited nodes, for a counter)
    /// the rebuild wrote.
    pub entries: u64,
}

/// Something `IndexUpdate` wrote into a definition: a reindex flag, a lane
/// switch, the disabler's flag or its effect, a drawn seed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DefinitionAction {
    /// The definition written.
    pub path: String,
    /// What was written, and why.
    pub action: String,
}

/// What the index stage did and left to others.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IndexReport {
    /// The synchronous definitions maintained, with their entry deltas.
    pub maintained: Vec<DefinitionDelta>,
    /// The asynchronous definitions that will catch up on their lane, with
    /// the lane's name.
    pub on_lane: Vec<(String, String)>,
    /// Selected definitions Oak skips (`corrupt`, `disabled`, `ordered`,
    /// an editor that could not be built).
    pub skipped: Vec<String>,
    /// The definitions rebuilt inside the commit.
    pub rebuilt: Vec<RebuiltIndex>,
    /// What `IndexUpdate` wrote into definitions.
    pub actions: Vec<DefinitionAction>,
    /// The Lucene index files written through the data store, in write
    /// order; the commit moves them to its binaries, after its content's.
    pub blobs: Vec<crate::writer::content_edit::WrittenBinary>,
}

/// One node the commit's diff enters whose `oak:index` holds definitions:
/// the definitions' owner (§1.3).
pub(super) struct Owner<'provider> {
    /// The owner's path.
    path: ContentPath,
    /// The owner in the commit's base; `None` when the diff enters it as
    /// an addition (`before = MISSING_NODE`, §4.4).
    before: Option<NodeState<'provider>>,
    /// The owner in `after`.
    after: NodeState<'provider>,
}

impl Owner<'_> {
    /// `getIndexPath`: the definition's absolute path.
    fn index_path(&self, name: &str) -> String {
        if self.path.is_root() {
            format!("/oak:index/{name}")
        } else {
            format!("{}/oak:index/{name}", self.path.as_str())
        }
    }

    /// The definition's path below the content root, as overlay segments.
    fn definition_segments(&self, name: &str) -> Vec<String> {
        self.path
            .segments()
            .map(str::to_owned)
            .chain(["oak:index".to_owned(), name.to_owned()])
            .collect()
    }

    /// The owner-relative path every editor at this owner computes, with
    /// its leading `/` (§4.1); `None` outside the owner's subtree.
    fn relative(&self, path: &ContentPath) -> Option<String> {
        if !path.is_same_or_descendant_of(&self.path) {
            return None;
        }
        if self.path.is_root() {
            return Some(path.as_str().to_owned());
        }
        let below = &path.as_str()[self.path.as_str().len()..];
        Some(if below.is_empty() {
            "/".to_owned()
        } else {
            below.to_owned()
        })
    }

    /// The absolute content path of an owner-relative one.
    fn absolute(&self, relative: &str) -> String {
        match (self.path.is_root(), relative) {
            (true, _) => relative.to_owned(),
            (false, "/") => self.path.as_str().to_owned(),
            (false, _) => format!("{}{relative}", self.path.as_str()),
        }
    }
}

/// The commit, as `IndexUpdate` sees it.
pub(super) struct Commit<'provider> {
    provider: &'provider dyn SegmentProvider,
    /// The content root of the commit's base.
    before_root: NodeState<'provider>,
    /// The content root the earlier hooks produced: `after`.
    after_root: NodeState<'provider>,
    /// Every visible node the diff reports, parents first.
    changes: Vec<NodeChange<'provider>>,
}

/// The cycle's mutable state across owners.
pub(super) struct Cycle<'commit, 'provider> {
    commit: &'commit Commit<'provider>,
    /// The overlay every write goes to.
    tree: EditTree<'provider>,
    /// The session's clock and the log of drawn values.
    values: &'commit mut SessionValues,
    /// What the disabler wrote, by definition path, which every definition
    /// judged later reads (§2.6).
    overrides: BTreeMap<String, disabler::Override>,
    report: IndexReport,
}

/// A failure of Oak's commit inside `IndexUpdate`: the unchecked exception
/// Oak throws (§8), named.
fn oak_failure(path: &str, exception: &str, details: impl std::fmt::Display) -> EditError {
    EditError::rule("IndexUpdate", path, format!("{exception}: {details}"))
}

/// A refusal froe raises where it does not reproduce what Oak would do.
fn refusal(rule: &'static str, path: &str, details: impl Into<String>) -> EditError {
    EditError::rule(rule, path, details)
}

/// The owners the diff enters, root first: the root, every ancestor of a
/// change, every node a change leaves in place or adds — each that holds
/// an `oak:index` in `after`.
fn entered_owners<'provider>(commit: &Commit<'provider>) -> EditResult<Vec<Owner<'provider>>> {
    let mut entered: BTreeMap<String, Option<NodeState<'provider>>> = BTreeMap::new();
    entered.insert("/".to_owned(), Some(commit.after_root));
    for change in &commit.changes {
        let mut parent = change.path.parent();
        while let Some(path) = parent {
            parent = path.parent();
            entered.entry(path.as_str().to_owned()).or_insert(None);
        }
        if let Some(after) = change.after {
            entered.insert(change.path.as_str().to_owned(), Some(after));
        }
    }
    let mut owners = Vec::new();
    for (path, after) in entered {
        let path = ContentPath::parse(&path).unwrap_or_else(|_| ContentPath::root());
        let after = match after {
            Some(after) => Some(after),
            None => node_at(commit.after_root, &path)?,
        };
        let Some(after) = after else {
            continue;
        };
        if after.child_node("oak:index")?.is_none() {
            continue;
        }
        let before = node_at(commit.before_root, &path)?;
        owners.push(Owner {
            path,
            before,
            after,
        });
    }
    Ok(owners)
}

/// Runs the synchronous index cycle of one commit — from the super-root
/// `head` to the content root `after_root` the earlier hooks wrote, over
/// `changes` — entering its writes into an overlay over `after_root`.
/// Whole rebuilt storage subtrees are written through writers `new_writer`
/// opens, each finished before its records are grafted in, so the overlay
/// can read and edit them.
pub(crate) fn maintain<'provider, Sink: SegmentSink>(
    provider: &'provider dyn SegmentProvider,
    head: RecordIdentifier,
    after_root: RecordIdentifier,
    changes: &[ContentChange],
    values: &mut SessionValues,
    new_writer: &mut NewWriter<'_, Sink>,
) -> EditResult<(EditTree<'provider>, IndexReport)> {
    let before_root = NodeState::new(provider, head)
        .child_node("root")?
        .ok_or_else(|| crate::error::Error::InvalidFormat {
            details: "the super-root has no \"root\" child node".to_owned(),
        })?;
    let mut visible = Vec::new();
    for_each_node_change(provider, changes, |change: NodeChange<'provider>| {
        if !change.is_hidden() {
            visible.push(change);
        }
        Ok::<(), EditError>(())
    })?;
    let commit = Commit {
        provider,
        before_root,
        after_root: NodeState::new(provider, after_root),
        changes: visible,
    };
    let mut tree = EditTree::over_root(provider, head, after_root)?;
    // The storage strategies draw their approximate counters through the
    // overlay's session, which shares the batch's generator and pins; what
    // it records is folded back below.
    tree.set_session_values(values.sharing());
    let mut cycle = Cycle {
        commit: &commit,
        tree,
        values,
        overrides: BTreeMap::new(),
        report: IndexReport::default(),
    };
    for owner in entered_owners(&commit)? {
        let judgements = lifecycle::judge_owner(&mut cycle, &owner, new_writer)?;
        for judgement in judgements.iter().filter(|judgement| judgement.reindex) {
            rebuild::rebuild(&mut cycle, new_writer, &owner, judgement)?;
        }
        let incremental: Vec<&lifecycle::Judgement<'provider>> = judgements
            .iter()
            .filter(|judgement| !judgement.reindex)
            .collect();
        maintain_incrementally(&mut cycle, new_writer, &owner, &incremental)?;
    }
    let drawn = cycle.tree.session_values().take_log();
    cycle.values.extend_log(drawn);
    let mut report = cycle.report;
    report.on_lane.sort();
    report.on_lane.dedup();
    report.skipped.sort();
    report.skipped.dedup();
    Ok((cycle.tree, report))
}

/// One selected definition's incremental editor at an owner.
enum Incremental<'judged, 'provider> {
    Property(property::PropertyMaintenance<'judged, 'provider>),
    Reference(references::ReferenceMaintenance<'judged, 'provider>),
    Counter(counter::CounterMaintenance<'judged, 'provider>),
    Hybrid(hybrid::HybridMaintenance<'judged, 'provider>),
    Fulltext(fulltext::FulltextMaintenance<'judged, 'provider>),
}

/// `enter`, the diff below the owner, and `leave`, for every incremental
/// editor at `owner` (§2.7).
fn maintain_incrementally<'provider, Sink: SegmentSink>(
    cycle: &mut Cycle<'_, 'provider>,
    new_writer: &mut NewWriter<'_, Sink>,
    owner: &Owner<'provider>,
    judgements: &[&lifecycle::Judgement<'provider>],
) -> EditResult<()> {
    let mut editors = Vec::with_capacity(judgements.len());
    for judgement in judgements {
        editors.push(match &judgement.editor {
            providers::Editor::Property(editor) => {
                Incremental::Property(property::PropertyMaintenance::new(judgement, editor, owner))
            }
            providers::Editor::Reference => {
                Incremental::Reference(references::ReferenceMaintenance::new(judgement, owner)?)
            }
            providers::Editor::Counter { seed, resolution } => Incremental::Counter(
                counter::CounterMaintenance::new(judgement, *seed, *resolution),
            ),
            providers::Editor::Hybrid(editor) => {
                Incremental::Hybrid(hybrid::HybridMaintenance::enter(judgement, editor, owner)?)
            }
            providers::Editor::SyncFulltext(editor) => {
                Incremental::Fulltext(fulltext::FulltextMaintenance::new(judgement, editor))
            }
        });
    }
    if editors.is_empty() {
        return Ok(());
    }
    let commit = cycle.commit;
    for change in &commit.changes {
        let Some(relative) = owner.relative(&change.path) else {
            continue;
        };
        for editor in &mut editors {
            match editor {
                Incremental::Property(editor) => editor.node_changed(cycle, change, &relative)?,
                Incremental::Reference(editor) => editor.node_changed(change, &relative)?,
                Incremental::Counter(editor) => editor.node_changed(change, &relative),
                Incremental::Hybrid(editor) => editor.node_changed(cycle, change, &relative)?,
                Incremental::Fulltext(editor) => editor.node_changed(change, &relative),
            }
        }
    }
    for editor in editors {
        match editor {
            Incremental::Property(editor) => editor.leave(cycle)?,
            Incremental::Reference(editor) => editor.leave(cycle)?,
            Incremental::Counter(editor) => editor.leave(cycle)?,
            Incremental::Hybrid(editor) => editor.leave(cycle)?,
            Incremental::Fulltext(editor) => editor.leave(cycle, new_writer, owner)?,
        }
    }
    Ok(())
}

/// Sets (`Some`) or removes (`None`) a property of the overlay node at
/// `segments`, creating nothing.
fn write_property(
    tree: &mut EditTree<'_>,
    segments: &[String],
    name: &str,
    value: Option<crate::writer::content_edit::model::TypedProperty>,
) -> EditResult<()> {
    let segments: Vec<&str> = segments.iter().map(String::as_str).collect();
    let provider = tree.provider();
    if let Some(node) = tree.node_at_segments(&segments, false)? {
        crate::writer::content_edit::tree::set_property(provider, node, name, value)?;
    }
    Ok(())
}

/// Records what `IndexUpdate` wrote into a definition.
fn record_action(cycle: &mut Cycle<'_, '_>, path: &str, action: impl Into<String>) {
    cycle.report.actions.push(DefinitionAction {
        path: path.to_owned(),
        action: action.into(),
    });
}

/// The delta entry for a definition, created on first use.
fn delta_for<'report>(
    report: &'report mut IndexReport,
    path: &str,
) -> &'report mut DefinitionDelta {
    let found = report
        .maintained
        .iter()
        .position(|delta| delta.path == path);
    let position = found.unwrap_or_else(|| {
        report.maintained.push(DefinitionDelta {
            path: path.to_owned(),
            ..DefinitionDelta::default()
        });
        report.maintained.len() - 1
    });
    &mut report.maintained[position]
}
