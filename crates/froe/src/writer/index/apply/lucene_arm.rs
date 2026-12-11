//! The Lucene arm of the dispatch, lifted out so that neither it nor the
//! dispatch outgrows what a reader holds at once.

use crate::error::{Error, Result};
use crate::progress::ProgressObserver;
use crate::segment::record::RecordIdentifier;
use crate::writer::index::prepared::PreparedReindex;
use crate::writer::index::{RunLocation, SortBudget};
use crate::writer::record_writer::{RecordWriter, SegmentSink};

use super::{
    DefinitionReport, RunDirectory, Verification, index_error_to_store_error, sanitized_prefix,
};

/// What the Lucene arm hands back to the dispatch.
pub(super) type LuceneArm = (
    Vec<(String, RecordIdentifier)>,
    DefinitionReport,
    Verification,
    crate::writer::index::lucene_reindex::LuceneRebuild,
);

/// The Lucene arm, lifted out of the dispatch so that neither function
/// outgrows what a reader holds at once.
#[expect(
    clippy::too_many_arguments,
    reason = "the dispatch's own inputs, passed through rather than re-derived"
)]
pub(super) fn rebuild_lucene_one<Sink: SegmentSink>(
    writer: &mut RecordWriter<Sink>,
    selected: &crate::writer::index::selection::SelectedIndex,
    definition: &crate::content::node::NodeState<'_>,
    prepared: &PreparedReindex,
    (state_root, owner): (
        &crate::content::node::NodeState<'_>,
        &crate::content::node::NodeState<'_>,
    ),
    location: &RunLocation,
    budget: &SortBudget,
    run: &RunDirectory,
    observer: &mut dyn ProgressObserver,
) -> Result<LuceneArm> {
    let policy = prepared.options.binary_text_policy().ok_or_else(|| {
        // Selection refuses without one, so this is the wiring
        // assertion rather than the gate: an arm reached with no
        // policy is a selection that changed under it.
        Error::InvalidFormat {
            details:
                crate::writer::index::selection::SelectionRefusal::LuceneWithoutBinaryTextPolicy {
                    path: selected.definition.path.clone(),
                }
                .to_string(),
        }
    })?;
    // Oak's own cycle builds the node types from the state it
    // indexes, so the rules resolve against the state root and
    // never against the head.
    let mut warnings = Vec::new();
    let rules = crate::index::lucene::documents::rules::IndexingRules::read(
        definition,
        &selected.definition.path,
        state_root,
        &mut warnings,
    )
    .map_err(index_error_to_store_error)?;
    let segment_directory = run.path.join(format!(
        "{}-segment",
        sanitized_prefix(&selected.definition.path)
    ));
    // The files go where Oak's async indexer writes them with a blob store
    // bound; the content's own external binaries are read from there too.
    let data_store = prepared
        .data_store
        .as_ref()
        .map(crate::writer::content_edit::DataStore::writing);
    let policy = match &data_store {
        Some(data_store) => policy.clone().reading_external_from(data_store),
        None => policy.clone(),
    };
    // Oak's extraction, when the run reproduces it, reads the definition's
    // own Tika settings.
    let policy = &policy
        .for_definition(definition, &selected.definition.path)
        .map_err(index_error_to_store_error)?;
    // The walk starts at the definition's owner, and every document's path
    // is relative to it, as Oak's fulltext editor's root path is `/`
    // whichever node owns the definition (`lucene-oak-documents.md` §7.2).
    let subject = crate::writer::index::lucene_reindex::LuceneRebuildSubject {
        state_root: owner,
        definition: &selected.definition,
        rules: &rules,
        policy,
        segment_directory: &segment_directory,
        runs: location,
        budget,
    };
    let built = crate::writer::index::lucene_reindex::rebuild_lucene_index_into(
        &subject,
        data_store.as_ref(),
        writer,
        observer,
    )?;
    let children = vec![(
        crate::index::lucene::INDEX_DATA_CHILD_NAME.to_owned(),
        built.data_record,
    )];
    let report = DefinitionReport::RebuiltIndex {
        documents: built.documents,
        nodes_visited: built.nodes_visited,
        files: built.files.clone(),
        segment_bytes: built.segment_bytes,
    };
    let verification = Verification::LuceneSegment {
        documents: built.documents,
        files: built.files.clone(),
    };
    Ok((children, report, verification, built))
}
