//! The offline commands' Lucene files in a data store: `froe index reindex
//! --data-store` and `froe index import --data-store`.
//!
//! `docs/analysis/index-lucene-storage.md` §4 is the reference. With a
//! `GarbageCollectableBlobStore` bound, Oak's Lucene provider writes every
//! index file through `BlobFactory.getBlobStoreBlobFactory` — the async
//! indexer's `DefaultDirectoryFactory` and `LuceneIndexImporter`'s
//! `OakDirectory` alike — so each file is `DataStoreBlobStore.writeBlob`:
//! an in-memory `0x` id up to the minimum record length, a record and a
//! blob-id tracker line above it. The two paths differ in what surrounds
//! the write:
//!
//! * **The async indexer** wraps the directory in `IndexCopier`'s
//!   `CopyOnWriteDirectory` (on by default, whatever the reindex flag),
//!   whose copier thread uploads each file Lucene closes and skips one
//!   Lucene deleted first. Whether it reaches a file Lucene writes and
//!   deletes before the commit (a compound segment's per-format files, a
//!   segment merged away) is thread scheduling; froe writes the
//!   interleaving in which the copier reaches each such file only after
//!   Lucene deleted it (below): no record and no tracker line for it. It
//!   hands the directory the active deleted-blob collector's callback,
//!   which marks every new file while the collector's flag is up
//!   (`R-lucene-active-deletion`). Within one `IndexUpdate`, the reindexed
//!   definitions' writers close in the iteration order of its
//!   `HashMap<String, Editor> reindex`, and `CopyOnWriteDirectory.close`
//!   waits for its uploads, so one definition's records are tracked before
//!   the next one's.
//! * **The importer** writes a plain `OakDirectory` with
//!   `BlobDeletionCallback.NOOP`: no copier, no transient file, no marking.
//!   It walks `ArrayListValuedHashMap<lane, IndexInfo>` — lanes in
//!   `HashMap` order, each lane's indexes in the order `File.listFiles`
//!   gave them — then each index's directories and files in
//!   `File.list` order: the platform's directory order, which froe reads the
//!   same way.
//!
//! # The copier's schedule
//!
//! `CopyOnWriteDirectory` queues a copy task as Lucene closes each file
//! and runs the queue, one task at a time, on `IndexCopier`'s executor; a
//! task skips its file when Lucene deleted it first (`deletedFilesLocal`,
//! `addCopyTask`), and `close` waits for the queue. Nothing on the
//! writer's thread waits for the copier before that `close`, so every
//! schedule from "each task as it is queued" to "no task before the
//! writer's `close`" is one a JVM can run, and they differ only in the
//! files Lucene writes and deletes before the commit: uploaded (a data
//! store record, a blob-id tracker line, a name in the buffered
//! directory's set) or not. froe writes the latter — the copier thread
//! reaches each such file only after Lucene deleted it — so none is
//! uploaded and the kept files go up in Lucene's close order. The pinned
//! image's own `IndexCopier`, its executor held until `IndexWriter.close`
//! returns, uploads exactly that
//! (`tests/fixtures/lucene-incremental/copier/EXPECTED.txt`, `lazy`); run
//! task by task as queued, it uploads the per-format files too (`eager`).
//! The content edit's `dirListing` order
//! ([`lucene_directory::listing`](crate::writer::index::lucene_directory::listing))
//! follows the same schedule.

use std::path::{Path, PathBuf};

use crate::content::node::{NodeState, PropertyValues};
use crate::content::property::PropertyValue;
use crate::error::{Error, Result};
use crate::java_hash::JavaHashMap;
use crate::store::Repository;
use crate::writer::content_edit::{DataStore, DataStoreOptions, EditError};

/// The rule for a store whose binaries live in a blob store not named.
pub(crate) const EXTERNAL_BLOB_STORE_RULE: &str = "R-external-blob-store";

/// The rule for a store whose deleted-blob collector was flagged.
pub(crate) const ACTIVE_DELETION_RULE: &str = "R-lucene-active-deletion";

/// `OakDirectory.PROP_UNSAFE_FOR_ACTIVE_DELETION`.
const UNSAFE_FOR_ACTIVE_DELETION: &str = "unsafeForActiveDeletion";

/// A refusal under `rule`, naming `at`.
pub(crate) fn refusal(rule: &'static str, at: &str, details: impl std::fmt::Display) -> Error {
    Error::IndexingStopped {
        rule: Some(rule),
        exception: None,
        details: format!("{rule}: {at}: {details}"),
    }
}

/// The named data store, checked against the store it serves and only
/// hashing: what a plan holds. The apply writes through
/// [`DataStore::writing`].
pub(crate) fn open(
    repository: &Repository,
    options: Option<&DataStoreOptions>,
) -> Result<Option<DataStore>> {
    options
        .map(|options| {
            DataStore::open(options, repository.archives()).map_err(|error| match error {
                EditError::Store(error) => error,
                refused @ EditError::Refused { .. } => Error::IndexingStopped {
                    rule: Some(EXTERNAL_BLOB_STORE_RULE),
                    exception: None,
                    details: refused.to_string(),
                },
            })
        })
        .transpose()
}

/// `R-external-blob-store` for a store whose archives reference external
/// binaries — the mark of a deployment with a blob store, where Oak's
/// Lucene provider writes every index file — when no data store is named.
pub(crate) fn refuse_without_data_store(
    repository: &Repository,
    data_store: Option<&DataStore>,
    what: &str,
) -> Result<()> {
    if data_store.is_none()
        && crate::writer::content_edit::uses_external_blob_store(repository.archives())
    {
        return Err(refusal(
            EXTERNAL_BLOB_STORE_RULE,
            what,
            "the store keeps binaries in an external blob store, where Oak writes every Lucene \
             index file (BlobStoreBlobFactory); name its FileDataStore with --data-store and \
             froe writes the files there as Oak does — it does not write them into segments \
             instead",
        ));
    }
    Ok(())
}

/// The first Lucene `:data` file — of `existing`, then of every index path
/// `ActiveDeletedBlobCollectorMBeanImpl` marks under `root` — that carries
/// `unsafeForActiveDeletion = true`, as the refusal's details.
///
/// `markCurrentIndexFilesUnsafeForActiveDeletion` walks
/// `IndexPathService.getIndexPaths()` ([`crate::index::definition::index_paths`]:
/// every `oak:QueryIndexDefinition` the node-type index lists, or the
/// root's when it does not declare the type) and marks each child of
/// `:data` of those whose `type` is `lucene`. Where the path service
/// throws (the node-type index unusable), the marking throws after the
/// flag was raised and leaves no trace, so whether it is up cannot be read
/// from the store at all: that is refused too.
pub(crate) fn active_deletion_marking(
    root: &NodeState<'_>,
    at: &str,
    existing: Option<&NodeState<'_>>,
) -> Result<Option<String>> {
    if let Some(existing) = existing
        && let Some(found) = marked(existing, at)?
    {
        return Ok(Some(marked_text(&found)));
    }
    let paths = match crate::index::definition::index_paths(root) {
        Ok(paths) => paths,
        Err(
            error @ (crate::index::IndexError::NodeTypeIndexUnusable { .. }
            | crate::index::IndexError::NodeTypeIndexHasNoData { .. }),
        ) => {
            return Ok(Some(format!(
                "{error}: Oak's index path service throws there, so the deleted-blob \
                 collector's MBean marks no file when it raises its flag, and whether the \
                 running JVM holds that flag — which marks every file Oak writes — cannot be \
                 read from the store"
            )));
        }
        Err(error) => {
            return Err(
                crate::writer::index::property_collector::index_error_to_store_error(error),
            );
        }
    };
    for path in paths {
        let Some(definition) = descend(root, &path)? else {
            continue;
        };
        let lucene = definition.property("type")?.is_some_and(|property| {
            matches!(&property.values, PropertyValues::Single(value) if value.as_text().as_deref() == Some("lucene"))
        });
        if !lucene {
            continue;
        }
        if let Some(data) = definition.child_node(crate::index::lucene::INDEX_DATA_CHILD_NAME)?
            && let Some(found) = marked(&data, &format!("{path}/:data"))?
        {
            return Ok(Some(marked_text(&found)));
        }
    }
    Ok(None)
}

/// The first file of `directory` marked unsafe for active deletion.
fn marked(directory: &NodeState<'_>, path: &str) -> Result<Option<String>> {
    for (name, file) in directory.child_node_entries()? {
        let flagged = file
            .property(UNSAFE_FOR_ACTIVE_DELETION)?
            .is_some_and(|property| {
                matches!(
                    property.values,
                    PropertyValues::Single(PropertyValue::Boolean(true))
                )
            });
        if flagged {
            return Ok(Some(format!("{path}/{name}")));
        }
    }
    Ok(None)
}

/// The refusal's details for a marked file.
fn marked_text(file: &str) -> String {
    format!(
        "{file} is marked unsafeForActiveDeletion: the deployment's deleted-blob collector \
         was flagged (ActiveDeletedBlobCollectorMBean), and whether the running JVM still \
         holds the flag — which marks every file Oak writes — is not in the store"
    )
}

/// The node at the absolute `path` under `root`.
fn descend<'store>(root: &NodeState<'store>, path: &str) -> Result<Option<NodeState<'store>>> {
    let mut node = Some(*root);
    for segment in path.split('/').filter(|segment| !segment.is_empty()) {
        node = match node {
            Some(parent) => parent.child_node(segment)?,
            None => None,
        };
    }
    Ok(node)
}

/// Appends `identifiers` to the blob-id tracker of the segment store at
/// `directory`, as `DataStoreBlobStore.updateTracker` does: a failure is
/// the tracker's, not the run's, and is not reported.
pub(crate) fn track(directory: &Path, content_root: &NodeState<'_>, identifiers: &[String]) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(0));
    let _tracked = crate::writer::content_edit::track_blob_identifiers(
        directory,
        content_root,
        identifiers.iter().map(String::as_str),
        now,
    );
}

/// One rebuilt definition, as the reindex's upload order needs it.
pub(crate) struct ReindexedDefinition<'run> {
    /// The definition's path.
    pub(crate) path: &'run str,
    /// The cycle that reindexes it — its lane, or the head's commit — or
    /// `None` for a definition no cycle reindexes (a reset).
    pub(crate) cycle: Option<&'run str>,
    /// The ids its files were written under, in upload order.
    pub(crate) uploads: &'run [String],
}

/// Every upload of a reindex run, in the order Oak's cycles make them.
///
/// Within one cycle, each `IndexUpdate` — the root's first, then each
/// nested `oak:index` parent as the traversal enters it, in child order —
/// closes the writers of its reindexed definitions in its `reindex`
/// `HashMap`'s order, keys inserted in `oak:index` child order. Between
/// cycles — lanes run on their own scheduled threads — any order is one
/// Oak produces; froe takes the run's.
pub(crate) fn reindex_upload_order(
    root: &NodeState<'_>,
    definitions: &[ReindexedDefinition<'_>],
) -> Result<Vec<String>> {
    let mut cycles: Vec<&str> = Vec::new();
    for definition in definitions {
        if let Some(cycle) = definition.cycle
            && !cycles.contains(&cycle)
        {
            cycles.push(cycle);
        }
    }
    let mut order = Vec::new();
    for cycle in cycles {
        let members: Vec<&ReindexedDefinition<'_>> = definitions
            .iter()
            .filter(|definition| definition.cycle == Some(cycle))
            .collect();
        let mut parents: Vec<(Vec<usize>, &str)> = Vec::new();
        for member in &members {
            let parent = oak_index_parent(member.path);
            if !parents.iter().any(|(_, known)| *known == parent) {
                parents.push((child_positions(root, parent)?, parent));
            }
        }
        parents.sort();
        for (_, parent) in parents {
            let mut reindex: JavaHashMap<()> = JavaHashMap::new();
            let definitions_node = descend(root, &format!("{parent}/oak:index"))?;
            let names = match definitions_node {
                Some(node) => node
                    .child_node_entries()?
                    .into_iter()
                    .map(|(name, _)| name)
                    .collect(),
                None => Vec::new(),
            };
            for name in names {
                let path = format!("{parent}/oak:index/{name}");
                if members.iter().any(|member| member.path == path) {
                    reindex.insert(path, ());
                }
            }
            for path in reindex.keys() {
                if let Some(member) = members.iter().find(|member| member.path == path) {
                    order.extend(member.uploads.iter().cloned());
                }
            }
        }
    }
    Ok(order)
}

/// The path of the node whose `oak:index` holds `definition`: empty for
/// the root's.
fn oak_index_parent(definition: &str) -> &str {
    definition
        .rsplit_once("/oak:index/")
        .map_or("", |(parent, _)| parent)
}

/// Where `path` sits in a depth-first walk of `root` in child order: the
/// position of each of its names among its parent's children. A node's
/// positions are a prefix of its descendants', so they sort first.
fn child_positions(root: &NodeState<'_>, path: &str) -> Result<Vec<usize>> {
    let mut positions = Vec::new();
    let mut node = Some(*root);
    for segment in path.split('/').filter(|segment| !segment.is_empty()) {
        let Some(parent) = node else {
            positions.push(usize::MAX);
            continue;
        };
        let entries = parent.child_node_entries()?;
        let position = entries.iter().position(|(name, _)| name == segment);
        positions.push(position.unwrap_or(usize::MAX));
        node = position.map(|at| entries[at].1);
    }
    Ok(positions)
}

/// A rebuilt definition's cycle and uploads, for
/// [`RebuiltDefinition`](crate::writer::index::apply::RebuiltDefinition):
/// its lane's cycle, or the head's commit for a definition rebuilt from
/// the head.
pub(crate) fn uploads_of(
    state: &crate::writer::index::selection::IndexingState,
    built: Option<crate::writer::index::lucene_reindex::LuceneRebuild>,
) -> (Option<String>, Vec<String>) {
    use crate::writer::index::selection::IndexingState;
    let cycle = match state {
        IndexingState::Head => Some("head".to_owned()),
        IndexingState::LaneCheckpoint { lane, .. } => Some(format!("lane {lane}")),
        IndexingState::ResetForReplay { .. } => None,
    };
    (cycle, built.map(|built| built.uploads).unwrap_or_default())
}

/// Appends a reindex run's uploads to the blob-id tracker, in
/// [`reindex_upload_order`], once every record is durable and before the
/// head moves.
pub(crate) fn track_reindex(
    directory: &Path,
    store: &crate::writer::store_writer::WritableRepository,
    rebuilt: &[crate::writer::index::apply::RebuiltDefinition],
) -> Result<()> {
    if rebuilt.iter().all(|definition| {
        definition
            .uploads
            .1
            .iter()
            .all(|identifier| identifier.starts_with("0x"))
    }) {
        return Ok(());
    }
    let Some(content_root) = store.head_node().child_node("root")? else {
        return Ok(());
    };
    let definitions: Vec<ReindexedDefinition<'_>> = rebuilt
        .iter()
        .map(|definition| ReindexedDefinition {
            path: &definition.path,
            cycle: definition.uploads.0.as_deref(),
            uploads: &definition.uploads.1,
        })
        .collect();
    let order = reindex_upload_order(&content_root, &definitions)?;
    track(directory, &content_root, &order);
    Ok(())
}

/// One imported directory, as the import's upload order needs it.
pub(crate) struct ImportedDirectory {
    /// The definition's async lane.
    pub(crate) lane: String,
    /// The definition's local directory under the input.
    pub(crate) index_directory: PathBuf,
    /// The mapped directory under it.
    pub(crate) source: PathBuf,
    /// Each file written, by name, with the id it was written under.
    pub(crate) uploads: Vec<(String, String)>,
}

/// Every upload of an import, in the order `IndexImporter.importIndexData`
/// makes them: lanes in `ArrayListValuedHashMap` order, keys inserted as
/// `IndexerInfo.getIndexes` lists the input's directories; each lane's
/// indexes in that listing's order; each index's directories, then files,
/// in `File.list` order.
pub(crate) fn import_upload_order(
    input: &Path,
    directories: &[ImportedDirectory],
) -> Result<Vec<String>> {
    let listed = listing(input)?;
    let mut indexes: Vec<&Path> = Vec::new();
    for directory in directories {
        if !indexes.contains(&directory.index_directory.as_path()) {
            indexes.push(&directory.index_directory);
        }
    }
    indexes.sort_by_key(|index| listed_position(&listed, index));
    // `new ArrayListValuedHashMap<>()`: a `HashMap` of initial capacity 16.
    let mut lanes: JavaHashMap<Vec<&Path>> = JavaHashMap::with_initial_capacity(16);
    for index in indexes {
        let Some(lane) = directories
            .iter()
            .find(|directory| directory.index_directory == index)
            .map(|directory| directory.lane.clone())
        else {
            continue;
        };
        match lanes.get_mut(&lane) {
            Some(members) => members.push(index),
            None => {
                lanes.insert(lane, vec![index]);
            }
        }
    }
    let mut order = Vec::new();
    for (_, members) in lanes.iter() {
        for index in members {
            let subdirectories = listing(index)?;
            let mut mapped: Vec<&ImportedDirectory> = directories
                .iter()
                .filter(|directory| directory.index_directory == *index)
                .collect();
            mapped.sort_by_key(|directory| listed_position(&subdirectories, &directory.source));
            for directory in mapped {
                let files = listing(&directory.source)?;
                let mut uploads: Vec<&(String, String)> = directory.uploads.iter().collect();
                uploads.sort_by_key(|(name, _)| {
                    files
                        .iter()
                        .position(|listed| listed.to_str() == Some(name.as_str()))
                        .unwrap_or(usize::MAX)
                });
                order.extend(
                    uploads
                        .into_iter()
                        .map(|(_, identifier)| identifier.clone()),
                );
            }
        }
    }
    Ok(order)
}

/// `File.list`: the directory's names in the platform's order — `readdir`,
/// which is what `std::fs::read_dir` returns too.
fn listing(directory: &Path) -> Result<Vec<std::ffi::OsString>> {
    std::fs::read_dir(directory)?
        .map(|entry| Ok(entry?.file_name()))
        .collect()
}

/// Where `path`'s own name falls in `listed`.
fn listed_position(listed: &[std::ffi::OsString], path: &Path) -> usize {
    path.file_name()
        .and_then(|name| listed.iter().position(|listed| listed == name))
        .unwrap_or(usize::MAX)
}

/// The pinned image's `CopyOnWriteDirectory` run under the copier schedule
/// `mode` names (`lazy`, the one froe writes, or `eager`): the files it
/// uploaded to the remote directory, in order
/// (`tests/fixtures/lucene-incremental/copier`).
#[cfg(test)]
pub(crate) fn image_copier_uploads(mode: &str) -> Vec<String> {
    let text = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/lucene-incremental/copier/EXPECTED.txt"),
    )
    .expect("the copier fixture");
    text.split("== ")
        .find_map(|run| run.strip_prefix(mode).map(str::to_owned))
        .expect("the run")
        .lines()
        .filter_map(|line| line.strip_prefix("upload ").map(str::to_owned))
        .collect()
}

#[cfg(all(test, unix))]
mod tests;
