//! A `lucene` definition without `async` (`write-index-lifecycle.md` §6.6,
//! the user's decision on question 1): Oak writes a Lucene commit into
//! `:data` inside the JCR commit, on its rebuild and on every later commit
//! that touches a document it covers. froe rebuilds it **whole**, with plan
//! 0010's offline reindex over the owner's subtree of the commit's result,
//! whenever the commit reindexes it, or Oak's editor would open its writer
//! for the commit: a node it makes a document for, or a removal its path
//! filter does not exclude. `:status/indexedNodes` is then the number of
//! documents Oak's editor makes in this commit ([`IndexedNodes`]), not the
//! rebuilt index's size.
//! The rules are read as the synchronous editor reads them
//! ([`IndexingRules::read_for_synchronous_editor`]): `sync`, `unique` and
//! `compatVersion` 1 are built, which plan 0010's offline reindex refuses.
//!
//! The S6 bookkeeping is Oak's: a drawn `seed` when there is none, a
//! `:index-definition` clone when there is none or `refresh` is set, the
//! seed copied into an existing clone, and a definition without
//! `indexRules` rewritten by `IndexDefinition.updateDefinition`.
//!
//! A binary's text is what Oak's `FulltextBinaryTextExtractor` indexes
//! (`OakExtraction`): the image's Tika parsers, `maxExtractLength`, the
//! extracted-text cache the session keeps across the batch's commits and
//! `TextExtractionError`. The definition's `analyzers` node builds its
//! default analyzer. What remains refused is named: `R-tika-undecidable`
//! for a parse, `R-tika-config` for a custom
//! `tika/config.xml`, `R-analysis-undecidable` for an analyzer whose
//! outcome depends on the JVM's heap, stack or file system, and Oak's own
//! failures as Oak's exceptions.

use std::sync::Arc;

use crate::content::node::{NodeState, PropertyState, PropertyValues};
use crate::index::IndexError;
use crate::index::definition::IndexDefinition;
use crate::index::lucene::documents::binaries::{
    BinaryTextFallback, BinaryTextPolicy, OakExtraction, StoreBlobs,
};
use crate::index::lucene::documents::document_maker::DocumentMaker;
use crate::index::lucene::documents::image_tika::ImageTika;
use crate::index::lucene::documents::old_format::{
    PROPERTIES_CHILD, REMOVED_PROPERTIES, create_index_rules,
};
use crate::index::lucene::documents::relative_includes::is_nesting_beyond_bound;
use crate::index::lucene::documents::rules::{IndexingRules, format_version, fresh_format_version};
use crate::index::{converting_long, strict_boolean};
use crate::writer::content_edit::changes::NodeChange;
use crate::writer::content_edit::model::{ContentPath, TypedProperty, TypedValue};
use crate::writer::content_edit::problem::{EditError, EditResult};
use crate::writer::index::definition_update::{
    DefinitionEdits, DisablerVerdict, INDEX_VERSION_PROPERTY, STORED_DEFINITION_CHILD,
    clone_visible_state,
};
use crate::writer::index::lucene_reindex::lucene_definition_edits;
use crate::writer::record_writer::SegmentSink;

use super::fulltext_incremental::{IncrementalSubject, write_incrementally};
use super::indexed_nodes::{IndexedNodes, Subject};
use super::lifecycle::Judgement;
use super::old_format::{self, INDEX_RULES};
use super::providers::{Definition, Editor, ILLEGAL_STATE_EXCEPTION, Provided, index_failure};
use super::{
    Cycle, NewWriter, Owner, RebuiltIndex, oak_failure, record_action, refusal, write_property,
};

/// What the in-memory sort may hold before it spills.
pub(super) const SORT_BUDGET_BYTES: usize = 64 * 1024 * 1024;

/// A persisted synchronous Lucene definition, as S6 read it.
pub(super) struct FulltextEditor {
    /// The definition the editor's documents follow: the effective state
    /// (`IndexDefinition.getIndexDefinitionState`, the stored
    /// `:index-definition` when there is one) incrementally, the definition
    /// itself on a rebuild, which `ReindexOperations.apply` builds afresh.
    definition: IndexDefinition,
    rules: IndexingRules,
    /// `indexDefnRewritten`: the effective state was in the old format, so
    /// `ReindexOperations.apply(true)` clones the builder's current state
    /// rather than its base.
    rewritten: bool,
}

/// S6 for a `lucene` definition without `async`:
/// `LuceneIndexEditorProvider.getIndexEditor` →
/// `FulltextIndexEditorContext`'s constructor.
///
/// `createIndexDefinition` writes first — the seed, the refresh and the
/// stored definition — and only then builds the definition, so an
/// `IllegalStateException` out of the build, which `IndexUpdate` catches to
/// skip the definition, leaves those writes in the commit. Then
/// `isOfOldFormat()` rewrites a definition without `indexRules`
/// ([`old_format`](super::old_format)).
pub(super) fn fulltext_editor<Sink: SegmentSink>(
    cycle: &mut Cycle<'_, '_>,
    context: &Definition<'_, '_>,
    new_writer: &mut NewWriter<'_, Sink>,
) -> EditResult<Provided> {
    let index_path = context.index_path;
    let node = context.node;
    create_index_definition(cycle, context, new_writer)?;
    let stored = node.child_node(STORED_DEFINITION_CHILD)?;
    let effective = stored.unwrap_or(*node);
    // The constructor's build, from the effective state: what it throws
    // decides between a skip and a failed commit, on either branch.
    let built = match build(cycle, new_writer, &effective, node, index_path)? {
        Ok(built) => built,
        Err(provided) => return Ok(provided),
    };
    let rewritten = effective.child_node(INDEX_RULES)?.is_none();
    let definition_rewrite = if rewritten && node.child_node(INDEX_RULES)?.is_none() {
        Some(update_definition(cycle, context, new_writer)?)
    } else {
        None
    };
    // A rebuild's documents follow the definition `ReindexOperations.apply`
    // builds from the definition itself — rewritten, when this commit
    // rewrote it.
    let (definition, rules) = if !context.reindex {
        built
    } else if let Some(rewritten_definition) = definition_rewrite {
        let rewritten_definition = NodeState::new(cycle.commit.provider, rewritten_definition);
        match build(cycle, new_writer, &rewritten_definition, node, index_path)? {
            Ok(built) => built,
            Err(_) => return Err(rebuild_build_failure(index_path)),
        }
    } else if stored.is_some() {
        match build(cycle, new_writer, node, node, index_path)? {
            Ok(built) => built,
            Err(_) => return Err(rebuild_build_failure(index_path)),
        }
    } else {
        built
    };
    Ok(Provided::Editor(Editor::SyncFulltext(Box::new(
        FulltextEditor {
            definition,
            rules,
            rewritten,
        },
    ))))
}

/// The definition `ReindexOperations.apply` builds threw what the
/// constructor's build did not: inside the diff, where nothing catches it.
fn rebuild_build_failure(index_path: &str) -> EditError {
    oak_failure(
        index_path,
        ILLEGAL_STATE_EXCEPTION,
        "the definition ReindexOperations.apply builds for the rebuild cannot be read, though \
         its stored :index-definition can",
    )
}

/// `IndexDefinition.Builder.build()` over `state` — the rules Oak
/// synthesizes when `state` has no `indexRules` included — with the
/// version `determineIndexFormatVersion` gives the definition itself.
/// `Err` is what the editor provider returns instead: a skip.
#[allow(
    clippy::type_complexity,
    reason = "the skip is the provider's own answer, beside the definition it would build"
)]
fn build<Sink: SegmentSink>(
    cycle: &Cycle<'_, '_>,
    new_writer: &mut NewWriter<'_, Sink>,
    state: &NodeState<'_>,
    definition_node: &NodeState<'_>,
    index_path: &str,
) -> EditResult<Result<(IndexDefinition, IndexingRules), Provided>> {
    let (definition, deferred) = IndexDefinition::read_deferring_failures(state, index_path)
        .map_err(|error| index_failure(index_path, &error))?;
    if deferred.path_filter.is_some() {
        return Ok(Err(Provided::Skipped));
    }
    // `createIndexRules` for an old-format state, inside the constructor.
    let rules_view =
        match old_format::rules_view(cycle.commit.provider, new_writer, state, index_path)? {
            Ok(view) => view,
            Err(error) => return rules_failure(index_path, error).map(Err),
        };
    let mut warnings = Vec::new();
    let mut rules = match IndexingRules::read_for_synchronous_editor(
        &rules_view,
        index_path,
        &cycle.commit.after_root,
        &mut warnings,
    ) {
        Ok(rules) => rules,
        Err(error) => return rules_failure(index_path, error).map(Err),
    };
    // `Builder.build` computes the version from the definition it was
    // handed, before it picks the stored state to read.
    rules.format_version = format_version(definition_node, index_path)
        .map_err(|error| index_failure(index_path, &error))?;
    Ok(Ok((definition, rules)))
}

/// What reading the rules threw, as `IndexUpdate` meets it: an
/// `IllegalStateException` — a setting `ConfigUtil` cannot read as one
/// value, or a constructor's own check — is caught and the definition
/// skipped for this commit (S6); anything else fails it.
fn rules_failure(index_path: &str, error: IndexError) -> EditResult<Provided> {
    match error {
        IndexError::DefinitionRejected { exception, .. }
            if exception == ILLEGAL_STATE_EXCEPTION =>
        {
            Ok(Provided::Skipped)
        }
        IndexError::ValuePatternFailed { reason, .. }
        | IndexError::NamePatternFailed { reason, .. } => {
            Err(oak_failure(index_path, "PatternSyntaxException", reason))
        }
        IndexError::DefinitionRejected {
            exception, details, ..
        } => Err(oak_failure(index_path, &exception, details)),
        IndexError::UnsupportedDefinition { ref feature, .. }
            if is_nesting_beyond_bound(&error) =>
        {
            Err(refusal("R-java-stack-depth", index_path, feature.clone()))
        }
        IndexError::Refused { rule, reason, .. } => Err(refusal(rule, index_path, reason)),
        // The synchronous reading builds every feature plan 0010's reindex
        // refuses, and an old-format definition is rewritten before it is
        // read, so no other refusal reaches here.
        IndexError::UnsupportedDefinition { feature, .. } => {
            Err(EditError::Store(crate::Error::InvalidFormat {
                details: format!(
                    "{index_path}: the synchronous reading refused what it builds: {feature}"
                ),
            }))
        }
        other => Err(index_failure(index_path, &other)),
    }
}

/// `FulltextIndexEditorContext`'s `:status` writes, over the node plan
/// 0010's rewrite grafted: `configureUniqueId` keeps the `uid` an
/// incremental commit finds and otherwise — a first build, or a rebuild,
/// whose `removeIndexState` dropped `:status` — draws
/// `Clock.SIMPLE.getTimeIncreasing()`; `closeWriter` sets
/// `lastUpdated` to the commit's time, and `reindexCompletionTimestamp`
/// to the same time on a reindex alone — an incremental commit keeps the
/// one it found. Each time is a generated value the batch may pin.
fn settle_status(
    cycle: &mut Cycle<'_, '_>,
    judgement: &Judgement<'_>,
    reindex: bool,
) -> EditResult<()> {
    // On the reindex branch `ReindexOperations.apply` ran `removeIndexState`
    // first, which removes `:status` (it carries no `retainNodeInReindex`):
    // `configureUniqueId` finds no `uid` and draws a new one, even where
    // an earlier build left one.
    let previous = if reindex {
        None
    } else {
        judgement.node.child_node(":status")?
    };
    let previous_string = |name: &str| -> EditResult<Option<String>> {
        Ok(match &previous {
            Some(status) => {
                crate::index::strict_string(status.property(name)?.as_ref()).map(str::to_owned)
            }
            None => None,
        })
    };
    let previous_uid = previous_string("uid")?;
    let previous_completion = match &previous {
        Some(status) => status
            .property("reindexCompletionTimestamp")?
            .and_then(|property| match property.values {
                PropertyValues::Single(crate::content::PropertyValue::Date(text)) => Some(text),
                _ => None,
            }),
        None => None,
    };
    // Recorded at the definition under `:status/<name>`: a hidden node is
    // no content path a `--generated` entry could name.
    let path = ContentPath::parse(&judgement.index_path).unwrap_or_else(|_| ContentPath::root());
    let uid = match previous_uid {
        Some(uid) => uid,
        None => cycle.values.epoch_time(&path, ":status/uid").to_string(),
    };
    let now = cycle.values.time(&path, ":status/lastUpdated");
    let completion = if reindex {
        Some(
            cycle
                .values
                .time(&path, ":status/reindexCompletionTimestamp"),
        )
    } else {
        previous_completion
    };
    let mut status = judgement.segments.clone();
    status.push(":status".to_owned());
    write_property(
        &mut cycle.tree,
        &status,
        "uid",
        Some(TypedProperty::single(TypedValue::String(uid))),
    )?;
    write_property(
        &mut cycle.tree,
        &status,
        "lastUpdated",
        Some(TypedProperty::single(TypedValue::Date(now))),
    )?;
    write_property(
        &mut cycle.tree,
        &status,
        "reindexCompletionTimestamp",
        completion.map(|time| TypedProperty::single(TypedValue::Date(time))),
    )?;
    Ok(())
}

/// `FulltextIndexEditorContext.createIndexDefinition`'s writes: a seed when
/// the definition has none readable as a `LONG`; then, with the stored
/// definition enabled (Oak's default), a strict-`BOOLEAN` `refresh`
/// removed and the base state cloned into `:index-definition` with
/// `creationTimestamp`, the same clone when there is none, or else the
/// seed copied into the existing clone when it is missing there or
/// differs.
///
/// On the reindex branch `removeIndexState` removes whatever this puts
/// under `:index-definition` and the rebuild writes its own, so only the
/// definition's own properties are written there.
fn create_index_definition<Sink: SegmentSink>(
    cycle: &mut Cycle<'_, '_>,
    context: &Definition<'_, '_>,
    new_writer: &mut NewWriter<'_, Sink>,
) -> EditResult<()> {
    let index_path = context.index_path;
    let node = context.node;
    let seed = if let Some(seed) = seed_of(node.property("seed")?.as_ref()) {
        seed
    } else {
        let path = ContentPath::parse(index_path).unwrap_or_else(|_| ContentPath::root());
        let seed = cycle.values.seed(&path, "seed")?;
        write_property(
            &mut cycle.tree,
            context.segments,
            "seed",
            Some(TypedProperty::single(TypedValue::Long(seed))),
        )?;
        record_action(cycle, index_path, format!("seed = {seed}, drawn"));
        seed
    };
    let refresh = strict_boolean(node.property("refresh")?.as_ref());
    if refresh {
        write_property(&mut cycle.tree, context.segments, "refresh", None)?;
    }
    if context.reindex {
        return Ok(());
    }
    match node.child_node(STORED_DEFINITION_CHILD)? {
        Some(stored) if !refresh => {
            if seed_of(stored.property("seed")?.as_ref()) != Some(seed) {
                let mut segments = context.segments.to_vec();
                segments.push(STORED_DEFINITION_CHILD.to_owned());
                write_property(
                    &mut cycle.tree,
                    &segments,
                    "seed",
                    Some(TypedProperty::single(TypedValue::Long(seed))),
                )?;
            }
        }
        _ => {
            let mut writer = new_writer()?;
            let record = clone_visible_state(cycle.commit.provider, &mut writer, node)?;
            writer.finish()?;
            store_definition(cycle, record, index_path, context.segments)?;
        }
    }
    Ok(())
}

/// `getLongPropertyOrNull`: `getValue(Type.LONG)`, with whatever it throws
/// — a multi-valued property, a text that is no number — read as `null`.
fn seed_of(property: Option<&PropertyState>) -> Option<i64> {
    let property = property?;
    if matches!(property.values, PropertyValues::Multiple(_)) {
        return None;
    }
    converting_long(Some(property))
}

/// `IndexDefinition.updateDefinition` on the writable builder: the
/// synthesized `indexRules`, `:version` = `determineIndexFormatVersion`
/// of the base, the five flat settings and `properties` removed. Returns
/// the definition as it now stands, written beside the commit.
fn update_definition<Sink: SegmentSink>(
    cycle: &mut Cycle<'_, '_>,
    context: &Definition<'_, '_>,
    new_writer: &mut NewWriter<'_, Sink>,
) -> EditResult<crate::segment::record::RecordIdentifier> {
    let index_path = context.index_path;
    let node = context.node;
    let synthesized =
        create_index_rules(node, index_path).map_err(|error| index_failure(index_path, &error))?;
    let version =
        format_version(node, index_path).map_err(|error| index_failure(index_path, &error))?;
    let mut writer = new_writer()?;
    let index_rules = old_format::write_index_rules(&mut writer, &synthesized)?;
    let rewritten = old_format::write_rewritten_definition(
        cycle.commit.provider,
        &mut writer,
        node,
        index_rules,
        version,
    )?;
    writer.finish()?;
    let parent: Vec<&str> = context.segments.iter().map(String::as_str).collect();
    cycle.tree.graft(&parent, INDEX_RULES, index_rules)?;
    crate::writer::content_edit::tree::internal::remove_child_at(
        &mut cycle.tree,
        context.segments,
        PROPERTIES_CHILD,
    )?;
    write_property(
        &mut cycle.tree,
        context.segments,
        INDEX_VERSION_PROPERTY,
        Some(TypedProperty::single(TypedValue::Long(version))),
    )?;
    for name in REMOVED_PROPERTIES {
        write_property(&mut cycle.tree, context.segments, name, None)?;
    }
    record_action(
        cycle,
        index_path,
        format!(
            "indexRules written for the old-format definition ({} rule(s), {} property \
             definition(s)), :version = {version}",
            synthesized.node_types.len(),
            synthesized.properties.len()
        ),
    );
    Ok(rewritten)
}

/// The incremental side: what the editor saw change.
pub(super) struct FulltextMaintenance<'judged, 'provider> {
    judgement: &'judged Judgement<'provider>,
    editor: &'judged FulltextEditor,
    indexed: IndexedNodes<'provider>,
}

impl<'judged, 'provider> FulltextMaintenance<'judged, 'provider> {
    pub(super) fn new(
        judgement: &'judged Judgement<'provider>,
        editor: &'judged FulltextEditor,
    ) -> Self {
        Self {
            judgement,
            editor,
            indexed: IndexedNodes::default(),
        }
    }

    /// A change below the owner, outside its `oak:index`.
    pub(super) fn node_changed(&mut self, change: &NodeChange<'provider>, relative: &str) {
        if relative == "/oak:index" || relative.starts_with("/oak:index/") {
            return;
        }
        self.indexed.node_changed(change, relative);
    }

    /// The editor's calls on its writer, replayed over the index
    /// ([`write_incrementally`]): documents for what `leave` indexes,
    /// subtree deletes for what `childNodeDeleted` removes.
    pub(super) fn leave<Sink: SegmentSink>(
        self,
        cycle: &mut Cycle<'_, 'provider>,
        new_writer: &mut NewWriter<'_, Sink>,
        owner: &Owner<'provider>,
    ) -> EditResult<()> {
        let index_path = &self.judgement.index_path;
        let policy = binary_texts(cycle, self.judgement, false)?;
        let maker = DocumentMaker::new(index_path, &self.editor.rules, policy);
        let plan = self.indexed.plan(
            cycle,
            new_writer,
            owner,
            Subject {
                rules: &self.editor.rules,
                path_filter: &self.editor.definition.path_filter,
                index_path,
            },
            &maker,
        )?;
        write_incrementally(
            cycle,
            new_writer,
            self.judgement,
            &IncrementalSubject {
                definition: &self.editor.definition,
                rules: &self.editor.rules,
                analyzer: maker.analyzer(),
            },
            &plan,
        )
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

/// `:index-definition`, cloned from the definition's base state, with
/// `creationTimestamp`.
fn store_definition(
    cycle: &mut Cycle<'_, '_>,
    record: crate::segment::record::RecordIdentifier,
    index_path: &str,
    segments: &[String],
) -> EditResult<()> {
    let parent: Vec<&str> = segments.iter().map(String::as_str).collect();
    cycle.tree.graft(&parent, STORED_DEFINITION_CHILD, record)?;
    let path = ContentPath::parse(index_path).unwrap_or_else(|_| ContentPath::root());
    let now = cycle.values.time(&path, "creationTimestamp");
    let mut stored = segments.to_vec();
    stored.push(STORED_DEFINITION_CHILD.to_owned());
    write_property(
        &mut cycle.tree,
        &stored,
        "creationTimestamp",
        Some(TypedProperty::single(TypedValue::Date(now))),
    )?;
    Ok(())
}

/// Oak's own extraction for the rebuild: the definition's Tika settings,
/// the batch's shared runtime, and the store's blobs — the data store's
/// when one is named.
fn binary_texts(
    cycle: &Cycle<'_, '_>,
    judgement: &Judgement<'_>,
    reindex: bool,
) -> EditResult<BinaryTextPolicy> {
    let index_path = judgement.index_path.as_str();
    let image = ImageTika::for_definition(&judgement.node, index_path)
        .map_err(|error| index_failure(index_path, &error))?;
    let data_store = cycle.values.data_store().cloned();
    let read = move |identifier: &str| {
        crate::writer::content_edit::tree::external_content(data_store.as_ref(), identifier)
            .map_err(|problem| format!("{problem:?}"))
    };
    Ok(
        BinaryTextPolicy::new(BinaryTextFallback::Skip).with_extraction(OakExtraction {
            image: Some(image),
            runtime: cycle.values.extraction(),
            reader: Arc::new(StoreBlobs::with_external(Arc::new(read))),
            reindex,
        }),
    )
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
    let policy = binary_texts(cycle, judgement, reindex)?;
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
    // Removed when the commit's grafts are done: the suggester's files are
    // read from it then.
    let _work = RemovedOnDrop(work.clone());
    let reindexed = super::fulltext_reindex::reindex(
        cycle,
        new_writer,
        judgement,
        (&owner.after, &editor.definition, rules, &policy),
        &work,
    )?;
    let built = reindexed.built;
    // The reindex's `close`: no `lastUpdated` survives `removeIndexState`,
    // so an enabled suggester is built from the new index.
    let suggest = super::suggest_maintenance::for_rebuild(
        (rules, cycle.values),
        index_path,
        &policy,
        (&reindexed.directory, &built.files),
        &work.join("suggester"),
    )?;
    let mut writer = new_writer()?;
    let mut edits = DefinitionEdits::reindexed(DisablerVerdict::Leave, Vec::new());
    lucene_definition_edits(
        cycle.commit.provider,
        &mut writer,
        &judgement.node,
        &built,
        None,
        &mut edits,
    )?;
    if reindex && editor.rewritten {
        // `ReindexOperations.apply(true)`: `:version` set and
        // `indexImportState` removed, then the builder's **current** state
        // cloned — the rewrite, the seed and the reindex bookkeeping of this
        // commit included.
        write_reindex_properties(cycle, judgement, &edits, fresh_version)?;
        let stored = clone_current_state(cycle, new_writer, judgement, &mut writer)?;
        for (name, record) in &mut edits.hidden_children {
            if name == STORED_DEFINITION_CHILD {
                *record = stored;
            }
        }
    }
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
    settle_status(cycle, judgement, reindex)?;
    if let Some(update) = &suggest {
        super::suggest_maintenance::write_reindexed(
            cycle,
            new_writer,
            judgement,
            &editor.definition,
            update,
        )?;
    }
    if reindex {
        write_reindex_properties(cycle, judgement, &edits, fresh_version)?;
    }
    cycle.report.rebuilt.push(RebuiltIndex {
        path: index_path.clone(),
        owner: owner.path.as_str().to_owned(),
        nodes_visited: built.nodes_visited,
        entries: built.documents,
    });
    Ok(())
}

/// The definition's own properties a rebuild rewrites: the removals plan
/// 0010's bookkeeping lists and `:version`.
fn write_reindex_properties(
    cycle: &mut Cycle<'_, '_>,
    judgement: &Judgement<'_>,
    edits: &DefinitionEdits,
    version: i64,
) -> EditResult<()> {
    for name in &edits.property_removals {
        write_property(&mut cycle.tree, &judgement.segments, name, None)?;
    }
    write_property(
        &mut cycle.tree,
        &judgement.segments,
        INDEX_VERSION_PROPERTY,
        Some(TypedProperty::single(TypedValue::Long(version))),
    )
}

/// `NodeStateCloner.cloneVisibleState(definitionBuilder.getNodeState())`:
/// the overlay's definition written as it now stands, then cloned into
/// `writer`.
fn clone_current_state<Sink: SegmentSink>(
    cycle: &mut Cycle<'_, '_>,
    new_writer: &mut NewWriter<'_, Sink>,
    judgement: &Judgement<'_>,
    writer: &mut crate::writer::record_writer::RecordWriter<Sink>,
) -> EditResult<crate::segment::record::RecordIdentifier> {
    let segments: Vec<&str> = judgement.segments.iter().map(String::as_str).collect();
    let mut current_writer = new_writer()?;
    let current = cycle
        .tree
        .write_overlay_node(&segments, &mut current_writer)?
        .unwrap_or_else(|| judgement.node.record_identifier());
    current_writer.finish()?;
    let current = NodeState::new(cycle.commit.provider, current);
    Ok(clone_visible_state(
        cycle.commit.provider,
        writer,
        &current,
    )?)
}

/// A document-time failure: an unparseable `DATE` fails Oak's commit too.
///
/// A document that gives one `:dv` field a second doc-value type is not
/// one: Lucene numbers it and marks it deleted, Oak's
/// `FulltextIndexEditor.addOrUpdate` catches the `IllegalArgumentException`,
/// and froe's writer keeps the same deleted document
/// (`index::lucene::writer::dropped`) without failing.
pub(super) fn sync_lucene_failure(index_path: &str, error: crate::Error) -> EditError {
    match error {
        crate::Error::IndexingStopped {
            rule: Some(rule),
            details,
            ..
        } => EditError::rule(rule, index_path, details),
        crate::Error::IndexingStopped {
            rule: None,
            exception,
            details,
        } => oak_failure(
            index_path,
            exception.as_deref().unwrap_or("RuntimeException"),
            details,
        ),
        crate::Error::InvalidFormat { details } => {
            oak_failure(index_path, "RuntimeException", details)
        }
        // A read-only 4.x codec's writer throws out of `IndexWriter`.
        crate::Error::LuceneCodecCannotWrite { .. } => oak_failure(
            index_path,
            "UnsupportedOperationException",
            crate::index::lucene::writer::READ_ONLY_CODEC_MESSAGE,
        ),
        other => EditError::Store(other),
    }
}

/// A fresh private directory for the segment and the spill runs.
pub(super) fn scratch_directory() -> EditResult<std::path::PathBuf> {
    const MAX_ATTEMPTS: usize = 32;
    let base = std::env::temp_dir();
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    for attempt in 1..=MAX_ATTEMPTS {
        let path = base.join(format!(
            "froe-sync-lucene-{}-{:08x}{:08x}",
            std::process::id(),
            crate::writer::identifier_generator::random_u32(),
            crate::writer::identifier_generator::random_u32()
        ));
        match builder.create(&path) {
            Ok(()) => return Ok(path),
            Err(error)
                if error.kind() == std::io::ErrorKind::AlreadyExists && attempt < MAX_ATTEMPTS => {}
            Err(error) => return Err(crate::Error::from(error).into()),
        }
    }
    Err(crate::Error::from(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "failed to create a unique scratch directory",
    ))
    .into())
}

/// A scratch directory removed when it goes out of scope.
pub(super) struct RemovedOnDrop(pub(super) std::path::PathBuf);

impl Drop for RemovedOnDrop {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[test]
    fn scratch_directory_has_private_mode_0700() {
        use std::os::unix::fs::PermissionsExt as _;

        let guard = super::RemovedOnDrop(super::scratch_directory().unwrap());
        let metadata = std::fs::symlink_metadata(&guard.0).unwrap();
        assert!(metadata.file_type().is_dir());
        assert_eq!(metadata.permissions().mode() & 0o777, 0o700);
    }
}
