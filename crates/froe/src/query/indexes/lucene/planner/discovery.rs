//! Finding and opening the Lucene definitions a filter may use (QI §3.1):
//! `IndexLookup.collectIndexNodePaths` and `IndexTracker.acquireIndexNode`
//! (oak-search and oak-lucene 1.90.0, Apache-2.0), with what an exception
//! while opening or planning one does.

use super::statistics::IndexStatistics;
use super::{
    DEFAULT_FUNCTION_NAME, LuceneDefinition, NATIVE_PREFIX, OAK_INDEX, STORED_DEFINITION,
    TYPE_LUCENE,
};
use crate::content::node::NodeState;
use crate::index::IndexError;
use crate::index::definition::IndexDefinition;
use crate::index::lucene::directory::{OakDirectory, QUERY_EXTERNAL_BLOB_RULE};
use crate::index::lucene::documents::config_util::Reader;
use crate::index::lucene::documents::relative_includes::is_nesting_beyond_bound;
use crate::index::lucene::documents::relative_includes::{
    MIXIN_TYPES, PRIMARY_TYPE, node_type_definition,
};
use crate::index::lucene::documents::rules::{
    IndexingRule, IndexingRules, PropertyDefinition, fold_case, format_version,
};
use crate::index::lucene::search::api::SearchError;
use crate::index::lucene::search::reader::segment::index_error;
use crate::index::lucene::search::reader::view::IndexReaderView;
use crate::index::lucene::{INDEX_DATA_CHILD_NAME, SUGGEST_DATA_CHILD_NAME};
use crate::index::{converting_strings, strict_string};
use crate::java_hash::JavaHashSet;
use crate::query::QueryError;
use crate::query::indexes::property::unreadable;
use crate::query::model::index_api::QueryContext;
use crate::regex::RegexError;

/// An opened index node: the definition and its searcher's statistics.
#[derive(Debug, Clone)]
pub(crate) struct IndexNode {
    /// The definition.
    pub(crate) definition: LuceneDefinition,
    /// `getIndexStatistics()`.
    pub(crate) statistics: IndexStatistics,
}

/// `new IndexLookup(root, LUCENE_INDEX_DEFINITION_PREDICATE)
/// .collectIndexNodePaths(filter)`: the `lucene` definitions under
/// `/oak:index` and under `oak:index` of every ancestor of `filter_path`
/// and of the path itself, as a `HashSet`.
///
/// # Errors
///
/// A record that cannot be read.
pub(crate) fn index_node_paths(
    root: &NodeState<'_>,
    filter_path: &str,
) -> Result<JavaHashSet<String>, QueryError> {
    let mut paths = JavaHashSet::new();
    collect_definitions(Some(*root), "/", &mut paths)?;
    let mut node = Some(*root);
    let mut parent = String::new();
    for element in filter_path.split('/').filter(|element| !element.is_empty()) {
        node = match node {
            Some(state) => state
                .child_node(element)
                .map_err(|error| unreadable(&error))?,
            None => None,
        };
        parent.push('/');
        parent.push_str(element);
        collect_definitions(node, &parent, &mut paths)?;
    }
    Ok(paths)
}

/// `IndexLookup.collectIndexNodePaths(nodeState, parentPath, paths)`.
fn collect_definitions(
    node: Option<NodeState<'_>>,
    parent: &str,
    paths: &mut JavaHashSet<String>,
) -> Result<(), QueryError> {
    let Some(node) = node else {
        return Ok(());
    };
    let Some(index) = node
        .child_node(OAK_INDEX)
        .map_err(|error| unreadable(&error))?
    else {
        return Ok(());
    };
    for (name, definition) in index
        .child_node_entries()
        .map_err(|error| unreadable(&error))?
    {
        if is_lucene_definition(&definition)? {
            // `PathUtils.concat(parentPath, "oak:index", name)`.
            let path = if parent == "/" {
                format!("/{OAK_INDEX}/{name}")
            } else {
                format!("{parent}/{OAK_INDEX}/{name}")
            };
            paths.insert(path);
        }
    }
    Ok(())
}

/// `TYPE_LUCENE.equals(state.getString("type"))`: a single `STRING`.
fn is_lucene_definition(node: &NodeState<'_>) -> Result<bool, QueryError> {
    let property = node.property("type").map_err(|error| unreadable(&error))?;
    Ok(strict_string(property.as_ref()) == Some(TYPE_LUCENE))
}

/// `IndexTracker.acquireIndexNode(path)` on a freshly started JVM: the
/// definition and its searcher's statistics, or `None` where Oak has no
/// index node — the definition cannot be opened (marked bad), it is of
/// format V1 (it never plans here, QI §3.2 gate 3), or it has no `:data`
/// and is not a hybrid definition waiting for its first cycle
/// (QI §3.1.1).
///
/// # Errors
///
/// froe's refusals, as [`plans`] lists them.
pub(crate) fn index_node(
    cx: &QueryContext<'_>,
    path: &str,
) -> Result<Option<IndexNode>, QueryError> {
    let mut node = cx.root;
    for element in path.split('/').filter(|element| !element.is_empty()) {
        match node
            .child_node(element)
            .map_err(|error| unreadable(&error))?
        {
            Some(child) => node = child,
            None => return Ok(None),
        }
    }
    if !is_lucene_definition(&node)? {
        return Ok(None);
    }
    let definition = match read_definition(cx, &node, path) {
        Ok(Some(definition)) => definition,
        Ok(None) => return Ok(None),
        Err(error) => return failure(&error).map(|()| None),
    };
    // `DefaultIndexReaderFactory.createReader`: `:data` under the
    // definition node itself, through `OakDirectory`.
    let directory = match OakDirectory::open_with_data_store(
        cx.provider,
        &node,
        &definition.definition,
        INDEX_DATA_CHILD_NAME,
        cx.data_store,
    ) {
        Ok(directory) => directory,
        Err(error) => return directory_failure(&error, cx).map(|()| None),
    };
    let statistics = if let Some(directory) = &directory {
        match IndexReaderView::open(directory) {
            // `DirectoryReader.open` throws `IndexNotFoundException`.
            Ok(None) => return Ok(None),
            Ok(Some(reader)) => IndexStatistics::of(Some(&reader)),
            Err(error) => return search_failure(&error, cx).map(|()| None),
        }
    } else {
        // No reader: a manager only for a near-real-time or synchronous
        // definition whose lane has not run (`hasAsyncIndexerRun`).
        let hybrid = definition.definition.indexing_mode.near_real_time
            || definition.definition.indexing_mode.synchronous_synonym;
        if !hybrid || async_indexer_has_run(cx, &node, path)? {
            return Ok(None);
        }
        IndexStatistics::of(None)
    };
    // `DefaultIndexReader`'s constructor opens the suggester over
    // `:suggest-data` of a suggest-enabled definition; a failure there
    // makes the whole index unusable.
    if directory.is_some() && definition.suggest_enabled {
        match OakDirectory::open_with_data_store(
            cx.provider,
            &node,
            &definition.definition,
            SUGGEST_DATA_CHILD_NAME,
            cx.data_store,
        ) {
            Ok(Some(suggest)) => {
                if let Err(error) = IndexReaderView::open(&suggest) {
                    return search_failure(&error, cx).map(|()| None);
                }
            }
            Ok(None) => {}
            Err(error) => return directory_failure(&error, cx).map(|()| None),
        }
    }
    Ok(Some(IndexNode {
        definition,
        statistics,
    }))
}

/// `LuceneIndexNodeManager.hasAsyncIndexerRun`: `/:async` holds the
/// definition's lane (`IndexUtils.getAsyncLaneName` of the definition
/// node, whose failure marks the index bad: answered `true`, no node).
fn async_indexer_has_run(
    cx: &QueryContext<'_>,
    node: &NodeState<'_>,
    path: &str,
) -> Result<bool, QueryError> {
    let lane = match IndexDefinition::read_deferring_failures(node, path) {
        Ok((_, deferred)) if deferred.lane.is_some() => return Ok(true),
        Ok((definition, _)) => definition.lane,
        Err(error) => return failure(&error).map(|()| true),
    };
    let Some(lane) = lane else {
        return Ok(false);
    };
    let Some(state) = cx
        .root
        .child_node(":async")
        .map_err(|error| unreadable(&error))?
    else {
        return Ok(false);
    };
    Ok(state
        .property(&lane)
        .map_err(|error| unreadable(&error))?
        .is_some())
}

/// `new LuceneIndexDefinition(root, defnNodeState, indexPath)`, or `None`
/// for a V1 definition, which `LucenePropertyIndex` never plans.
fn read_definition(
    cx: &QueryContext<'_>,
    node: &NodeState<'_>,
    path: &str,
) -> Result<Option<LuceneDefinition>, IndexError> {
    let version = format_version(node, path)?;
    if version < 2 {
        return Ok(None);
    }
    let state = node.child_node(STORED_DEFINITION)?.unwrap_or(*node);
    let (definition, deferred) = IndexDefinition::read_deferring_failures(&state, path)?;
    if let Some(error) = deferred.path_filter {
        return Err(error);
    }
    let mut rules =
        IndexingRules::read_for_synchronous_editor(&state, path, &cx.root, &mut Vec::new())?;
    rules.format_version = version;
    let reader = Reader::constructor(path);
    // `valueRegex` and `queryFilterRegex` are compiled by the constructor,
    // and each property definition's `valuePattern` by its own: one that
    // does not compile fails it.
    for name in ["valueRegex", "queryFilterRegex"] {
        if state.property(name)?.is_some() {
            let pattern = reader.string(&state, name)?.unwrap_or_default();
            if let Err(error) = crate::regex::Pattern::compile(&pattern) {
                return Err(regex_failure(path, &pattern, &error));
            }
        }
    }
    for rule in &rules.rules {
        let created = rule
            .definitions()
            .chain(&rule.null_checked)
            .chain(&rule.not_null_checked)
            .chain(&rule.similarity_properties)
            .chain(&rule.function_restrictions);
        for definition in created {
            if let Some(error) = definition.value_pattern.compile_error() {
                return Err(regex_failure(path, &definition.name, error));
            }
        }
    }
    let fulltext_enabled = rules.rules.iter().any(|rule| rule.fulltext_enabled);
    let function_name = match reader.string(&state, "functionName")? {
        Some(name) => Some(format!("{NATIVE_PREFIX}{name}")),
        None if fulltext_enabled => Some(format!("{NATIVE_PREFIX}{DEFAULT_FUNCTION_NAME}")),
        None => None,
    };
    let optional_strings = |name: &str| -> Result<Option<Vec<String>>, IndexError> {
        Ok(state
            .property(name)?
            .map(|property| converting_strings(Some(&property))))
    };
    let entry_count = match state.property("entryCount")? {
        Some(_) => Some(reader.long(&state, "entryCount", 0)?),
        None => None,
    };
    let any_definition = |test: fn(&PropertyDefinition) -> bool| {
        rules.rules.iter().any(|rule| rule.definitions().any(test))
    };
    let sync_property_definitions = rules.rules.iter().any(has_sync_properties);
    Ok(Some(LuceneDefinition {
        path: path.to_owned(),
        tags: optional_strings("tags")?,
        selection_policy: reader.string(&state, "selectionPolicy")?,
        test_mode: reader.boolean(&state, "testMode", false)?,
        entry_count,
        cost_per_entry: reader.double(&state, "costPerEntry", 1.0)?,
        cost_per_execution: reader.double(&state, "costPerExecution", 1.0)?,
        query_paths: optional_strings("queryPaths")?,
        suggest_enabled: any_definition(|definition| definition.use_in_suggest),
        spellcheck_enabled: any_definition(|definition| definition.use_in_spellcheck),
        sync_property_definitions,
        use_if_exists: reader.string(&state, "useIfExists")?,
        deprecated: reader.boolean(&state, "deprecated", false)?,
        function_name,
        fulltext_enabled,
        definition,
        rules,
    }))
}

/// A regular expression the definition's constructor compiles and fails
/// on: Java's exception, or froe's bound on a pattern too deeply nested to
/// compile on Oak's stack (a refusal).
fn regex_failure(path: &str, pattern: &str, error: &RegexError) -> IndexError {
    if matches!(error, RegexError::TooComplex(_)) {
        return IndexError::Refused {
            path: path.to_owned(),
            rule: STACK_DEPTH_RULE,
            reason: error.to_string(),
        };
    }
    IndexError::DefinitionRejected {
        definition_path: path.to_owned(),
        exception: "PatternSyntaxException".to_owned(),
        details: format!("{pattern}: {error}"),
    }
}

/// `R-query-stack-depth`: input past froe's own nesting bound.
pub(super) const STACK_DEPTH_RULE: &str = "R-query-stack-depth";

/// `!ir.syncProps.isEmpty()`: a definition `collectPropConfigs` created
/// with `sync` (a `nodeTypeIndex` rule's when the rule is synchronous), or
/// the `jcr:mixinTypes` definition `ensureNodeTypeIndexingIsConsistent`
/// added, which joins the list whatever its `sync`.
///
/// froe's rule keeps the definitions a later same-named child replaced
/// only where they are also null-checked, not-null-checked or similarity
/// properties; a replaced `sync` definition in none of those is missed.
fn has_sync_properties(rule: &IndexingRule) -> bool {
    let created = rule
        .definitions()
        .chain(&rule.null_checked)
        .chain(&rule.not_null_checked)
        .chain(&rule.similarity_properties)
        .any(|definition| definition.sync);
    created || (!rule.node_type_index && added_mixin_types(rule))
}

/// Whether `ensureNodeTypeIndexingIsConsistent` added `jcr:mixinTypes`: a
/// property-indexed `jcr:primaryType` and the definition it creates.
fn added_mixin_types(rule: &IndexingRule) -> bool {
    rule.properties
        .get(&fold_case(PRIMARY_TYPE))
        .is_some_and(|primary| {
            primary.property_index
                && rule.properties.get(&fold_case(MIXIN_TYPES))
                    == Some(&node_type_definition(MIXIN_TYPES, primary.sync))
        })
}

/// What an exception opening or planning a definition does: Oak's own
/// marks the index bad or is logged (`Ok`, no plan); froe's refusals and
/// an unreadable store are raised.
pub(super) fn failure(error: &IndexError) -> Result<(), QueryError> {
    match error {
        IndexError::Record(error) => Err(unreadable(error)),
        IndexError::Refused { rule, reason, .. } => Err(QueryError::refused(rule, reason.clone())),
        error if is_nesting_beyond_bound(error) => {
            Err(QueryError::refused(STACK_DEPTH_RULE, error.to_string()))
        }
        // What froe's definition reader declines (an old-format definition
        // of version 2 or later, whose rules Oak synthesizes in a
        // per-JVM order): no plan would be a guess.
        IndexError::UnsupportedDefinition { .. } => Err(QueryError::refused(
            NOT_PLANNED,
            format!("froe query cannot plan this Lucene definition: {error}"),
        )),
        _ => Ok(()),
    }
}

/// The refusal of a definition froe's reader declines ([`failure`]),
/// spelled as the not-yet-built refusals are, for task 1375 to name.
const NOT_PLANNED: &str = "not-built";

/// [`failure`] for the directory: a record missing from the named
/// `FileDataStore` fails `OakDirectory` as a read error, which marks the
/// index bad (task 1318); with no data store named it stays refused.
fn directory_failure(error: &IndexError, cx: &QueryContext<'_>) -> Result<(), QueryError> {
    match error {
        IndexError::Refused { rule, .. }
            if *rule == QUERY_EXTERNAL_BLOB_RULE && cx.data_store.is_some() =>
        {
            Ok(())
        }
        error => failure(error),
    }
}

/// [`failure`] for the reader: a corrupt index throws in Oak and marks it
/// bad.
fn search_failure(error: &SearchError, cx: &QueryContext<'_>) -> Result<(), QueryError> {
    match error {
        SearchError::Refused { rule, message } => Err(QueryError::refused(rule, message.clone())),
        SearchError::NotBuilt(task) => Err(QueryError::not_built(task)),
        SearchError::Io(io) => match index_error(error) {
            Some(inner) => directory_failure(inner, cx),
            None => Err(unreadable(io)),
        },
        _ => Ok(()),
    }
}
