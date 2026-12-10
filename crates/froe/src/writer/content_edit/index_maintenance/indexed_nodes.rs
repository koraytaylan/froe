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
//! ([`DocumentMaker::document_outcome`]) whose inversion does not throw an
//! `IllegalArgumentException`.
//!
//! Such a document is Lucene's to keep deleted, and `updateDocument` never
//! applies its delete term, so the document an earlier commit wrote for
//! the path stays live (checked in the image: `m:old` still matches after
//! the failed update). froe rebuilds the index from the commit's result and
//! cannot carry that earlier document, so a failing document for a node
//! that existed before the commit is refused
//! ([`STALE_DOCUMENT`]); one for a new node leaves nothing behind and is
//! built.
//!
//! The walk is Oak's: hidden nodes and properties are invisible
//! (`VisibleEditor`), an editor exists where [`Walk`] says one does — a
//! removed node only while an aggregate matcher survives into it, and
//! there `makeDocument` reads `MISSING_NODE`.

use std::collections::{BTreeMap, BTreeSet};

use crate::content::node::{NodeState, PropertyState};
use crate::index::lucene::documents::binaries::BinaryTextPolicy;
use crate::index::lucene::documents::document_maker::{DocumentMaker, DocumentOutcome};
use crate::index::lucene::documents::rules::IndexingRules;
use crate::index::path_filter::PathFilter;
use crate::writer::content_edit::changes::NodeChange;
use crate::writer::content_edit::problem::{EditError, EditResult};

/// The rule refusing an incremental commit in which a node that existed
/// before gets a document whose inversion throws an
/// `IllegalArgumentException`: Oak leaves the path's earlier document live.
pub(super) const STALE_DOCUMENT: &str = "R-analysis-stale-document";
use crate::writer::record_writer::{ChildNodesToWrite, SegmentSink};

use super::hybrid::aggregates::Walk;
use super::providers::index_failure;
use super::{Cycle, NewWriter, Owner};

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

    /// The count Oak's `closeWriter` writes for this commit.
    pub(super) fn count<Sink: SegmentSink>(
        &self,
        cycle: &Cycle<'_, 'provider>,
        new_writer: &mut NewWriter<'_, Sink>,
        owner: &Owner<'provider>,
        subject: Subject<'_>,
    ) -> EditResult<u64> {
        let Subject {
            rules,
            path_filter,
            index_path,
            policy,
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
        let maker = DocumentMaker::new(index_path, rules, policy.clone());
        let mut missing = None;
        let mut indexed = 0u64;
        for (relative, modified) in changed {
            let Some(level) = walk.level(commit.before_root, commit.after_root, &relative)? else {
                continue;
            };
            let Some(rule) = level.rule else {
                continue;
            };
            let path = owner.absolute(&relative);
            let before = node_at(commit.before_root, owner, &relative)?;
            let after = node_at(commit.after_root, owner, &relative)?;
            let node = match after {
                Some(node) => node,
                None => *missing.get_or_insert(missing_node(commit.provider, new_writer)?),
            };
            match maker
                .document_outcome(&node, &path, &rule, before.is_some(), &modified)
                .map_err(|error| index_failure(index_path, &error))?
            {
                DocumentOutcome::Indexed => indexed += 1,
                DocumentOutcome::Deleted(failure) if before.is_some() => {
                    return Err(EditError::rule(
                        STALE_DOCUMENT,
                        index_path,
                        format!(
                            "the document for {path} throws {} inverting {}, so Lucene's \
                             updateDocument leaves the document an earlier commit wrote for it \
                             live, which froe's rebuild does not carry",
                            failure.error, failure.field
                        ),
                    ));
                }
                DocumentOutcome::Deleted(_) | DocumentOutcome::None => {}
            }
        }
        Ok(indexed)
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
    /// The commit's own binary text: a document whose inversion throws an
    /// `IllegalArgumentException` is not counted, and a binary's text is
    /// inverted with the rest.
    pub(super) policy: &'definition BinaryTextPolicy,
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
