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

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::content::node::NodeState;
use crate::content::property::PropertyType;
use crate::index::path_filter::PathVerdict;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::problem::EditResult;
use crate::writer::content_edit::session::values::{SessionCounters, SessionValues};
use crate::writer::index::IndexEntry;
use crate::writer::index::approximate_counter::CounterRandom;
use crate::writer::index::counter_builder::CounterBuilder;
use crate::writer::index::property_builder::{MirrorBuilder, UniqueBuilder};
use crate::writer::index::property_collector::walk_visible;
use crate::writer::record_writer::{RecordWriter, SegmentSink};

use super::lifecycle::Judgement;
use super::property::{UniqueUpdate, added_keys, first_duplicate_in_order, uniqueness_violation};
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
    let built = build(&mut writer, owner, judgement, cycle.values)?;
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
    values: &mut SessionValues,
) -> EditResult<Option<Built>> {
    // The approximate counters the storage strategies adjust per insert
    // draw from the batch's generator.
    let definition = crate::writer::content_edit::model::ContentPath::parse(&judgement.index_path)
        .unwrap_or_else(|_| crate::writer::content_edit::model::ContentPath::root());
    Ok(Some(match &judgement.editor {
        Editor::Property(editor) => property(
            editor,
            owner,
            writer,
            &judgement.index_path,
            Box::new(values.counter_random(&definition)?),
        )?,
        Editor::Reference => references(owner, writer, values.counter_random(&definition)?)?,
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
/// does (`property::first_duplicate_in_order`).
fn property<Sink: SegmentSink>(
    editor: &PropertyEditor,
    owner: &Owner<'_>,
    writer: &mut RecordWriter<Sink>,
    index_path: &str,
    random: Box<dyn CounterRandom + '_>,
) -> EditResult<Built> {
    let definition = &editor.definition;
    // Each entry with its insertion sequence in Oak's traversal.
    let mut entries: Vec<(IndexEntry, usize)> = Vec::new();
    let mut nodes_visited = 0u64;
    let mut failure = None;
    let mut updates = Vec::new();
    walk_in_diff_order(&owner.after, |node, path| {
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
        // `afterKeys`, the `HashSet` Oak builds, inserted in its iteration
        // order.
        let keys = match added_keys(node, definition, !editor.predicate.is_empty()) {
            Ok(keys) => keys.unwrap_or_default(),
            Err(error) => {
                failure = Some(error);
                return Ok(());
            }
        };
        let added: Vec<String> = keys.iter().map(str::to_owned).collect();
        for key in &added {
            let sequence = entries.len();
            entries.push((IndexEntry::new(key, path), sequence));
        }
        if definition.property.unique && !added.is_empty() {
            updates.push(UniqueUpdate::new(path, Vec::new(), added));
        }
        Ok(())
    })?;
    if let Some(error) = failure {
        return Err(error);
    }
    let count = entries.len() as u64;
    let record = if definition.property.unique {
        // The rebuild starts from an empty `:index` (`removeIndexState`).
        if let Some((key, paths)) = first_duplicate_in_order(updates, HashMap::new()) {
            return Err(uniqueness_violation(
                index_path,
                &definition.property.property_names,
                &key,
                &paths,
            ));
        }
        entries.sort();
        let mut builder = UniqueBuilder::with_counter_random(writer, random);
        for (entry, _) in &entries {
            builder.push(&entry.key, &entry.path)?;
        }
        builder.finish()?.0
    } else {
        entries.sort();
        let mut builder = MirrorBuilder::with_counter_random(writer, random);
        for (entry, _) in &entries {
            builder.push(&entry.key, &entry.path)?;
        }
        builder.finish()?.0
    };
    Ok((vec![(":index".to_owned(), record)], nodes_visited, count))
}

/// The visible subtree of `root` in the order `EditorDiff.process(editor,
/// MISSING_NODE, root)` leaves its nodes — `PropertyIndexEditor` inserts a
/// node's keys in `leave` — children in stored order
/// (`getChildNodeEntries`, the map record's order), each subtree before
/// its parent. An explicit stack, with an exact ancestor set refusing a
/// self-referencing record, as [`walk_visible`] does.
fn walk_in_diff_order(
    root: &NodeState<'_>,
    mut leave: impl FnMut(&NodeState<'_>, &str) -> crate::error::Result<()>,
) -> crate::error::Result<()> {
    enum Step<'provider> {
        Enter(NodeState<'provider>, String),
        Leave(NodeState<'provider>, String),
    }
    let mut stack = vec![Step::Enter(*root, String::new())];
    let mut ancestors: HashSet<RecordIdentifier> = HashSet::new();
    while let Some(step) = stack.pop() {
        match step {
            Step::Enter(node, path) => {
                if !ancestors.insert(node.record_identifier()) {
                    return Err(crate::error::Error::InvalidFormat {
                        details: format!(
                            "the node at {} is its own ancestor, so the index cannot be \
                             rebuilt from it; this is corruption, not deep content",
                            if path.is_empty() { "/" } else { &path }
                        ),
                    });
                }
                let children = node.child_node_entries()?;
                stack.push(Step::Leave(node, path.clone()));
                for (name, child) in children.into_iter().rev() {
                    if !name.starts_with(':') {
                        stack.push(Step::Enter(child, format!("{path}/{name}")));
                    }
                }
            }
            Step::Leave(node, path) => {
                ancestors.remove(&node.record_identifier());
                leave(&node, if path.is_empty() { "/" } else { &path })?;
            }
        }
    }
    Ok(())
}

/// The reference definition's `:references` and `:weakreferences`, each
/// only when an entry reaches it.
fn references<Sink: SegmentSink>(
    owner: &Owner<'_>,
    writer: &mut RecordWriter<Sink>,
    mut random: SessionCounters<'_>,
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
        let mut builder = MirrorBuilder::with_counter_random(writer, Box::new(&mut random));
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
