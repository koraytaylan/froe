//! A `lucene` definition without `async` (`write-index-lifecycle.md` §6.6,
//! the user's decision on question 1): Oak writes a Lucene commit into
//! `:data` inside the JCR commit, on its rebuild and on every later commit
//! that touches a document it covers. froe rebuilds it **whole**, with plan
//! 0010's offline reindex over the owner's subtree of the commit's result,
//! whenever the commit reindexes it or changes content below its owner.
//! The rules are read as the synchronous editor reads them
//! ([`IndexingRules::read_for_synchronous_editor`]): `sync`, `unique` and
//! `compatVersion` 1 are built, which plan 0010's offline reindex refuses;
//! what neither builds stays refused, `R-sync-lucene`.
//!
//! The S6 bookkeeping is Oak's: a drawn `seed` when there is none, and a
//! `:index-definition` clone when there is none or `refresh` is set. froe
//! runs no Tika: a binary's text is what [`ImageTika`] decides the pinned
//! image yields without parsing, and a commit whose rebuild needs any other
//! parse is refused naming the parser.

use std::collections::BTreeMap;

use crate::content::BinaryValue;
use crate::content::property::{PropertyType, PropertyValue};
use crate::content::value::read_binary_content;
use crate::external_sort::{RunLocation, SortBudget};
use crate::index::IndexError;
use crate::index::definition::IndexDefinition;
use crate::index::lucene::documents::binaries::{BinaryTextFallback, BinaryTextPolicy};
use crate::index::lucene::documents::image_tika::{Binary, Extraction, ImageTika};
use crate::index::lucene::documents::relative_includes::is_nesting_beyond_bound;
use crate::index::lucene::documents::rules::{IndexingRules, fresh_format_version};
use crate::index::lucene::writer::is_doc_values_type_change;
use crate::index::path_filter::PathVerdict;
use crate::index::{converting_boolean, strict_string, values_of};
use crate::progress::DiscardedProgress;
use crate::writer::content_edit::changes::NodeChange;
use crate::writer::content_edit::model::{ContentPath, TypedProperty, TypedValue};
use crate::writer::content_edit::problem::{EditError, EditResult};
use crate::writer::index::definition_update::{
    DefinitionEdits, DisablerVerdict, INDEX_VERSION_PROPERTY, STORED_DEFINITION_CHILD,
    clone_visible_state,
};
use crate::writer::index::lucene_reindex::{
    LuceneRebuildSubject, lucene_definition_edits, rebuild_lucene_index,
};
use crate::writer::index::property_collector::walk_visible;
use crate::writer::record_writer::SegmentSink;

use super::lifecycle::Judgement;
use super::providers::{Definition, Editor, ILLEGAL_STATE_EXCEPTION, Provided, index_failure};
use super::{
    Cycle, NewWriter, Owner, RebuiltIndex, oak_failure, record_action, refusal, write_property,
};

/// What the in-memory sort may hold before it spills.
const SORT_BUDGET_BYTES: usize = 64 * 1024 * 1024;

/// A persisted synchronous Lucene definition, as S6 read it.
pub(super) struct FulltextEditor {
    definition: IndexDefinition,
    rules: IndexingRules,
    /// `:index-definition` is absent or `refresh` is set: S6 writes a
    /// fresh clone.
    store_definition: bool,
}

/// S6 for a `lucene` definition without `async`.
pub(super) fn fulltext_editor(
    cycle: &mut Cycle<'_, '_>,
    context: &Definition<'_, '_>,
) -> EditResult<Provided> {
    let index_path = context.index_path;
    let node = context.node;
    let (definition, deferred) = IndexDefinition::read_deferring_failures(node, index_path)
        .map_err(|error| index_failure(index_path, &error))?;
    if deferred.path_filter.is_some() {
        return Ok(Provided::Skipped);
    }
    let mut warnings = Vec::new();
    let rules = match IndexingRules::read_for_synchronous_editor(
        node,
        index_path,
        &cycle.commit.after_root,
        &mut warnings,
    ) {
        // `IndexUpdate` catches an `IllegalStateException` out of
        // `getIndexEditor` — a setting `ConfigUtil` cannot read as one value,
        // or a constructor's own check — logs it and skips the definition
        // for this commit (S6).
        Err(IndexError::DefinitionRejected { exception, .. })
            if exception == ILLEGAL_STATE_EXCEPTION =>
        {
            return Ok(Provided::Skipped);
        }
        read => read,
    }
    .map_err(|error| match &error {
        IndexError::ValuePatternFailed { reason, .. }
        | IndexError::NamePatternFailed { reason, .. } => {
            oak_failure(index_path, "PatternSyntaxException", reason)
        }
        IndexError::DefinitionRejected {
            exception, details, ..
        } => oak_failure(index_path, exception, details),
        IndexError::UnsupportedDefinition { feature, .. } if is_nesting_beyond_bound(&error) => {
            refusal("R-java-stack-depth", index_path, feature.clone())
        }
        IndexError::UnsupportedDefinition { feature, .. } => refusal(
            "R-sync-lucene",
            index_path,
            format!("plan 0010's reindex does not reproduce this definition: {feature}"),
        ),
        other => index_failure(index_path, other),
    })?;
    if node.property("seed")?.is_none() {
        let path = ContentPath::parse(index_path).unwrap_or_else(|_| ContentPath::root());
        let seed = cycle.values.seed(&path, "seed")?;
        write_property(
            &mut cycle.tree,
            context.segments,
            "seed",
            Some(TypedProperty::single(TypedValue::Long(seed))),
        )?;
        record_action(cycle, index_path, format!("seed = {seed}, drawn"));
    }
    let refresh = converting_boolean(node.property("refresh")?.as_ref());
    let store_definition = refresh || node.child_node(STORED_DEFINITION_CHILD)?.is_none();
    Ok(Provided::Editor(Editor::SyncFulltext(Box::new(
        FulltextEditor {
            definition,
            rules,
            store_definition,
        },
    ))))
}

/// The incremental side: whether a document could have changed.
pub(super) struct FulltextMaintenance<'judged, 'provider> {
    judgement: &'judged Judgement<'provider>,
    editor: &'judged FulltextEditor,
    dirty: bool,
}

impl<'judged, 'provider> FulltextMaintenance<'judged, 'provider> {
    pub(super) fn new(
        judgement: &'judged Judgement<'provider>,
        editor: &'judged FulltextEditor,
    ) -> Self {
        Self {
            judgement,
            editor,
            dirty: false,
        }
    }

    /// A change below the owner, outside its `oak:index`, that the path
    /// filter does not exclude.
    pub(super) fn node_changed(&mut self, _change: &NodeChange<'_>, relative: &str) {
        if relative == "/oak:index" || relative.starts_with("/oak:index/") {
            return;
        }
        if self.editor.definition.path_filter.filter(relative) != PathVerdict::Exclude {
            self.dirty = true;
        }
    }

    /// The S6 clone, then the whole rebuild when a document could have
    /// changed.
    pub(super) fn leave<Sink: SegmentSink>(
        self,
        cycle: &mut Cycle<'_, '_>,
        new_writer: &mut NewWriter<'_, Sink>,
        owner: &Owner<'_>,
    ) -> EditResult<()> {
        if self.editor.store_definition {
            let mut writer = new_writer()?;
            let record =
                clone_visible_state(cycle.commit.provider, &mut writer, &self.judgement.node)?;
            writer.finish()?;
            store_definition(cycle, record, self.judgement)?;
        }
        if self.dirty {
            rebuild_whole(cycle, new_writer, owner, self.judgement, self.editor, false)?;
        }
        Ok(())
    }
}

/// The reindex branch's rebuild (§2.5, §6.6).
pub(super) fn rebuild<Sink: SegmentSink>(
    cycle: &mut Cycle<'_, '_>,
    new_writer: &mut NewWriter<'_, Sink>,
    owner: &Owner<'_>,
    judgement: &Judgement<'_>,
    editor: &FulltextEditor,
) -> EditResult<()> {
    rebuild_whole(cycle, new_writer, owner, judgement, editor, true)
}

/// `:index-definition`, cloned from the definition in `after`, with
/// `creationTimestamp`; `refresh` removed.
fn store_definition(
    cycle: &mut Cycle<'_, '_>,
    record: crate::segment::record::RecordIdentifier,
    judgement: &Judgement<'_>,
) -> EditResult<()> {
    let parent: Vec<&str> = judgement.segments.iter().map(String::as_str).collect();
    cycle.tree.graft(&parent, STORED_DEFINITION_CHILD, record)?;
    let path = ContentPath::parse(&judgement.index_path).unwrap_or_else(|_| ContentPath::root());
    let now = cycle.values.time(&path, "creationTimestamp");
    let mut stored = judgement.segments.clone();
    stored.push(STORED_DEFINITION_CHILD.to_owned());
    write_property(
        &mut cycle.tree,
        &stored,
        "creationTimestamp",
        Some(TypedProperty::single(TypedValue::Date(now))),
    )?;
    write_property(&mut cycle.tree, &judgement.segments, "refresh", None)?;
    Ok(())
}

/// What Oak's extraction yields for every binary the rebuild may meet —
/// each binary below a node the path filter includes, gated by its own node
/// or by any ancestor that declares `jcr:mimeType` (a relative property
/// include gates by the document's node) — as [`ImageTika`] decides it;
/// a binary it cannot decide, or whose gates disagree, refuses the commit.
fn binary_texts(
    provider: &dyn crate::SegmentProvider,
    owner: &Owner<'_>,
    editor: &FulltextEditor,
    judgement: &Judgement<'_>,
) -> EditResult<BinaryTextPolicy> {
    let index_path = judgement.index_path.as_str();
    let image = ImageTika::for_definition(&judgement.node, index_path)
        .map_err(|error| index_failure(index_path, &error))?;
    let filter = &editor.definition.path_filter;
    let mut gates: BTreeMap<String, (Option<String>, bool)> = BTreeMap::new();
    let mut decided: BTreeMap<String, (BinaryValue, Extraction)> = BTreeMap::new();
    let mut refused: Option<String> = None;
    walk_visible(&owner.after, |node, path| {
        if refused.is_some() {
            return Ok(());
        }
        if let Some(mime) = node.property("jcr:mimeType")? {
            let encoded = strict_string(node.property("jcr:encoding")?.as_ref()).is_some();
            gates.insert(
                path.to_owned(),
                (strict_string(Some(&mime)).map(str::to_owned), encoded),
            );
        }
        let ancestry: Vec<&str> = std::iter::once(path)
            .chain(path.match_indices('/').map(|(at, _)| &path[..at]))
            .collect();
        if !ancestry
            .iter()
            .any(|candidate| filter.filter(candidate) == PathVerdict::Include)
        {
            return Ok(());
        }
        for property in node.properties()? {
            if property.property_type != PropertyType::Binary {
                continue;
            }
            for value in values_of(&property) {
                let PropertyValue::Binary(binary) = value else {
                    continue;
                };
                let length = match &binary {
                    BinaryValue::Inline { length, .. } => Some(*length),
                    BinaryValue::External { blob_identifier } => blob_identifier
                        .rsplit_once('#')
                        .and_then(|(_, length)| length.parse().ok()),
                };
                let read = || match &binary {
                    BinaryValue::Inline {
                        record_identifier, ..
                    } => read_binary_content(provider, *record_identifier).ok(),
                    BinaryValue::External { .. } => None,
                };
                let subject = Binary {
                    length,
                    content: &read,
                };
                for gate in &ancestry {
                    let Some((mime, encoding)) = gates.get(*gate) else {
                        continue;
                    };
                    let encoded = *encoding && property.name == "jcr:data";
                    let extraction = image.extract(mime.as_deref(), encoded, &subject);
                    let key = format!("{binary:?}");
                    if let Extraction::Refused(reason) = &extraction {
                        refused = Some(format!("the binary at {path}/{}: {reason}", property.name));
                        return Ok(());
                    }
                    if let Some((_, earlier)) = decided.get(&key)
                        && *earlier != extraction
                    {
                        refused = Some(format!(
                            "the binary at {path}/{} yields different text under the jcr:mimeType \
                             of different nodes",
                            property.name
                        ));
                        return Ok(());
                    }
                    decided.insert(key, (binary.clone(), extraction));
                }
            }
        }
        Ok(())
    })?;
    if let Some(reason) = refused {
        return Err(refusal(
            "R-sync-lucene",
            index_path,
            format!("rebuilding it would extract text froe does not reproduce — {reason}"),
        ));
    }
    let mut policy = BinaryTextPolicy::new(BinaryTextFallback::Skip);
    for (value, extraction) in decided.into_values() {
        let text = match extraction {
            Extraction::Text(text) => Some(text),
            Extraction::Nothing | Extraction::Refused(_) => None,
        };
        policy = policy.with_known_text(&value, text);
    }
    Ok(policy)
}

/// Plan 0010's reindex over the owner's subtree, and the definition
/// bookkeeping: on the reindex branch everything plan 0010's rewrite
/// writes; incrementally the new `:data` and `:status` alone.
fn rebuild_whole<Sink: SegmentSink>(
    cycle: &mut Cycle<'_, '_>,
    new_writer: &mut NewWriter<'_, Sink>,
    owner: &Owner<'_>,
    judgement: &Judgement<'_>,
    editor: &FulltextEditor,
    reindex: bool,
) -> EditResult<()> {
    let index_path = &judgement.index_path;
    let policy = binary_texts(cycle.commit.provider, owner, editor, judgement)?;
    // `ReindexOperations.apply` rebuilds the definition with the version
    // `determineVersionForFreshIndex` gives, which is also the `:version`
    // it writes; an incremental commit's editor keeps the one S6 read.
    let fresh_version = fresh_format_version(&judgement.node, index_path)
        .map_err(|error| index_failure(index_path, &error))?;
    let reindexed_rules;
    let rules = if reindex && editor.rules.format_version != fresh_version {
        let mut rules = editor.rules.clone();
        rules.format_version = fresh_version;
        reindexed_rules = rules;
        &reindexed_rules
    } else {
        &editor.rules
    };
    let work = scratch_directory()?;
    let runs = RunLocation::new(work.join("runs"), "sync-lucene");
    let budget = SortBudget::of_bytes(SORT_BUDGET_BYTES);
    let segment_directory = work.join("segment");
    let subject = LuceneRebuildSubject {
        state_root: &owner.after,
        definition: &editor.definition,
        rules,
        policy: &policy,
        segment_directory: &segment_directory,
        runs: &runs,
        budget: &budget,
    };
    let mut writer = new_writer()?;
    let built = std::fs::create_dir_all(work.join("runs"))
        .map_err(crate::Error::from)
        .and_then(|()| rebuild_lucene_index(&subject, &mut writer, &mut DiscardedProgress));
    let _ = std::fs::remove_dir_all(&work);
    let built = built.map_err(|error| sync_lucene_failure(index_path, error))?;
    let mut edits = DefinitionEdits::reindexed(DisablerVerdict::Leave, Vec::new());
    lucene_definition_edits(
        cycle.commit.provider,
        &mut writer,
        &judgement.node,
        &built,
        None,
        &mut edits,
    )?;
    writer.finish()?;
    let parent: Vec<&str> = judgement.segments.iter().map(String::as_str).collect();
    cycle.tree.graft(
        &parent,
        crate::index::lucene::INDEX_DATA_CHILD_NAME,
        built.data_record,
    )?;
    for (name, record) in &edits.hidden_children {
        if reindex || name == ":status" {
            cycle.tree.graft(&parent, name, *record)?;
        }
    }
    for (name, record) in &edits.visible_children {
        match record {
            Some(record) => cycle.tree.graft(&parent, name, *record)?,
            None => crate::writer::content_edit::tree::internal::remove_child_at(
                &mut cycle.tree,
                &judgement.segments,
                name,
            )?,
        }
    }
    if reindex {
        for name in &edits.property_removals {
            write_property(&mut cycle.tree, &judgement.segments, name, None)?;
        }
        write_property(
            &mut cycle.tree,
            &judgement.segments,
            INDEX_VERSION_PROPERTY,
            Some(TypedProperty::single(TypedValue::Long(fresh_version))),
        )?;
    }
    cycle.report.rebuilt.push(RebuiltIndex {
        path: index_path.clone(),
        owner: owner.path.as_str().to_owned(),
        nodes_visited: built.nodes_visited,
        entries: built.documents,
    });
    Ok(())
}

/// A document-time failure: an unparseable `DATE` fails Oak's commit too.
///
/// A document that gives one `:dv` field a second doc-value type does not:
/// Lucene's `FieldInfos.FieldNumbers.addOrGet` throws
/// `IllegalArgumentException("cannot change DocValues type …")`, which
/// `FulltextIndexEditor.addOrUpdate` catches and logs, and the document —
/// already given a document number — stays in the segment as a deleted
/// one, with whatever its earlier fields inverted. froe's writer writes no
/// deleted document, so that commit is refused rather than misreported as
/// Oak's failure.
fn sync_lucene_failure(index_path: &str, error: crate::Error) -> EditError {
    if is_doc_values_type_change(&error) {
        return refusal(
            "R-sync-lucene-dropped-document",
            index_path,
            format!(
                "Oak's Lucene writer would refuse a document with IllegalArgumentException \
                 (cannot change DocValues type), and FulltextIndexEditor.addOrUpdate would drop \
                 it, leaving a deleted document froe's writer does not write: {error}"
            ),
        );
    }
    match error {
        crate::Error::InvalidFormat { details } => {
            oak_failure(index_path, "RuntimeException", details)
        }
        other => EditError::Store(other),
    }
}

/// A fresh private directory for the segment and the spill runs.
fn scratch_directory() -> EditResult<std::path::PathBuf> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let path = std::env::temp_dir().join(format!(
        "froe-sync-lucene-{}-{nanos}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&path).map_err(crate::Error::from)?;
    Ok(path)
}
