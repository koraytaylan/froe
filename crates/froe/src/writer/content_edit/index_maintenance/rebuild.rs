//! The reindex traversal (`write-index-lifecycle.md` §2.5 step 4, §9
//! item 1): `EditorDiff.process(…, MISSING_NODE, after)` over the
//! **owner's** subtree, which leaves exactly plan 0007's rebuild of the
//! definition over that subtree — paths owner-relative, the path filter
//! evaluated on them, the node-type predicate over the repository's types.
//!
//! The rebuilt storage is written through the commit's writer and grafted
//! into the overlay under the definition, whose earlier hidden children
//! §2.5's `removeIndexState` already removed. A rebuilt definition is never
//! maintained incrementally in the same commit, so nothing reads the
//! grafted records before the writer finishes.

use std::collections::BTreeSet;

use crate::content::node::NodeState;
use crate::content::property::PropertyType;
use crate::index::path_filter::PathVerdict;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::problem::EditResult;
use crate::writer::index::IndexEntry;
use crate::writer::index::counter_builder::CounterBuilder;
use crate::writer::index::property_builder::{MirrorBuilder, UniqueBuilder};
use crate::writer::index::property_collector::walk_visible;
use crate::writer::record_writer::{RecordWriter, SegmentSink};

use super::lifecycle::Judgement;
use super::property::{property_keys, uniqueness_violation};
use super::providers::{Editor, PropertyEditor};
use super::{Cycle, NewWriter, Owner, RebuiltIndex, fulltext};

/// `VersionConstants.VERSION_STORE_PATH`, compared with the owner-relative
/// path as `ReferenceEditor` compares it.
const VERSION_STORE_PATH: &str = "/jcr:system/jcr:versionStorage";

/// Rebuilds one reindexed definition over `owner`'s subtree in `after`.
pub(super) fn rebuild<Sink: SegmentSink>(
    cycle: &mut Cycle<'_, '_>,
    new_writer: &mut NewWriter<'_, Sink>,
    owner: &Owner<'_>,
    judgement: &Judgement<'_>,
) -> EditResult<()> {
    if let Editor::SyncFulltext(editor) = &judgement.editor {
        return fulltext::rebuild(cycle, new_writer, owner, judgement, editor);
    }
    let mut writer = new_writer()?;
    let built = build(&mut writer, owner, judgement)?;
    writer.finish()?;
    let Some((children, nodes_visited, entries)) = built else {
        return Ok(());
    };
    let parent: Vec<&str> = judgement.segments.iter().map(String::as_str).collect();
    for (name, record) in children {
        cycle.tree.graft(&parent, &name, record)?;
    }
    cycle.report.rebuilt.push(RebuiltIndex {
        path: judgement.index_path.clone(),
        owner: owner.path.as_str().to_owned(),
        nodes_visited,
        entries,
    });
    Ok(())
}

type Built = (Vec<(String, RecordIdentifier)>, u64, u64);

/// The storage one definition's rebuild writes; `None` for a definition
/// the traversal does not rebuild.
fn build<Sink: SegmentSink>(
    writer: &mut RecordWriter<Sink>,
    owner: &Owner<'_>,
    judgement: &Judgement<'_>,
) -> EditResult<Option<Built>> {
    Ok(Some(match &judgement.editor {
        Editor::Property(editor) => property(editor, owner, writer, &judgement.index_path)?,
        Editor::Reference => references(owner, writer)?,
        Editor::Counter { seed, resolution } => {
            let built =
                CounterBuilder::with_seed(*seed, *resolution).build(&owner.after, writer)?;
            let credited = built.credited_by_path.len() as u64;
            let counted = CounterBuilder::with_seed(*seed, *resolution).count_hits(&owner.after)?;
            let children = built
                .index_record
                .map(|record| vec![(":index".to_owned(), record)])
                .unwrap_or_default();
            (children, counted.nodes_visited, credited)
        }
        // `shouldReindex` is false for every definition with `async`, and
        // the fulltext rebuild is its own.
        Editor::Hybrid(_) | Editor::SyncFulltext(_) => return Ok(None),
    }))
}

/// A property definition's `:index`: the keys of every node the path
/// filter includes and the predicate accepts, built in entry order; a key
/// reached by two paths fails a unique definition the way Oak's traversal
/// does, naming the path reached first.
fn property<Sink: SegmentSink>(
    editor: &PropertyEditor,
    owner: &Owner<'_>,
    writer: &mut RecordWriter<Sink>,
    index_path: &str,
) -> EditResult<Built> {
    let definition = &editor.definition;
    let mut entries: Vec<(IndexEntry, usize)> = Vec::new();
    let mut nodes_visited = 0u64;
    let mut failure = None;
    walk_visible(&owner.after, |node, path| {
        nodes_visited += 1;
        if failure.is_some() || definition.path_filter.filter(path) != PathVerdict::Include {
            return Ok(());
        }
        let passes = editor.predicate.is_empty()
            || editor
                .predicate
                .test(node)
                .map_err(crate::writer::index::property_collector::index_error_to_store_error)?;
        if !passes {
            return Ok(());
        }
        let mut keys = BTreeSet::new();
        for name in &definition.property.property_names {
            if name.starts_with(':') {
                continue;
            }
            if let Some(property) = node.property(name)? {
                match property_keys(&property, definition) {
                    Ok(found) => keys.extend(found),
                    Err(error) => {
                        failure = Some(error);
                        return Ok(());
                    }
                }
            }
        }
        let order = entries.len();
        entries.extend(
            keys.into_iter()
                .map(|key| (IndexEntry::new(key, path), order)),
        );
        Ok(())
    })?;
    if let Some(error) = failure {
        return Err(error);
    }
    entries.sort();
    let count = entries.len() as u64;
    let record = if definition.property.unique {
        if let Some(duplicate) = first_duplicate(&entries) {
            return Err(uniqueness_violation(
                index_path,
                &definition.property.property_names,
                &duplicate.key,
                &duplicate.path,
            ));
        }
        let mut builder = UniqueBuilder::new(writer);
        for (entry, _) in &entries {
            builder.push(&entry.key, &entry.path)?;
        }
        builder.finish()?.0
    } else {
        let mut builder = MirrorBuilder::new(writer);
        for (entry, _) in &entries {
            builder.push(&entry.key, &entry.path)?;
        }
        builder.finish()?.0
    };
    Ok((vec![(":index".to_owned(), record)], nodes_visited, count))
}

/// The first key two distinct paths reach, with the path the traversal
/// reached first.
fn first_duplicate(entries: &[(IndexEntry, usize)]) -> Option<IndexEntry> {
    let mut found: Option<(usize, IndexEntry)> = None;
    for pair in entries.windows(2) {
        let ((left, left_order), (right, right_order)) = (&pair[0], &pair[1]);
        if left.key != right.key || left.path == right.path {
            continue;
        }
        // The second insert fails; the message names the first.
        let failing = (*left_order).max(*right_order);
        let first = if left_order <= right_order {
            left
        } else {
            right
        };
        if found.as_ref().is_none_or(|(order, _)| failing < *order) {
            found = Some((failing, first.clone()));
        }
    }
    found.map(|(_, entry)| entry)
}

/// The reference definition's `:references` and `:weakreferences`, each
/// only when an entry reaches it.
fn references<Sink: SegmentSink>(
    owner: &Owner<'_>,
    writer: &mut RecordWriter<Sink>,
) -> EditResult<Built> {
    let mut strong: BTreeSet<IndexEntry> = BTreeSet::new();
    let mut weak: BTreeSet<IndexEntry> = BTreeSet::new();
    let mut nodes_visited = 0u64;
    walk_visible(&owner.after, |node, path| {
        nodes_visited += 1;
        collect_references(node, path, &mut strong, &mut weak)
    })?;
    let count = (strong.len() + weak.len()) as u64;
    let mut children = Vec::new();
    for (name, set) in [(":references", strong), (":weakreferences", weak)] {
        if set.is_empty() {
            continue;
        }
        let mut builder = MirrorBuilder::new(writer);
        for entry in &set {
            builder.push(&entry.key, &entry.path)?;
        }
        children.push((name.to_owned(), builder.finish()?.0));
    }
    Ok((children, nodes_visited, count))
}

fn collect_references(
    node: &NodeState<'_>,
    path: &str,
    strong: &mut BTreeSet<IndexEntry>,
    weak: &mut BTreeSet<IndexEntry>,
) -> crate::error::Result<()> {
    let versioned = path.starts_with(VERSION_STORE_PATH);
    for property in node.properties()? {
        if property.name.starts_with(':') {
            continue;
        }
        let set = match property.property_type {
            PropertyType::Reference if !versioned => &mut *strong,
            PropertyType::WeakReference => &mut *weak,
            _ => continue,
        };
        let location = if path == "/" {
            property.name.clone()
        } else {
            format!("{}/{}", path.trim_start_matches('/'), property.name)
        };
        for value in crate::index::values_of(&property) {
            if let Some(identifier) = value.as_text() {
                set.insert(IndexEntry::new(identifier, location.clone()));
            }
        }
    }
    Ok(())
}
