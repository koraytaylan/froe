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
//! The S6 bookkeeping is Oak's: a drawn `seed` when there is none, a
//! `:index-definition` clone when there is none or `refresh` is set, the
//! seed copied into an existing clone, and a definition without
//! `indexRules` rewritten by `IndexDefinition.updateDefinition`. froe
//! runs no Tika: a binary's text is what [`ImageTika`] decides the pinned
//! image yields without parsing, and a commit whose rebuild needs any other
//! parse is refused naming the parser.

use std::collections::BTreeMap;

use crate::content::BinaryValue;
use crate::content::node::{NodeState, PropertyState, PropertyValues};
use crate::content::property::{PropertyType, PropertyValue};
use crate::content::value::read_binary_content;
use crate::external_sort::{RunLocation, SortBudget};
use crate::index::IndexError;
use crate::index::definition::IndexDefinition;
use crate::index::lucene::documents::binaries::{BinaryTextFallback, BinaryTextPolicy};
use crate::index::lucene::documents::image_tika::{Binary, Extraction, ImageTika};
use crate::index::lucene::documents::old_format::{
    PROPERTIES_CHILD, REMOVED_PROPERTIES, create_index_rules,
};
use crate::index::lucene::documents::relative_includes::is_nesting_beyond_bound;
use crate::index::lucene::documents::rules::{IndexingRules, format_version, fresh_format_version};
use crate::index::path_filter::PathVerdict;
use crate::index::{converting_long, strict_boolean, strict_string, values_of};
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
use super::old_format::{self, INDEX_RULES};
use super::providers::{Definition, Editor, ILLEGAL_STATE_EXCEPTION, Provided, index_failure};
use super::{
    Cycle, NewWriter, Owner, RebuiltIndex, oak_failure, record_action, refusal, write_property,
};

/// What the in-memory sort may hold before it spills.
const SORT_BUDGET_BYTES: usize = 64 * 1024 * 1024;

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
        IndexError::UnsupportedDefinition { feature, .. } => Err(refusal(
            "R-sync-lucene",
            index_path,
            format!("plan 0010's reindex does not reproduce this definition: {feature}"),
        )),
        other => Err(index_failure(index_path, &other)),
    }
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

    /// The whole rebuild, when a document could have changed.
    pub(super) fn leave<Sink: SegmentSink>(
        self,
        cycle: &mut Cycle<'_, '_>,
        new_writer: &mut NewWriter<'_, Sink>,
        owner: &Owner<'_>,
    ) -> EditResult<()> {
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
    // The rule, then the reason.
    let mut refused: Option<(&str, String)> = None;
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
                let length = declared_length(binary);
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
                    if let Some((rule, reason)) = extraction_refusal(&extraction) {
                        refused = Some((
                            rule,
                            format!("the binary at {path}/{}: {reason}", property.name),
                        ));
                        return Ok(());
                    }
                    if let Some((_, earlier)) = decided.get(&key)
                        && *earlier != extraction
                    {
                        refused = Some((
                            "R-sync-lucene",
                            format!(
                                "the binary at {path}/{} yields different text under the \
                                 jcr:mimeType of different nodes",
                                property.name
                            ),
                        ));
                        return Ok(());
                    }
                    decided.insert(key, (binary.clone(), extraction));
                }
            }
        }
        Ok(())
    })?;
    if let Some((rule, reason)) = refused {
        return Err(refusal(
            rule,
            index_path,
            format!("rebuilding it would extract text froe does not reproduce — {reason}"),
        ));
    }
    let mut policy = BinaryTextPolicy::new(BinaryTextFallback::Skip);
    for (value, extraction) in decided.into_values() {
        let text = match extraction {
            Extraction::Text(text) => Some(text),
            Extraction::Nothing | Extraction::Refused(_) | Extraction::ParserOutput(_) => None,
        };
        policy = policy.with_known_text(&value, text);
    }
    Ok(policy)
}

/// A binary's length as its record or blob identifier states it.
fn declared_length(binary: &BinaryValue) -> Option<u64> {
    match binary {
        BinaryValue::Inline { length, .. } => Some(*length),
        BinaryValue::External { blob_identifier } => blob_identifier
            .rsplit_once('#')
            .and_then(|(_, length)| length.parse().ok()),
    }
}

/// The rule an extraction froe does not reproduce is refused under, and
/// why: a parser's own output is the decided `R-tika-parser`, anything
/// else not yet built.
fn extraction_refusal(extraction: &Extraction) -> Option<(&'static str, &str)> {
    match extraction {
        Extraction::Refused(reason) => Some(("R-sync-lucene", reason)),
        Extraction::ParserOutput(reason) => Some(("R-tika-parser", reason)),
        Extraction::Nothing | Extraction::Text(_) => None,
    }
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
fn sync_lucene_failure(index_path: &str, error: crate::Error) -> EditError {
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
