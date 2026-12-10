//! `:status/indexedNodes` on an incremental commit of a synchronous Lucene
//! definition: the number of documents **this commit** gave the writer,
//! not the index's document count.
//!
//! `FulltextIndexEditorContext` starts `indexedNodes` at zero for each
//! editor, `FulltextIndexEditor.leave` increments it once per
//! `addOrUpdate` that returned `true`, and `closeWriter` stores it
//! (`oak-search` 1.90.0). `leave` calls `addOrUpdate` at a node whose
//! editor saw it arrive (`!before.exists()`) or set `propertiesChanged`:
//! through `markPropertyChanged`, for an added, changed or removed property
//! the node's rule `isIndexed` (a rule applies only where the path filter
//! includes the node), or through an aggregate matcher's `markRootDirty`,
//! which a descendant where an include ended raises for its root when a
//! changed property's name is one the include `aggregatesProperty`.
//! `addOrUpdate` returns `true` when `makeDocument` returns a document
//! whose inversion does not throw an `IllegalArgumentException`.
//!
//! Such a document still reaches the writer, which keeps it deleted, and
//! `updateDocument` never applies its delete term, so the document an
//! earlier commit wrote for the path stays live (checked in the image:
//! `m:old` still matches after the failed update). The incremental session
//! replays exactly that; any other exception fails the commit.
//!
//! The walk is Oak's: hidden nodes and properties are invisible
//! (`VisibleEditor`), an editor exists where [`Walk`] says one does — a
//! removed node only while an aggregate matcher survives into it, and
//! there `makeDocument` reads `MISSING_NODE`.

use std::collections::{BTreeMap, BTreeSet};

use crate::content::node::{NodeState, PropertyState};
use crate::index::lucene::documents::document_maker::{DocumentMaker, inversion_failure};
use crate::index::lucene::documents::facets::FacetDimension;
use crate::index::lucene::documents::rules::IndexingRules;
use crate::index::lucene::incremental::WriterCall;
use crate::index::lucene::writer::first_inversion_failure;
use crate::index::path_filter::PathFilter;
use crate::index::path_filter::PathVerdict;
use crate::writer::content_edit::changes::NodeChange;
use crate::writer::content_edit::problem::{EditError, EditResult};

use crate::writer::record_writer::{ChildNodesToWrite, SegmentSink};

use super::hybrid::aggregates::Walk;
use super::providers::index_failure;
use super::{Cycle, NewWriter, Owner};

/// The maker's or the writer's failure, as the commit meets it.
fn store_failure(index_path: &str, error: crate::index::IndexError) -> EditError {
    super::fulltext::sync_lucene_failure(
        index_path,
        crate::writer::index::property_collector::index_error_to_store_error(error),
    )
}

/// One node the commit reported below the owner, outside its `oak:index`.
struct Reported<'provider> {
    before: Option<NodeState<'provider>>,
    after: Option<NodeState<'provider>>,
}

/// The nodes one synchronous definition's editor saw change.
#[derive(Default)]
pub(super) struct IndexedNodes<'provider> {
    reported: BTreeMap<String, Reported<'provider>>,
}

impl<'provider> IndexedNodes<'provider> {
    /// Records a reported node by its owner-relative path.
    pub(super) fn node_changed(&mut self, change: &NodeChange<'provider>, relative: &str) {
        if change.is_hidden() {
            return;
        }
        self.reported.insert(
            relative.to_owned(),
            Reported {
                before: change.before,
                after: change.after,
            },
        );
    }

    /// The calls Oak's editor makes on its writer for this commit, in the
    /// editor's order, and the count `closeWriter` writes.
    pub(super) fn plan<Sink: SegmentSink>(
        &self,
        cycle: &Cycle<'_, 'provider>,
        new_writer: &mut NewWriter<'_, Sink>,
        owner: &Owner<'provider>,
        subject: Subject<'_>,
        maker: &DocumentMaker<'_>,
    ) -> EditResult<WritePlan> {
        let Subject {
            rules,
            path_filter,
            index_path,
        } = subject;
        let commit = cycle.commit;
        let mut walk = Walk::new(rules, path_filter, index_path, &owner.path);
        let mut changed: BTreeMap<String, Vec<PropertyState>> = BTreeMap::new();
        let mut dirty_roots: BTreeSet<String> = BTreeSet::new();
        for (relative, reported) in &self.reported {
            let Some(level) = walk.level(commit.before_root, commit.after_root, relative)? else {
                continue;
            };
            let names = changed_property_names(reported)?;
            for matcher in &level.matched {
                for name in &names {
                    if matcher.aggregates_property(name, index_path)? {
                        dirty_roots.insert(matcher.root.to_string());
                        break;
                    }
                }
            }
            let Some(rule) = level.rule else {
                continue;
            };
            let mut properties_changed = false;
            for name in &names {
                properties_changed |= rule
                    .config_of(name)
                    .map_err(|error| index_failure(index_path, &error))?
                    .is_some();
            }
            if properties_changed || reported.before.is_none() {
                changed.insert(relative.clone(), modified_properties(reported, &names)?);
            }
        }
        for root in dirty_roots {
            if let std::collections::btree_map::Entry::Vacant(slot) = changed.entry(root) {
                let modified = match self.reported.get(slot.key()) {
                    Some(reported) => {
                        modified_properties(reported, &changed_property_names(reported)?)?
                    }
                    None => Vec::new(),
                };
                slot.insert(modified);
            }
        }
        let mut missing = None;
        let mut plan = WritePlan::default();
        let mut events: Vec<(EventKey, WriterCall)> = Vec::new();
        for (relative, modified) in changed {
            let Some(level) = walk.level(commit.before_root, commit.after_root, &relative)? else {
                continue;
            };
            let Some(rule) = level.rule else {
                continue;
            };
            // `FulltextIndexEditor`'s root editor has the path `/`: every
            // path it hands the maker and the writer is relative to the
            // definition's owner, so a nested definition's `:path` is the
            // node's path below that owner (`write-index-lifecycle.md`
            // §4.1, invariant 3).
            let path = relative.clone();
            let before = node_at(commit.before_root, owner, &relative)?;
            let after = node_at(commit.after_root, owner, &relative)?;
            let node = match after {
                Some(node) => node,
                None => *missing.get_or_insert(missing_node(commit.provider, new_writer)?),
            };
            // The maker's failure is the writer's, as the rebuild meets it.
            let made = maker
                .make_for_editor(&node, &path, &rule, before.is_some(), &modified)
                .map_err(|error| store_failure(index_path, error))?;
            if let Some(made) = made {
                // A document whose inversion throws an
                // `IllegalArgumentException` reaches the writer, which keeps
                // it deleted and never applies its delete term — the path's
                // earlier document stays live — and the editor logs it and
                // does not count it. Any other exception fails the commit.
                if let Some(failure) = first_inversion_failure(&made.document)
                    && let Some(error) = inversion_failure(&path, &failure)
                {
                    return Err(store_failure(index_path, error));
                }
                plan.indexed += 1;
                for dimension in made.facet_dimensions {
                    match plan
                        .facet_dimensions
                        .iter_mut()
                        .find(|seen| seen.name == dimension.name)
                    {
                        Some(seen) => seen.multi_valued |= dimension.multi_valued,
                        None => plan.facet_dimensions.push(dimension),
                    }
                }
                // `DefaultIndexWriter.updateDocument`: a path-only document
                // under a `valueRegex` deletes the path's term instead.
                let call = if maker.path_only_under_value_regex(&made.document) {
                    WriterCall::DeleteTerm { path }
                } else {
                    WriterCall::Update {
                        path,
                        document: made.document,
                    }
                };
                events.push((EventKey::of(&relative, Moment::Leave), call));
            }
        }
        self.deletes(cycle, owner, path_filter, &mut walk, &mut events)?;
        events.sort_by(|left, right| left.0.cmp(&right.0));
        plan.calls = events.into_iter().map(|(_, call)| call).collect();
        Ok(plan)
    }

    /// `childNodeDeleted`: the root of each removed subtree whose parent
    /// still has an editor and whose own path the filter does not exclude
    /// deletes its documents, the moment the diff reaches it.
    fn deletes(
        &self,
        cycle: &Cycle<'_, 'provider>,
        owner: &Owner<'provider>,
        path_filter: &PathFilter,
        walk: &mut Walk<'_>,
        events: &mut Vec<(EventKey, WriterCall)>,
    ) -> EditResult<()> {
        let commit = cycle.commit;
        for (relative, reported) in &self.reported {
            if reported.after.is_some() || reported.before.is_none() {
                continue;
            }
            let Some(at) = relative.rfind('/') else {
                continue;
            };
            let parent = if at == 0 { "/" } else { &relative[..at] };
            if parent != "/" && node_at(commit.after_root, owner, parent)?.is_none() {
                continue;
            }
            if path_filter.filter(relative) == PathVerdict::Exclude {
                continue;
            }
            if walk
                .level(commit.before_root, commit.after_root, parent)?
                .is_none()
            {
                continue;
            }
            events.push((
                EventKey::of(relative, Moment::Deleted),
                // Owner-relative, as the editor's own paths are.
                WriterCall::DeleteSubtree {
                    path: relative.clone(),
                },
            ));
        }
        Ok(())
    }
}

/// What a commit's editor does to one synchronous Lucene index.
#[derive(Default)]
pub(super) struct WritePlan {
    /// The writer calls, in the editor's order.
    pub(super) calls: Vec<WriterCall>,
    /// The documents made, before the writer judges their inversion:
    /// `indexedNodes` less the updates that throw.
    pub(super) indexed: u64,
    /// The facet dimensions the documents indexed.
    pub(super) facet_dimensions: Vec<FacetDimension>,
}

/// When, at one node, the editor calls the writer.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Moment {
    /// `childNodeDeleted`, as the parent's diff reaches the child.
    Deleted,
    /// Below the node: its children's own moments.
    Within,
    /// `leave`, once the node's subtree is done.
    Leave,
}

/// A writer call's place in the diff: the path's names in the order
/// `MapRecord.compare` reports siblings (by their map hash as an unsigned
/// int, then by name), then the moment.
#[derive(PartialEq, Eq)]
pub(super) struct EventKey {
    names: Vec<(u32, String)>,
    moment: Moment,
}

impl EventKey {
    /// A node editor's `leave`, once the node's subtree is done.
    pub(super) fn leave(relative: &str) -> Self {
        Self::of(relative, Moment::Leave)
    }

    fn of(relative: &str, moment: Moment) -> Self {
        Self {
            names: relative
                .split('/')
                .filter(|name| !name.is_empty())
                .map(|name| (crate::hashing::map_entry_hash(name), name.to_owned()))
                .collect(),
            moment,
        }
    }
}

impl Ord for EventKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        for (left, right) in self.names.iter().zip(&other.names) {
            let order = left
                .0
                .cmp(&right.0)
                .then_with(|| crate::hashing::compare_utf16_strings(&left.1, &right.1));
            if order != std::cmp::Ordering::Equal {
                return order;
            }
        }
        // One path is the other's ancestor: the ancestor's moment against
        // the descendant's place within it.
        let moment = |key: &Self, depth: usize| {
            if key.names.len() > depth {
                Moment::Within
            } else {
                key.moment
            }
        };
        let depth = self.names.len().min(other.names.len());
        moment(self, depth)
            .cmp(&moment(other, depth))
            .then_with(|| self.names.len().cmp(&other.names.len()))
    }
}

impl PartialOrd for EventKey {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// What the count reads of the definition.
#[derive(Clone, Copy)]
pub(super) struct Subject<'definition> {
    /// The rules the editor's documents follow.
    pub(super) rules: &'definition IndexingRules,
    /// Its path filter.
    pub(super) path_filter: &'definition PathFilter,
    /// Its path.
    pub(super) index_path: &'definition str,
}

/// The visible properties whose state differs across the commit.
fn changed_property_names(reported: &Reported<'_>) -> EditResult<Vec<String>> {
    let mut names: BTreeSet<String> = BTreeSet::new();
    for state in [reported.before.as_ref(), reported.after.as_ref()]
        .into_iter()
        .flatten()
    {
        for property in state.properties()? {
            if !property.name.starts_with(':') {
                names.insert(property.name);
            }
        }
    }
    let mut changed = Vec::new();
    for name in names {
        let before = match &reported.before {
            Some(state) => state.property(&name)?,
            None => None,
        };
        let after = match &reported.after {
            Some(state) => state.property(&name)?,
            None => None,
        };
        if before != after {
            changed.push(name);
        }
    }
    Ok(changed)
}

/// `propertiesModified`: the before state of each changed or removed
/// property (an added one has none).
fn modified_properties(
    reported: &Reported<'_>,
    names: &[String],
) -> EditResult<Vec<PropertyState>> {
    let mut modified = Vec::new();
    if let Some(before) = &reported.before {
        for name in names {
            if let Some(property) = before.property(name)? {
                modified.push(property);
            }
        }
    }
    Ok(modified)
}

/// The node at an owner-relative path in one root.
fn node_at<'provider>(
    root: NodeState<'provider>,
    owner: &Owner<'provider>,
    relative: &str,
) -> EditResult<Option<NodeState<'provider>>> {
    let path = relative
        .split('/')
        .filter(|segment| !segment.is_empty())
        .fold(owner.path.clone(), |path, segment| {
            path.stored_child(segment)
        });
    Ok(crate::writer::content_edit::snapshot::node_at(root, &path)?)
}

/// `MISSING_NODE`: no property and no child.
fn missing_node<'provider, Sink: SegmentSink>(
    provider: &'provider dyn crate::SegmentProvider,
    new_writer: &mut NewWriter<'_, Sink>,
) -> EditResult<NodeState<'provider>> {
    let mut writer = new_writer()?;
    let record = writer.write_node(None, &[], &ChildNodesToWrite::Zero, &[])?;
    writer.finish()?;
    Ok(NodeState::new(provider, record))
}
