//! Finding and opening the Lucene definitions a filter may use (QI §3.1):
//! `IndexLookup.collectIndexNodePaths` and `IndexTracker.acquireIndexNode`
//! (oak-search and oak-lucene 1.90.0, Apache-2.0), with what an exception
//! while opening or planning one does.

use super::statistics::IndexStatistics;
use super::{
    DEFAULT_FUNCTION_NAME, LuceneDefinition, NATIVE_PREFIX, OAK_INDEX, STORED_DEFINITION,
    TYPE_LUCENE,
};
use std::sync::Arc;

use crate::content::node::NodeState;
use crate::content::provider::SegmentProvider;
use crate::content::template::{Template, read_template};
use crate::content::value::read_string;
use crate::index::IndexError;
use crate::index::definition::IndexDefinition;
use crate::index::lucene::directory::{OakDirectory, QUERY_EXTERNAL_BLOB_RULE};
use crate::index::lucene::documents::config_util::Reader;
use crate::index::lucene::documents::definition_settings;
use crate::index::lucene::documents::old_format::create_index_rules;
use crate::index::lucene::documents::relative_includes::is_nesting_beyond_bound;
use crate::index::lucene::documents::rules::{IndexingRules, PropertyDefinition, format_version};
use crate::index::lucene::search::api::SearchError;
use crate::index::lucene::search::reader::segment::index_error;
use crate::index::lucene::search::reader::view::IndexReaderView;
use crate::index::lucene::{INDEX_DATA_CHILD_NAME, SUGGEST_DATA_CHILD_NAME};
use crate::index::strict_string;
use crate::java::equals_ignore_case;
use crate::java_hash::JavaHashSet;
use crate::query::QueryError;
use crate::query::indexes::property::stored::stored_strings;
use crate::query::indexes::property::unreadable;
use crate::query::model::index_api::QueryContext;
use crate::regex::RegexError;
use crate::segment::generation::GarbageCollectionGeneration;
use crate::segment::identifier::SegmentIdentifier;
use crate::segment::record::RecordIdentifier;
use crate::segment::view::SegmentView;
use crate::writer::content_edit::index_maintenance::old_format::write_index_rules;
use crate::writer::memory_segments::MemorySegments;
use crate::writer::record_writer::RecordWriter;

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
    open_index_node(cx, path, false)
}

/// [`index_node`] for a definition of any format version: compatVersion
/// 1's `LuceneIndex` acquires its index node through the same tracker
/// (task 1358).
///
/// # Errors
///
/// As [`index_node`].
pub(crate) fn index_node_of_any_version(
    cx: &QueryContext<'_>,
    path: &str,
) -> Result<Option<IndexNode>, QueryError> {
    open_index_node(cx, path, true)
}

/// [`index_node`], a V1 definition opened only when `any_version`.
fn open_index_node(
    cx: &QueryContext<'_>,
    path: &str,
    any_version: bool,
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
    let definition = match read_definition(cx, &node, path, any_version) {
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
        file_persistence(&node)?;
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

/// `DefaultIndexReaderFactory.createReader` for a definition without
/// `:data`:
///
/// ```java
/// } else if (PERSISTENCE_FILE.equalsIgnoreCase(defnNodeState.getString(PERSISTENCE_NAME))) {
///     String path = defnNodeState.getString(PERSISTENCE_PATH);
///     if (path != null && new File(path).exists()) {
///         directory = FSDirectory.open(new File(path));
///     }
/// }
/// ```
///
/// `getString` reads a single `STRING` alone. Without a `path`, or with an
/// empty one (`new File("").exists()` is false), there is no directory and
/// the definition is one without a reader. A non-empty `path` is read from
/// the Oak JVM's own file system — a directory there opens as the index,
/// anything else fails it — which the store does not hold:
/// [`FILE_PERSISTENCE_RULE`].
fn file_persistence(node: &NodeState<'_>) -> Result<(), QueryError> {
    let persistence = node
        .property(PERSISTENCE_NAME)
        .map_err(|error| unreadable(&error))?;
    let Some(persistence) = strict_string(persistence.as_ref()) else {
        return Ok(());
    };
    if !equals_ignore_case(PERSISTENCE_FILE, persistence) {
        return Ok(());
    }
    let path = node
        .property(PERSISTENCE_PATH)
        .map_err(|error| unreadable(&error))?;
    match strict_string(path.as_ref()) {
        None | Some("") => Ok(()),
        Some(path) => Err(QueryError::refused(
            FILE_PERSISTENCE_RULE,
            format!(
                "the Lucene index is persisted at {path} on the file system of the Oak JVM,                  which the store does not hold"
            ),
        )),
    }
}

/// `FulltextIndexConstants.PERSISTENCE_NAME`.
const PERSISTENCE_NAME: &str = "persistence";

/// `FulltextIndexConstants.PERSISTENCE_FILE`.
const PERSISTENCE_FILE: &str = "file";

/// `FulltextIndexConstants.PERSISTENCE_PATH`.
const PERSISTENCE_PATH: &str = "path";

/// `R-query-file-persistence`: a `persistence = file` definition without
/// `:data` whose `path` Oak opens from its own file system.
pub(super) const FILE_PERSISTENCE_RULE: &str = "R-query-file-persistence";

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
/// for a V1 definition unless `any_version`: `LucenePropertyIndex` never
/// plans one, and compatVersion 1's `LuceneIndex` (task 1358) reads it.
///
/// # Errors
///
/// What the constructor throws, and froe's own failures.
pub(crate) fn read_definition(
    cx: &QueryContext<'_>,
    node: &NodeState<'_>,
    path: &str,
    any_version: bool,
) -> Result<Option<LuceneDefinition>, IndexError> {
    let version = format_version(node, path)?;
    if version < 2 && !any_version {
        return Ok(None);
    }
    let state = node.child_node(STORED_DEFINITION)?.unwrap_or(*node);
    let (definition, deferred) = IndexDefinition::read_deferring_failures(&state, path)?;
    if let Some(error) = deferred.path_filter {
        return Err(error);
    }
    let mut rules = if state.child_node(INDEX_RULES)?.is_some() {
        IndexingRules::read_for_synchronous_editor(&state, path, &cx.root, &mut Vec::new())?
    } else {
        old_format_rules(cx, &state, path)?
    };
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
    // A single `BINARY` is read as `SegmentPropertyState.getValue(STRING)`
    // reads it (an inline blob's UTF-8 text, an external one's
    // `IllegalStateException`); anything else through `ConfigUtil`.
    let string = |name: &str| -> Result<Option<String>, IndexError> {
        match state.property(name)? {
            Some(property) if is_single_binary(&property) => stored_strings(&state, &property)
                .map(|mut values| values.pop())
                .map_err(|error| constructor_error(path, error)),
            _ => reader.string(&state, name),
        }
    };
    let function_name = match string("functionName")? {
        Some(name) => Some(format!("{NATIVE_PREFIX}{name}")),
        None if fulltext_enabled => Some(format!("{NATIVE_PREFIX}{DEFAULT_FUNCTION_NAME}")),
        None => None,
    };
    // `getOptionalValues(defn, name, Type.STRINGS, …)`: every value's
    // `getValue(STRINGS)`, a `BINARY` one read as its stored text.
    let optional_strings = |name: &str| -> Result<Option<Vec<String>>, IndexError> {
        state
            .property(name)?
            .map(|property| {
                stored_strings(&state, &property).map_err(|error| constructor_error(path, error))
            })
            .transpose()
    };
    let entry_count = match state.property("entryCount")? {
        Some(_) => Some(reader.long(&state, "entryCount", 0)?),
        None => None,
    };
    let any_definition = |test: fn(&PropertyDefinition) -> bool| {
        rules.rules.iter().any(|rule| rule.definitions().any(test))
    };
    // `definedRules.stream().anyMatch(ir -> !ir.syncProps.isEmpty())`.
    let sync_property_definitions = rules
        .rules
        .iter()
        .any(|rule| !rule.sync_properties.is_empty());
    Ok(Some(LuceneDefinition {
        path: path.to_owned(),
        tags: optional_strings("tags")?,
        selection_policy: string("selectionPolicy")?,
        test_mode: reader.boolean(&state, "testMode", false)?,
        entry_count,
        // `LuceneIndexDefinition.getDefaultCostPerEntry`: 1.5 for V1.
        cost_per_entry: reader.double(
            &state,
            "costPerEntry",
            if version < 2 { 1.5 } else { 1.0 },
        )?,
        cost_per_execution: reader.double(&state, "costPerExecution", 1.0)?,
        query_paths: optional_strings("queryPaths")?,
        suggest_enabled: any_definition(|definition| definition.use_in_suggest),
        spellcheck_enabled: any_definition(|definition| definition.use_in_spellcheck),
        sync_property_definitions,
        use_if_exists: string("useIfExists")?,
        deprecated: reader.boolean(&state, "deprecated", false)?,
        function_name,
        fulltext_enabled,
        definition,
        rules,
    }))
}

/// Whether `property` is one `BINARY` value.
fn is_single_binary(property: &crate::content::PropertyState) -> bool {
    matches!(
        property.values,
        crate::content::node::PropertyValues::Single(
            crate::content::property::PropertyValue::Binary(_)
        )
    )
}

/// A stored read's failure inside the definition's constructor: froe's
/// refusal (an unreadable record among them) stays one; Oak's exception
/// fails the constructor, which marks the index bad.
fn constructor_error(path: &str, error: QueryError) -> IndexError {
    match error.refusal {
        Some(rule) => IndexError::Refused {
            path: path.to_owned(),
            rule,
            reason: error.message.into_lossy(),
        },
        None => IndexError::DefinitionRejected {
            definition_path: path.to_owned(),
            exception: error
                .java_class
                .rsplit('.')
                .next()
                .unwrap_or(&error.java_class)
                .to_owned(),
            details: error.message.into_lossy(),
        },
    }
}

/// `FulltextIndexConstants.INDEX_RULES`.
const INDEX_RULES: &str = "indexRules";

/// The rules of an old-format definition — one without `indexRules` — as
/// `IndexDefinition`'s constructor reads them: `createIndexRules(defn)`
/// builds the `indexRules` node in memory (`old_format`, in the order of
/// the JVM whose `Set.copyOf` salt is 0, as the synchronous editor writes
/// it) and the rules are read from it as from a stored one; the
/// definition itself is not changed.
///
/// # Errors
///
/// What the constructor throws reading the old format, and froe's own
/// failures.
fn old_format_rules(
    cx: &QueryContext<'_>,
    state: &NodeState<'_>,
    path: &str,
) -> Result<IndexingRules, IndexError> {
    definition_settings::check(state, path)?;
    let synthesized = create_index_rules(state, path)?;
    let mut writer = RecordWriter::new(MemorySegments::default(), MEMORY_GENERATION);
    let index_rules = write_index_rules(&mut writer, &synthesized)?;
    let overlay = Overlay {
        memory: writer.finish()?,
        base: cx.provider,
    };
    IndexingRules::read_with_index_rules(
        state,
        &NodeState::new(&overlay, index_rules),
        path,
        &cx.root,
        &mut Vec::new(),
    )
}

/// The generation the in-memory `indexRules` records carry; nothing reads
/// it.
const MEMORY_GENERATION: GarbageCollectionGeneration = GarbageCollectionGeneration {
    generation: 0,
    full_generation: 0,
    is_compacted: false,
};

/// The synthesized records in memory over the store they refer to (the
/// copied property values stay the store's).
struct Overlay<'base> {
    memory: MemorySegments,
    base: &'base dyn SegmentProvider,
}

impl SegmentProvider for Overlay<'_> {
    fn segment(&self, segment_identifier: SegmentIdentifier) -> crate::Result<SegmentView<'_>> {
        if self.memory.segments.contains_key(&segment_identifier) {
            self.memory.segment(segment_identifier)
        } else {
            self.base.segment(segment_identifier)
        }
    }

    fn string(&self, record_identifier: RecordIdentifier) -> crate::Result<Arc<str>> {
        read_string(self, record_identifier).map(Arc::from)
    }

    fn template(&self, record_identifier: RecordIdentifier) -> crate::Result<Arc<Template>> {
        read_template(self, record_identifier).map(Arc::new)
    }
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
        // What froe's definition reader declines. The planner's reading
        // (the synchronous editor's, old-format rules synthesized) declines
        // nothing past the nesting bounds above; any construct a later
        // reader declines is refused rather than guessed.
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
            // `OakDirectory.openInput`'s `FileNotFoundException`: a file the
            // commit or `FindSegmentsFile` names has no node.
            None if io.kind() == std::io::ErrorKind::NotFound => Ok(()),
            None => Err(unreadable(io)),
        },
        _ => Ok(()),
    }
}
