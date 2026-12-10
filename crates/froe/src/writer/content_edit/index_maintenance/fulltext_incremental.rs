//! An incremental commit of a synchronous Lucene definition, as Oak's
//! `DefaultIndexWriter` makes it: the editor's calls replayed over the
//! index `:data` holds by one `IndexWriter` session
//! ([`run_session`]), the directory node rewritten as `OakDirectory`
//! leaves it — untouched files kept as they were, new ones written,
//! deleted ones gone — and `:status` written only when the writer
//! updated the index (`DefaultIndexWriter.close`'s `indexUpdated`: a
//! document written, or the commit generation moved).
//!
//! A commit whose editor made no call opens no writer and writes
//! nothing; one whose deletes matched nothing opens it, changes no file,
//! and writes nothing either.

use std::io::Read;

use crate::content::node::NodeState;
use crate::external_sort::{RunLocation, SortBudget};
use crate::index::definition::IndexDefinition;
use crate::index::lucene::directory::OakDirectory;
use crate::index::lucene::documents::rules::IndexingRules;
use crate::index::lucene::incremental::{
    MergePolicyChoice, SessionPlaces, WriterCall, WriterSettings, run_session,
};
use crate::index::lucene::segment_reader::IndexFiles;
use crate::writer::content_edit::model::{ContentPath, TypedProperty, TypedValue};
use crate::writer::content_edit::problem::{EditError, EditResult};
use crate::writer::content_edit::session::values::SessionValues;
use crate::writer::index::definition_update::STORED_DEFINITION_CHILD;
use crate::writer::record_writer::SegmentSink;

use super::fulltext::{SORT_BUDGET_BYTES, scratch_directory, sync_lucene_failure};
use super::indexed_nodes::WritePlan;
use super::lifecycle::Judgement;
use super::suggest_maintenance;
use super::{Cycle, NewWriter};

/// `LuceneIndexConstants.MERGE_POLICY_NAME`.
const MERGE_POLICY_PROPERTY: &str = "mergePolicy";

/// `FulltextIndexConstants.PROP_FACETS`.
const FACETS_CHILD: &str = "facets";

/// The primary type `NodeStateFacetsConfig` gives what it creates.
const UNSTRUCTURED_TYPE: &str = "nt:unstructured";

/// An `OakDirectory` as the session reads it.
pub(super) struct DataFiles<'provider> {
    pub(super) directory: Option<OakDirectory<'provider>>,
}

impl IndexFiles for DataFiles<'_> {
    fn read_file(&self, name: &str) -> crate::Result<Vec<u8>> {
        let directory = self
            .directory
            .as_ref()
            .ok_or_else(|| crate::Error::InvalidFormat {
                details: format!("no :data to read {name} from"),
            })?;
        let file = directory
            .file(name)
            .map_err(|error| crate::Error::InvalidFormat {
                details: error.to_string(),
            })?;
        let mut bytes = Vec::new();
        file.reader().read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    fn file_length(&self, name: &str) -> crate::Result<u64> {
        let directory = self
            .directory
            .as_ref()
            .ok_or_else(|| crate::Error::InvalidFormat {
                details: format!("no :data to read {name} from"),
            })?;
        Ok(directory
            .file(name)
            .map_err(|error| crate::Error::InvalidFormat {
                details: error.to_string(),
            })?
            .length())
    }
}

/// What the definition decides of the writer.
pub(super) struct IncrementalSubject<'definition> {
    pub(super) definition: &'definition IndexDefinition,
    pub(super) rules: &'definition IndexingRules,
    /// The writer's analyzer, which the suggester's `text` field takes.
    pub(super) analyzer: &'definition crate::index::lucene::analysis::Analyzer,
}

/// The session's new `:data`: the files it left untouched kept, the
/// rest written.
fn graft_data<Sink: SegmentSink>(
    cycle: &mut Cycle<'_, '_>,
    new_writer: &mut NewWriter<'_, Sink>,
    judgement: &Judgement<'_>,
    definition: &IndexDefinition,
    outcome: &crate::index::lucene::incremental::SessionOutcome,
) -> EditResult<()> {
    let parent: Vec<&str> = judgement.segments.iter().map(String::as_str).collect();
    let existing = judgement
        .node
        .child_node(crate::index::lucene::INDEX_DATA_CHILD_NAME)?;
    let files = suggest_maintenance::DirectoryFiles {
        written: &outcome.written,
        removed: &outcome.removed,
        close_order: &outcome.close_order,
        transient: &outcome.transient,
    };
    let at = format!(
        "{}/{}",
        judgement.index_path,
        crate::index::lucene::INDEX_DATA_CHILD_NAME
    );
    let data = suggest_maintenance::write_directory(
        cycle,
        new_writer,
        &at,
        existing.as_ref(),
        definition,
        &files,
    )?;
    cycle
        .tree
        .graft(&parent, crate::index::lucene::INDEX_DATA_CHILD_NAME, data)?;
    Ok(())
}

/// Replays `plan` over the index and writes what Oak's writer leaves.
pub(super) fn write_incrementally<'provider, Sink: SegmentSink>(
    cycle: &mut Cycle<'_, 'provider>,
    new_writer: &mut NewWriter<'_, Sink>,
    judgement: &Judgement<'provider>,
    subject: &IncrementalSubject<'_>,
    plan: &WritePlan,
) -> EditResult<()> {
    let index_path = judgement.index_path.as_str();
    let effective = judgement
        .node
        .child_node(STORED_DEFINITION_CHILD)?
        .unwrap_or(judgement.node);
    let path = ContentPath::parse(index_path).unwrap_or_else(|_| ContentPath::root());
    let suggest_now = suggest_maintenance::due(
        cycle,
        judgement,
        &effective,
        subject.rules,
        !plan.calls.is_empty(),
    )?;
    if plan.calls.is_empty() && suggest_now.is_none() {
        return Ok(());
    }
    let provider = cycle.commit.provider;
    let directory = OakDirectory::open(
        provider,
        &judgement.node,
        subject.definition,
        crate::index::lucene::INDEX_DATA_CHILD_NAME,
    )
    .map_err(|error| super::providers::index_failure(index_path, &error))?;
    let listing: Vec<String> = directory
        .as_ref()
        .map(|directory| directory.file_names().to_vec())
        .unwrap_or_default();
    let files = DataFiles { directory };
    let settings = &WriterSettings {
        codec: subject.rules.codec.segment_codec(),
        merge_policy: merge_policy_of(&effective, index_path)?,
        timestamps: Vec::new(),
        near_real_time: suggest_now.is_some(),
    };
    let work = scratch_directory()?;
    let _work = super::fulltext::RemovedOnDrop(work.clone());
    let outcome = with_clock_readings(
        cycle.values,
        (&path, ":data/timestamp"),
        |timestamps, attempt| {
            let settings = WriterSettings {
                timestamps: timestamps.to_vec(),
                ..settings.clone()
            };
            replay(
                index_path,
                (&files, &listing),
                &work,
                attempt,
                plan,
                &settings,
            )
        },
        |outcome| outcome.readings.clone(),
    )?;
    if outcome.changed() {
        graft_data(cycle, new_writer, judgement, subject.definition, &outcome)?;
    }
    let suggest_updated = match &suggest_now {
        Some(now) => suggest_maintenance::update(
            cycle,
            new_writer,
            judgement,
            (subject.definition, subject.analyzer),
            outcome.suggest_terms.as_deref(),
            &work.join("suggester"),
            now,
        )?,
        None => false,
    };
    // `indexUpdated`: an `updateDocument` that returned, or a new commit.
    let index_updated =
        outcome.committed || update_calls(plan) > outcome.failed_updates || suggest_updated;
    if !index_updated {
        return Ok(());
    }
    // `closeWriter`: `lastUpdated` and `indexedNodes`; the `uid` and the
    // reindex completion are the reindex's alone.
    let now = cycle.values.time(&path, ":status/lastUpdated");
    let mut status = judgement.segments.clone();
    status.push(":status".to_owned());
    set_created(cycle, &status, "lastUpdated", TypedValue::Date(now))?;
    set_created(
        cycle,
        &status,
        "indexedNodes",
        TypedValue::Long(
            i64::try_from(plan.indexed.saturating_sub(outcome.failed_updates as u64))
                .unwrap_or(i64::MAX),
        ),
    )?;
    write_facets(cycle, judgement, plan)
}

/// `NodeStateFacetsConfig`, incrementally: the `facets` node once a
/// document consulted the configuration, typed if it has no type, and each
/// multi-valued dimension's elements typed and marked.
fn write_facets(
    cycle: &mut Cycle<'_, '_>,
    judgement: &Judgement<'_>,
    plan: &WritePlan,
) -> EditResult<()> {
    if plan.facet_dimensions.is_empty() {
        return Ok(());
    }
    let mut facets = judgement.segments.clone();
    facets.push(FACETS_CHILD.to_owned());
    type_if_untyped(cycle, &facets)?;
    for dimension in plan
        .facet_dimensions
        .iter()
        .filter(|dimension| dimension.multi_valued)
    {
        let mut element = facets.clone();
        for name in dimension.name.split('/').filter(|name| !name.is_empty()) {
            element.push(name.to_owned());
            type_if_untyped(cycle, &element)?;
            set_created(cycle, &element, "multivalued", TypedValue::Boolean(true))?;
        }
    }
    Ok(())
}

/// `jcr:primaryType = nt:unstructured` on the node at `segments`, created
/// if absent, when it has no type.
fn type_if_untyped(cycle: &mut Cycle<'_, '_>, segments: &[String]) -> EditResult<()> {
    let names: Vec<&str> = segments.iter().map(String::as_str).collect();
    let provider = cycle.tree.provider();
    if cycle.tree.node_at_segments(&names, true)?.is_none() {
        return Ok(());
    }
    let typed = crate::writer::content_edit::tree::internal::property_at(
        &mut cycle.tree,
        segments,
        "jcr:primaryType",
    )?;
    if typed.is_none()
        && let Some(node) = cycle.tree.node_at_segments(&names, false)?
    {
        crate::writer::content_edit::tree::set_property(
            provider,
            node,
            "jcr:primaryType",
            Some(TypedProperty::single(TypedValue::Name(
                UNSTRUCTURED_TYPE.to_owned(),
            ))),
        )?;
    }
    Ok(())
}

/// Sets a property on the node at `segments`, creating the node as
/// `NodeBuilder.child` does.
fn set_created(
    cycle: &mut Cycle<'_, '_>,
    segments: &[String],
    name: &str,
    value: TypedValue,
) -> EditResult<()> {
    let names: Vec<&str> = segments.iter().map(String::as_str).collect();
    let provider = cycle.tree.provider();
    if let Some(node) = cycle.tree.node_at_segments(&names, true)? {
        crate::writer::content_edit::tree::set_property(
            provider,
            node,
            name,
            Some(TypedProperty::single(value)),
        )?;
    }
    Ok(())
}

/// The merge policy the definition `node` names, as `getWriter` reads it
/// for each writer it opens: `ConfigUtil.getOptionalValue(definition,
/// "mergePolicy", null)` — any single value as its `STRING` — outside
/// `IndexDefinition`'s constructor, so what that read throws (a
/// multi-valued property) fails the commit as itself.
pub(super) fn merge_policy_of(
    node: &NodeState<'_>,
    index_path: &str,
) -> EditResult<MergePolicyChoice> {
    let name = crate::index::lucene::documents::config_util::Reader::outside(index_path)
        .string(node, MERGE_POLICY_PROPERTY)
        .map_err(|error| match error {
            crate::index::IndexError::DefinitionRejected {
                exception, details, ..
            } => super::oak_failure(index_path, &exception, details),
            other => super::providers::index_failure(index_path, &other),
        })?;
    Ok(MergePolicyChoice::from_definition(name.as_deref()))
}

/// One writer session over `files` replaying `plan`, its scratch space the
/// `attempt`-th under `work`; refused (`R-merge-scheduling`) when Oak's
/// concurrent merge thread and the committing thread race to apply its
/// deletes, and (by the session) where the RAM buffer's flush depends on
/// the JVM's reference size (`R-lucene-ram-flush`) or starts a merge
/// before `close`.
fn replay(
    index_path: &str,
    (files, listing): (&DataFiles<'_>, &[String]),
    work: &std::path::Path,
    attempt: usize,
    plan: &WritePlan,
    settings: &WriterSettings,
) -> EditResult<crate::index::lucene::incremental::SessionOutcome> {
    let runs_path = work.join(format!("runs-{attempt}"));
    let runs = RunLocation::new(&runs_path, "sync-lucene");
    let outcome = std::fs::create_dir_all(&runs_path)
        .map_err(crate::Error::from)
        .and_then(|()| {
            run_session(
                SessionPlaces {
                    files,
                    listing,
                    scratch: &work.join(format!("session-{attempt}")),
                    runs: &runs,
                    budget: &SortBudget::of_bytes(SORT_BUDGET_BYTES),
                },
                &plan.calls,
                settings,
            )
        })
        .map_err(|error| sync_lucene_failure(index_path, error))?;
    if let Some(race) = &outcome.scheduling_race {
        return Err(EditError::rule(
            "R-merge-scheduling",
            index_path,
            format!(
                "the suggester's near-real-time reader started a merge that Oak's \
                 ConcurrentMergeScheduler runs on its own thread while the writer goes on to \
                 close, and which reaches the index first is the consumer JVM's thread \
                 scheduling: {race}"
            ),
        ));
    }
    Ok(outcome)
}

/// Runs `run` with the clock `IndexWriter.setDiagnostics` reads: each
/// reading the run took (`readings`, indexes into the timestamps it was
/// given) is a generated `time` for `property` of `path` — the segment
/// descriptor's `timestamp` diagnostic. The batch's instant serves every
/// reading; when a replay pins another, the run is repeated with the
/// pinned readings (`attempt` 1), which change no choice Lucene makes.
pub(super) fn with_clock_readings<T>(
    values: &mut SessionValues,
    (path, property): (&ContentPath, &str),
    mut run: impl FnMut(&[i64], usize) -> EditResult<T>,
    readings: impl Fn(&T) -> Vec<usize>,
) -> EditResult<T> {
    let instant = values.instant().0;
    let first = run(&[instant], 0)?;
    let read = readings(&first);
    let drawn: Vec<i64> = read
        .iter()
        .map(|_| values.epoch_time(path, property))
        .collect();
    if drawn.iter().all(|reading| *reading == instant) {
        return Ok(first);
    }
    let mut timestamps = vec![instant; read.iter().max().map_or(1, |last| last + 1)];
    for (at, reading) in read.iter().zip(drawn) {
        timestamps[*at] = reading;
    }
    run(&timestamps, 1)
}

/// The editor's `updateDocument` calls — its path-only `deleteDocuments`
/// arm included, which sets `indexUpdated` and cannot fail.
fn update_calls(plan: &WritePlan) -> usize {
    plan.calls
        .iter()
        .filter(|call| {
            matches!(
                call,
                WriterCall::Update { .. } | WriterCall::DeleteTerm { .. }
            )
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::merge_policy_of;
    use crate::content::node::NodeState;
    use crate::content::property::PropertyType;
    use crate::index::lucene::incremental::MergePolicyChoice;
    use crate::writer::content_edit::fixture::{self, Node};

    fn policy_of(definition: &Node) -> Result<MergePolicyChoice, String> {
        let mut writer = fixture::writer();
        let head = fixture::write(&mut writer, definition);
        let store = writer.finish().unwrap();
        merge_policy_of(&NodeState::new(&store, head), "/oak:index/x")
            .map_err(|error| error.to_string())
    }

    #[test]
    fn the_policy_is_any_single_value_read_as_its_string() {
        // `getOptionalValue(definition, "mergePolicy", null)` is
        // `getValue(Type.STRING)`: a NAME, a URI, a long all convert.
        let name = Node::default().prop("mergePolicy", PropertyType::Name, "logdoc");
        assert_eq!(policy_of(&name), Ok(MergePolicyChoice::LogDoc));
        let uri = Node::default().prop("mergePolicy", PropertyType::Uri, "No");
        assert_eq!(policy_of(&uri), Ok(MergePolicyChoice::No));
        let long = Node::default().prop("mergePolicy", PropertyType::Long, "5");
        assert_eq!(policy_of(&long), Ok(MergePolicyChoice::Tiered));
        let turkish = Node::default().string("mergePolicy", "M\u{131}tigated");
        assert_eq!(policy_of(&turkish), Ok(MergePolicyChoice::CommitMitigating));
    }

    #[test]
    fn a_multi_valued_policy_fails_as_config_util_does() {
        // Read in `getWriter`, outside the constructor's catch: ConfigUtil's
        // own `IllegalStateException` fails the commit.
        let multiple =
            Node::default().multiple("mergePolicy", PropertyType::String, &["no", "logdoc"]);
        let error = policy_of(&multiple).unwrap_err();
        assert!(
            error.contains(
                "IllegalStateException: Multiple values provided for property mergePolicy in \
                 index definition . Single value was expected"
            ),
            "{error}"
        );
    }
}
