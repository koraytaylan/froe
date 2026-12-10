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

use std::collections::BTreeSet;
use std::io::Read;

use crate::content::PropertyValue;
use crate::content::node::{NodeState, PropertyValues};
use crate::external_sort::{RunLocation, SortBudget};
use crate::index::definition::IndexDefinition;
use crate::index::lucene::directory::OakDirectory;
use crate::index::lucene::documents::rules::IndexingRules;
use crate::index::lucene::incremental::{
    MergePolicyChoice, SessionPlaces, WriterCall, WriterSettings, run_session,
};
use crate::index::lucene::segment_reader::IndexFiles;
use crate::writer::content_edit::model::{ContentPath, TypedProperty, TypedValue};
use crate::writer::content_edit::problem::EditResult;
use crate::writer::index::definition_update::STORED_DEFINITION_CHILD;
use crate::writer::index::lucene_directory::{DirectoryListing, OakDirectoryWriter};
use crate::writer::record_writer::SegmentSink;

use super::fulltext::{SORT_BUDGET_BYTES, scratch_directory, sync_lucene_failure};
use super::indexed_nodes::WritePlan;
use super::lifecycle::Judgement;
use super::{Cycle, NewWriter};

/// `LuceneIndexConstants.MERGE_POLICY_NAME`.
const MERGE_POLICY_PROPERTY: &str = "mergePolicy";

/// `FulltextIndexConstants.PROP_FACETS`.
const FACETS_CHILD: &str = "facets";

/// The primary type `NodeStateFacetsConfig` gives what it creates.
const UNSTRUCTURED_TYPE: &str = "nt:unstructured";

/// `:data` as the session reads it.
struct DataFiles<'provider> {
    directory: Option<OakDirectory<'provider>>,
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
}

/// Replays `plan` over the index and writes what Oak's writer leaves.
pub(super) fn write_incrementally<'provider, Sink: SegmentSink>(
    cycle: &mut Cycle<'_, 'provider>,
    new_writer: &mut NewWriter<'_, Sink>,
    judgement: &Judgement<'provider>,
    subject: &IncrementalSubject<'_>,
    plan: &WritePlan,
) -> EditResult<()> {
    if plan.calls.is_empty() {
        return Ok(());
    }
    let index_path = judgement.index_path.as_str();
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
    let effective = judgement
        .node
        .child_node(STORED_DEFINITION_CHILD)?
        .unwrap_or(judgement.node);
    let settings = WriterSettings {
        codec: subject.rules.codec.segment_codec(),
        merge_policy: MergePolicyChoice::from_definition(
            string_property(&effective, MERGE_POLICY_PROPERTY)?.as_deref(),
        ),
        timestamps: vec![epoch_milliseconds()],
    };
    let work = scratch_directory()?;
    let runs = RunLocation::new(work.join("runs"), "sync-lucene");
    let session = std::fs::create_dir_all(work.join("runs"))
        .map_err(crate::Error::from)
        .and_then(|()| {
            run_session(
                SessionPlaces {
                    files: &files,
                    listing: &listing,
                    scratch: &work.join("session"),
                    runs: &runs,
                    budget: &SortBudget::of_bytes(SORT_BUDGET_BYTES),
                },
                &plan.calls,
                &settings,
            )
        });
    let outcome = match session {
        Ok(outcome) => outcome,
        Err(error) => {
            let _ = std::fs::remove_dir_all(&work);
            return Err(sync_lucene_failure(index_path, error));
        }
    };
    let parent: Vec<&str> = judgement.segments.iter().map(String::as_str).collect();
    if outcome.changed() {
        let written = write_directory(new_writer, &judgement.node, subject.definition, &outcome);
        let _ = std::fs::remove_dir_all(&work);
        cycle.tree.graft(
            &parent,
            crate::index::lucene::INDEX_DATA_CHILD_NAME,
            written?,
        )?;
    } else {
        let _ = std::fs::remove_dir_all(&work);
    }
    // `indexUpdated`: an `updateDocument` that returned, or a new commit.
    let update_calls = plan
        .calls
        .iter()
        .filter(|call| matches!(call, WriterCall::Update { .. }))
        .count();
    let index_updated = outcome.committed || update_calls > outcome.failed_updates;
    if !index_updated {
        return Ok(());
    }
    // `closeWriter`: `lastUpdated` and `indexedNodes`; the `uid` and the
    // reindex completion are the reindex's alone.
    let path = ContentPath::parse(index_path).unwrap_or_else(|_| ContentPath::root());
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

/// The new `:data`: every file the session left untouched as it was, and
/// each file it wrote.
fn write_directory<Sink: SegmentSink>(
    new_writer: &mut NewWriter<'_, Sink>,
    definition_node: &NodeState<'_>,
    definition: &IndexDefinition,
    outcome: &crate::index::lucene::incremental::SessionOutcome,
) -> EditResult<crate::segment::record::RecordIdentifier> {
    let mut writer = new_writer()?;
    let listing = if definition.lucene.save_directory_listing {
        DirectoryListing::Saved
    } else {
        DirectoryListing::Omitted
    };
    let mut directory = OakDirectoryWriter::new(&mut writer, definition.lucene.blob_size, listing);
    let replaced: BTreeSet<&String> = outcome.written.keys().collect();
    if let Some(data) = definition_node.child_node(crate::index::lucene::INDEX_DATA_CHILD_NAME)? {
        for (name, file) in data.child_node_entries()? {
            if !outcome.removed.contains(&name) && !replaced.contains(&name) {
                directory.keep_file(&name, file.record_identifier());
            }
        }
    }
    for (name, path) in &outcome.written {
        directory.add_file(name, std::fs::File::open(path).map_err(crate::Error::from)?)?;
    }
    let record = directory.finish()?;
    writer.finish()?;
    Ok(record)
}

/// A single-valued string property, as `getOptionalValue(…, null)` reads
/// it.
fn string_property(node: &NodeState<'_>, name: &str) -> EditResult<Option<String>> {
    Ok(match node.property(name)? {
        Some(property) => match property.values {
            PropertyValues::Single(PropertyValue::String(text) | PropertyValue::Name(text)) => {
                Some(text)
            }
            _ => None,
        },
        None => None,
    })
}

/// Now, in epoch milliseconds: the clock `IndexWriter.setDiagnostics`
/// reads.
fn epoch_milliseconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}
