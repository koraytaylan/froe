//! A `lucene` definition whose `async` holds `nrt` or `sync`, in the
//! synchronous cycle (`write-index-lifecycle.md` §6.5): nothing of its
//! document path reaches the repository, and its one persisted effect is
//! `PropertyIndexUpdateCallback`'s `:property-index` for the property
//! definitions marked `sync` or `unique`, with
//! `UniquenessConstraintValidator`'s check on the way out.
//!
//! The definition consulted is the stored `:index-definition` when there is
//! one (§6.5 item 4), read against `after`'s node types. The callback fires
//! at a node the path filter includes and a rule applies to, for each
//! changed property the rule configures as `sync`, and — through the
//! editor's aggregate matchers ([`aggregates`]) — at an aggregate's root
//! for each changed property a relative `sync` definition reaches; the
//! second store of the uniqueness check is [`stored_paths_for_term`] over
//! the persisted `:data`.

pub(super) mod aggregates;

use std::collections::BTreeSet;
use std::rc::Rc;

use crate::content::node::{NodeState, PropertyState};
use crate::index::definition::IndexDefinition;
use crate::index::lucene::documents::relative_includes::is_nesting_beyond_bound;
use crate::index::lucene::documents::rules::{IndexingRule, IndexingRules, PropertyDefinition};
use crate::index::lucene::term_lookup::stored_paths_for_term;
use crate::index::property::key_encoding::java_keys_for_property;
use crate::index::{IndexError, converting_strings};
use crate::java_hash::{JavaHashMap, JavaHashSet};
use crate::writer::content_edit::changes::NodeChange;
use crate::writer::content_edit::model::{ContentPath, TypedProperty, TypedValue};
use crate::writer::content_edit::problem::EditResult;
use crate::writer::content_edit::snapshot::node_at;
use crate::writer::content_edit::tree::internal::property_at;

use self::aggregates::{Level, Walk};
use super::lifecycle::Judgement;
use super::providers::{Definition, Editor, ILLEGAL_STATE_EXCEPTION, Provided, index_failure};
use super::storage;
use super::{Cycle, NewWriter, Owner, delta_for, oak_failure, refusal, write_property};
use crate::writer::record_writer::SegmentSink;

/// `PropertyIndexUtil.PROPERTY_INDEX`.
const PROPERTY_INDEX: &str = ":property-index";

/// `LuceneIndexPropertyQuery`'s hit count.
const LUCENE_HITS: usize = 10;

/// What S6 read of a hybrid definition.
pub(super) struct HybridEditor {
    /// The definition, as the effective state reads.
    definition: IndexDefinition,
    /// Its rules.
    rules: IndexingRules,
    /// Whether a property definition is `sync` or `unique`.
    has_sync: bool,
}

/// `LuceneIndexEditorProvider.getIndexEditor`, for a definition with `nrt`
/// or `sync`: the effective state, the old-format failure (F-9), the
/// definition's build (F-7, F-12).
///
/// F-9 is Oak's own failure, not a refusal: `FulltextIndexEditorContext`'s
/// constructor calls `IndexDefinition.updateDefinition` for an old-format
/// definition whatever the branch, and on this one the builder is the
/// `ReadOnlyBuilder` the provider wraps the definition in, whose
/// `setChildNode` throws (`oak-lucene` 1.90.0,
/// `LuceneIndexEditorProvider.getIndexEditor`).
/// What `ReadOnlyBuilder.unsupported()` throws (`oak-store-spi` 1.90.0):
/// Oak's own class, spelled as Oak spells it, a subclass of
/// `UnsupportedOperationException`.
const READ_ONLY_BUILDER: &str = "ReadyOnlyBuilderException";

pub(super) fn hybrid_editor<Sink: SegmentSink>(
    cycle: &mut Cycle<'_, '_>,
    context: &Definition<'_, '_>,
    new_writer: &mut NewWriter<'_, Sink>,
) -> EditResult<Provided> {
    let index_path = context.index_path;
    let effective = match context.node.child_node(":index-definition")? {
        Some(stored) => stored,
        None => *context.node,
    };
    // `isOfOldFormat()` asks the effective state, and `updateDefinition`
    // writes only when the definition's own base state has no rules
    // either: then it meets the `ReadOnlyBuilder`. A stored old-format
    // clone under a definition that has rules is read as Oak's constructor
    // reads it, with the rules `createIndexRules` builds in memory.
    let old_format = effective.child_node("indexRules")?.is_none();
    if old_format && context.node.child_node("indexRules")?.is_none() {
        return Err(oak_failure(
            index_path,
            READ_ONLY_BUILDER,
            "This builder is read-only. (the definition has no indexRules, so Oak's \
             IndexDefinition.updateDefinition rewrites it on a ReadOnlyBuilder)",
        ));
    }
    let effective = match super::old_format::rules_view(
        cycle.commit.provider,
        new_writer,
        &effective,
        index_path,
    )? {
        Ok(view) => view,
        Err(IndexError::DefinitionRejected { exception, .. })
            if exception == ILLEGAL_STATE_EXCEPTION =>
        {
            return Ok(Provided::Skipped);
        }
        Err(error) => return Err(rules_failure(index_path, &error)),
    };
    let (definition, deferred) = IndexDefinition::read_deferring_failures(&effective, index_path)
        .map_err(|error| index_failure(index_path, &error))?;
    if deferred.path_filter.is_some() {
        return Ok(Provided::Skipped);
    }
    let mut warnings = Vec::new();
    let rules = match IndexingRules::read_rules_only(
        &effective,
        index_path,
        &cycle.commit.after_root,
        &mut warnings,
    ) {
        // `IndexUpdate`'s `catch (IllegalStateException e)` around
        // `getIndexEditor`: the definition is skipped for this commit.
        Err(IndexError::DefinitionRejected { exception, .. })
            if exception == ILLEGAL_STATE_EXCEPTION =>
        {
            return Ok(Provided::Skipped);
        }
        read => read.map_err(|error| rules_failure(index_path, &error))?,
    };
    // `hasSyncPropertyDefinitions`: a function's arguments are not in it,
    // the synthesized node-type definitions are.
    let has_sync = rules
        .rules
        .iter()
        .flat_map(IndexingRule::definitions)
        .any(|property| property.sync);
    Ok(Provided::Editor(Editor::Hybrid(Box::new(HybridEditor {
        definition,
        rules,
        has_sync,
    }))))
}

/// A rules read that fails: a pattern Java cannot compile is F-7, a
/// definition Oak's own constructors throw on is that exception (F-12); a
/// function nested past what froe vouches for is `R-java-stack-depth`.
///
/// An old-format definition never gets here: `hybrid_editor` fails it
/// first as Oak does (F-9 — `updateDefinition` on the `ReadOnlyBuilder`
/// throws `UnsupportedOperationException`), and the callback's reading
/// refuses nothing else.
fn rules_failure(
    index_path: &str,
    error: &IndexError,
) -> crate::writer::content_edit::problem::EditError {
    match error {
        IndexError::ValuePatternFailed { reason, .. }
        | IndexError::NamePatternFailed { reason, .. } => {
            oak_failure(index_path, "PatternSyntaxException", reason)
        }
        IndexError::DefinitionRejected {
            exception, details, ..
        } => oak_failure(index_path, exception, details),
        IndexError::UnsupportedDefinition { feature, .. } if is_nesting_beyond_bound(error) => {
            refusal("R-java-stack-depth", index_path, feature.clone())
        }
        IndexError::Refused { rule, reason, .. } => refusal(rule, index_path, reason.clone()),
        other => index_failure(index_path, other),
    }
}

/// A unique key the callback inserted, for the validator.
struct UniqueKey {
    relative_path: String,
    key: String,
}

/// `UniquenessConstraintValidator.uniqueKeys`, a commons-collections4
/// 4.5.0 `HashSetValuedHashMap`: a `HashMap` presized for 16 from each
/// property's relative path to a `HashSet` presized for 3
/// (`DEFAULT_INITIAL_MAP_CAPACITY`, `DEFAULT_INITIAL_SET_CAPACITY`), which
/// `putAll(key, afterKeys)` fills in `afterKeys`'s order and `entries()`
/// walks key by key, each key's values in its set's order.
struct UniqueKeys {
    map: JavaHashMap<JavaHashSet>,
}

impl Default for UniqueKeys {
    fn default() -> Self {
        Self {
            map: JavaHashMap::with_initial_capacity(UNIQUE_MAP_CAPACITY),
        }
    }
}

impl UniqueKeys {
    /// `putAll(propertyRelativePath, afterKeys)`: nothing for an empty
    /// `afterKeys`, otherwise the path's set, created on first use, takes
    /// each key.
    fn put_all(&mut self, relative_path: &str, keys: &JavaHashSet) {
        if keys.is_empty() {
            return;
        }
        if !self.map.contains_key(relative_path) {
            self.map.insert(
                relative_path.to_owned(),
                JavaHashSet::with_initial_capacity(UNIQUE_SET_CAPACITY),
            );
        }
        if let Some(set) = self.map.get_mut(relative_path) {
            for key in keys.iter() {
                set.insert(key.to_owned());
            }
        }
    }

    /// `entries()`, in the map's order.
    fn entries(&self) -> Vec<UniqueKey> {
        self.map
            .iter()
            .flat_map(|(relative_path, keys)| {
                keys.iter().map(move |key| UniqueKey {
                    relative_path: relative_path.to_owned(),
                    key: key.to_owned(),
                })
            })
            .collect()
    }
}

/// `HashSetValuedHashMap.DEFAULT_INITIAL_MAP_CAPACITY`.
const UNIQUE_MAP_CAPACITY: usize = 16;

/// `HashSetValuedHashMap.DEFAULT_INITIAL_SET_CAPACITY`.
const UNIQUE_SET_CAPACITY: usize = 3;

/// One hybrid definition's callback at its owner.
pub(super) struct HybridMaintenance<'judged, 'provider> {
    judgement: &'judged Judgement<'provider>,
    editor: &'judged HybridEditor,
    owner: &'judged Owner<'provider>,
    /// `updateTime`, drawn on the first unique insert.
    update_time: Option<i64>,
    unique_keys: UniqueKeys,
    added: Vec<storage::IndexEntry>,
    removed: Vec<storage::IndexEntry>,
    /// The editors of the walk below the owner.
    walk: Walk<'judged>,
}

impl<'judged, 'provider> HybridMaintenance<'judged, 'provider> {
    /// `FulltextIndexEditor.enter`: an owner entered as an addition makes
    /// the editor reindex, which a `ReadOnlyBuilder` refuses (F-8).
    pub(super) fn enter(
        judgement: &'judged Judgement<'provider>,
        editor: &'judged HybridEditor,
        owner: &'judged Owner<'provider>,
    ) -> EditResult<Self> {
        if owner.before.is_none() {
            return Err(oak_failure(
                &judgement.index_path,
                READ_ONLY_BUILDER,
                "This builder is read-only. (the definition's owner arrives in this commit, so \
                 its fulltext editor enters reindex mode and ReindexOperations writes to a \
                 ReadOnlyBuilder)",
            ));
        }
        Ok(Self {
            judgement,
            editor,
            owner,
            update_time: None,
            unique_keys: UniqueKeys::default(),
            added: Vec::new(),
            removed: Vec::new(),
            walk: Walk::new(
                &editor.rules,
                &editor.definition.path_filter,
                &judgement.index_path,
                &owner.path,
            ),
        })
    }

    /// The editor Oak's walk has at `relative`, with its matchers.
    fn level(
        &mut self,
        cycle: &Cycle<'_, '_>,
        relative: &str,
    ) -> EditResult<Option<Rc<Level<'judged>>>> {
        self.walk
            .level(cycle.commit.before_root, cycle.commit.after_root, relative)
    }

    /// `propertyAdded/Changed/Deleted` at one reported node.
    pub(super) fn node_changed(
        &mut self,
        cycle: &mut Cycle<'_, '_>,
        change: &NodeChange<'_>,
        relative: &str,
    ) -> EditResult<()> {
        if !self.editor.has_sync {
            return Ok(());
        }
        // A removed node has an editor only while an aggregate matcher
        // survives into it; `enter` then reads its rule from `before`.
        let Some(level) = self.level(cycle, relative)? else {
            return Ok(());
        };
        if level.rule.is_none() && level.matched.is_empty() {
            return Ok(());
        }
        let index_path = self.judgement.index_path.clone();
        let mut names: BTreeSet<String> = BTreeSet::new();
        for state in [change.before.as_ref(), change.after.as_ref()]
            .into_iter()
            .flatten()
        {
            for property in state.properties()? {
                if !property.name.starts_with(':') {
                    names.insert(property.name);
                }
            }
        }
        for name in names {
            let before = match &change.before {
                Some(state) => state.property(&name)?,
                None => None,
            };
            let after_state = match &change.after {
                Some(state) => state.property(&name)?,
                None => None,
            };
            if before == after_state {
                continue;
            }
            if let Some(rule) = level.rule
                && let Some(property) = rule
                    .config_of(&name)
                    .map_err(|error| index_failure(&index_path, &error))?
                && property.sync
            {
                self.property_updated(
                    cycle,
                    relative,
                    &name,
                    property,
                    before.as_ref(),
                    after_state.as_ref(),
                )?;
            }
            for matcher in &level.matched {
                let Some(include) = matcher.property_include() else {
                    continue;
                };
                if !include
                    .aggregates_property(&name)
                    .map_err(|error| index_failure(&index_path, &error))?
                    || !include.definition.sync
                {
                    continue;
                }
                let property_path = match matcher.path() {
                    Some(path) => format!("{path}/{name}"),
                    None => name.clone(),
                };
                self.property_updated(
                    cycle,
                    &matcher.root,
                    &property_path,
                    &include.definition,
                    before.as_ref(),
                    after_state.as_ref(),
                )?;
            }
        }
        Ok(())
    }

    /// `PropertyIndexUpdateCallback.propertyUpdated`.
    fn property_updated(
        &mut self,
        cycle: &mut Cycle<'_, '_>,
        relative: &str,
        name: &str,
        property: &PropertyDefinition,
        before: Option<&PropertyState>,
        after: Option<&PropertyState>,
    ) -> EditResult<()> {
        let index_path = self.judgement.index_path.clone();
        // `getValueKeys`: each side's keys in the `HashSet` Oak iterates.
        let encode = |state: Option<&PropertyState>| -> EditResult<JavaHashSet> {
            match state {
                Some(state) => java_keys_for_property(state, &property.value_pattern, &index_path)
                    .map_err(|error| index_failure(&index_path, &error)),
                None => Ok(JavaHashSet::new()),
            }
        };
        let mut before_keys = encode(before)?;
        let mut after_keys = encode(after)?;
        // `retainAll` and the two `removeAll`s only remove: what is left
        // keeps its iteration order.
        let shared: Vec<String> = before_keys
            .iter()
            .filter(|key| after_keys.contains(key))
            .map(str::to_owned)
            .collect();
        for key in &shared {
            before_keys.remove(key);
            after_keys.remove(key);
        }
        if before_keys.is_empty() && after_keys.is_empty() {
            return Ok(());
        }
        let node_name = name.replace('/', "_");
        let mut base = self.judgement.segments.clone();
        base.push(PROPERTY_INDEX.to_owned());
        let created = ensure_created(cycle, &base)?;
        if created {
            write_property(
                &mut cycle.tree,
                &base,
                "retainNodeInReindex",
                Some(TypedProperty::single(TypedValue::Boolean(true))),
            )?;
        }
        let mut property_node = base.clone();
        property_node.push(node_name.clone());
        let new_property_node = ensure_created(cycle, &property_node)?;
        let absolute = self.owner.absolute(relative);
        if property.unique {
            if new_property_node {
                set_string(cycle, &property_node, "storageType", "unique")?;
            }
            self.unique_update(
                cycle,
                &base,
                &node_name,
                relative,
                &before_keys,
                &after_keys,
                name,
            )?;
        } else {
            if new_property_node {
                set_string(cycle, &property_node, "head", "1")?;
                set_string(cycle, &property_node, "storageType", "contentMirror")?;
            }
            let head = match property_at(&mut cycle.tree, &property_node, "head")? {
                Some(head)
                    if head.property_type() == crate::content::property::PropertyType::String =>
                {
                    match head.values() {
                        [TypedValue::String(head)] => head.clone(),
                        _ => String::new(),
                    }
                }
                _ => {
                    return Err(oak_failure(
                        &index_path,
                        "NullPointerException",
                        format!("{PROPERTY_INDEX}/{node_name} has no head"),
                    ));
                }
            };
            let segments: Vec<&str> = property_node.iter().map(String::as_str).collect();
            for key in after_keys.iter() {
                storage::insert(&mut cycle.tree, &segments, &head, key, relative, false)?;
                self.added
                    .push(storage::IndexEntry::new(key.to_owned(), &absolute));
            }
        }
        Ok(())
    }

    /// The unique strategy's remove-then-insert, `jcr:created` after every
    /// insert.
    #[expect(
        clippy::too_many_arguments,
        reason = "the callback's own inputs, passed through rather than re-derived"
    )]
    fn unique_update(
        &mut self,
        cycle: &mut Cycle<'_, '_>,
        base: &[String],
        node_name: &str,
        relative: &str,
        before_keys: &JavaHashSet,
        after_keys: &JavaHashSet,
        property_name: &str,
    ) -> EditResult<()> {
        let segments: Vec<&str> = base.iter().map(String::as_str).collect();
        let absolute = self.owner.absolute(relative);
        for key in before_keys.iter() {
            storage::remove(&mut cycle.tree, &segments, node_name, key, relative, true)?;
            self.removed
                .push(storage::IndexEntry::new(key.to_owned(), &absolute));
        }
        for key in after_keys.iter() {
            let key = key.to_owned();
            storage::insert(&mut cycle.tree, &segments, node_name, &key, relative, true)?;
            let time = if let Some(time) = self.update_time {
                time
            } else {
                let path = ContentPath::parse(&self.judgement.index_path)
                    .unwrap_or_else(|_| ContentPath::root());
                let time = cycle.values.epoch_time(&path, "jcr:created");
                self.update_time = Some(time);
                time
            };
            let mut key_node = base.to_vec();
            key_node.push(node_name.to_owned());
            key_node.push(key.clone());
            write_property(
                &mut cycle.tree,
                &key_node,
                "jcr:created",
                Some(TypedProperty::single(TypedValue::Long(time))),
            )?;
            self.added.push(storage::IndexEntry::new(key, &absolute));
        }
        self.unique_keys.put_all(property_name, after_keys);
        Ok(())
    }

    /// The root editor's `leave`: `UniquenessConstraintValidator.validate`.
    pub(super) fn leave(self, cycle: &mut Cycle<'_, '_>) -> EditResult<()> {
        for unique in &self.unique_keys.entries() {
            self.validate(cycle, unique)?;
        }
        if !self.added.is_empty() || !self.removed.is_empty() {
            let delta = delta_for(&mut cycle.report, &self.judgement.index_path);
            delta.removed.extend(self.removed);
            delta.added.extend(self.added);
        }
        Ok(())
    }

    fn validate(&self, cycle: &mut Cycle<'_, '_>, unique: &UniqueKey) -> EditResult<()> {
        let index_path = &self.judgement.index_path;
        let node_name = unique.relative_path.replace('/', "_");
        let mut base: Vec<&str> = self.judgement.segments.iter().map(String::as_str).collect();
        base.push(PROPERTY_INDEX);
        let mut storage_segments = base.clone();
        storage_segments.push(&node_name);
        let mut key_segments: Vec<String> = storage_segments
            .iter()
            .map(|segment| (*segment).to_owned())
            .collect();
        key_segments.push(unique.key.clone());
        if property_at(&mut cycle.tree, &key_segments, "entry")?.is_none() {
            return Err(oak_failure(
                index_path,
                "NullPointerException",
                format!(
                    "{PROPERTY_INDEX}/{node_name}/{} has no entry when the uniqueness check \
                     reads it",
                    unique.key
                ),
            ));
        }
        let mut paths = storage::unique_entries(&mut cycle.tree, &base, &node_name, &unique.key)?;
        let stored = stored_paths_for_term(
            cycle.commit.provider,
            &self.judgement.node,
            &self.editor.definition,
            &unique.relative_path,
            &unique.key,
            LUCENE_HITS,
        )
        .map_err(|error| index_failure(index_path, &error))?;
        for path in stored {
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
        if paths.len() <= 1 {
            return Ok(());
        }
        // `getValidPaths` fills a `HashSet`, which is the order the message
        // lists them in.
        let mut valid = JavaHashSet::new();
        for path in paths {
            if carries_key(cycle.commit.after_root, &path, unique)? {
                valid.insert(path);
            }
        }
        if valid.len() > 1 {
            return Err(crate::writer::content_edit::problem::EditError::rule(
                "IndexUpdate",
                index_path.as_str(),
                format!(
                    "constraint 30: Uniqueness constraint violated for property [{}] with value \
                     [{}] for index [{index_path}]. Indexed paths [{}]",
                    unique.relative_path,
                    unique.key,
                    valid.iter().collect::<Vec<_>>().join(", ")
                ),
            ));
        }
        Ok(())
    }
}

/// `UniquenessConstraintValidator.getValidPaths` for one path: the node at
/// `path` — resolved from the repository root, as Oak resolves it for every
/// owner — exists in `after`, and the property at the relative path below
/// it has a value whose `Type.STRINGS` conversion **equals the key**. Oak
/// compares the stored string with the encoded key, not the value's own
/// encoding and with no value pattern, so a value the key encoding changes
/// never counts.
fn carries_key(root: NodeState<'_>, path: &str, unique: &UniqueKey) -> EditResult<bool> {
    let Ok(content_path) = ContentPath::parse(path) else {
        return Ok(false);
    };
    let Some(mut node) = node_at(root, &content_path)? else {
        return Ok(false);
    };
    let mut steps: Vec<&str> = unique.relative_path.split('/').collect();
    let name = steps.pop().unwrap_or_default();
    for step in steps.into_iter().filter(|step| !step.is_empty()) {
        let Some(child) = node.child_node(step)? else {
            return Ok(false);
        };
        node = child;
    }
    Ok(converting_strings(node.property(name)?.as_ref()).contains(&unique.key))
}

/// `child(name)`: creates the overlay node, saying whether it was absent.
fn ensure_created(cycle: &mut Cycle<'_, '_>, segments: &[String]) -> EditResult<bool> {
    let borrowed: Vec<&str> = segments.iter().map(String::as_str).collect();
    let existed = cycle.tree.node_at_segments(&borrowed, false)?.is_some();
    cycle.tree.node_at_segments(&borrowed, true)?;
    Ok(!existed)
}

fn set_string(
    cycle: &mut Cycle<'_, '_>,
    segments: &[String],
    name: &str,
    value: &str,
) -> EditResult<()> {
    write_property(
        &mut cycle.tree,
        segments,
        name,
        Some(TypedProperty::single(TypedValue::String(value.to_owned()))),
    )
}
