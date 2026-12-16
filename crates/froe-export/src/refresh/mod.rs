//! Refreshing an existing Parquet export in place.
//!
//! A full export decodes the whole content tree; a refresh decodes the
//! affected nodes or subtrees since the export was taken. For a large,
//! shallow export with few properties, it can replace the whole scope
//! as one range, skipping both the diff and merge. The mechanism:
//!
//! 1. **Lock.** The output directory's advisory lock
//!    ([`lock_export_directory`]) serializes concurrent froe exports,
//!    so no live writer's temporaries are swept and no rival's renames
//!    interleave the refresh.
//! 2. **Validate.** Both files of an existing export carry an
//!    [`ExportProvenance`] stamp in their footers. The files are a
//!    usable base when both match their expected table schemas and
//!    carry agreeing stamps for the requested root path and depth
//!    limit. Missing files, unexpected schemas, foreign Parquet files,
//!    and disagreeing stamps all make the export
//!    [`ParquetRefresh::NotReusable`]; its `replaceable` flag records
//!    whether a full export may replace the files without being asked
//!    (they are absent or verifiably froe's own at the requested
//!    scope) or must wait for an explicit rebuild.
//! 3. **Diff.** The store's head is pinned once
//!    ([`Repository::head_record_identifier`]), so a live repository
//!    cannot tear the refresh. The [revision diff](diff_export_paths)
//!    yields changed paths within the stamped depth limit. It prunes unchanged
//!    subtrees by record identifier and folds each difference into a dirty
//!    range as it arrives.
//! 4. **Delta.** Changed paths become *dirty ranges*: an added node
//!    re-exports its whole subtree, a removed node excises its subtree's
//!    rows, a property change re-exports just that node's rows. When
//!    same-name entries change, their parent is re-exported so traversal
//!    includes every entry. The replacements are exported — at the pinned
//!    revision — into temporary delta files.
//! 5. **Merge.** Old rows and delta rows merge into fresh files: old
//!    rows inside a dirty range are dropped, the range's replacement
//!    rows are written in their place. The base files' stamps are
//!    validated on the very readers the merge consumes — an open
//!    handle keeps its bytes even if its pathname is replaced, so a
//!    base swapped by a writer outside the lock is caught, never
//!    merged under the new head. Rows stay nearly document-ordered,
//!    keeping path-column statistics selective.
//! 6. **Swap.** The merged files replace the old ones
//!    ([`replace_export_output`]), each rename atomic and durable.
//!    The *pair* is not one transaction — a crash or a concurrent
//!    reader between the two renames can observe new nodes with old
//!    properties — so the stamps exist in both files: a later froe run
//!    detects the disagreement and rebuilds, and query-side tooling
//!    can compare every `froe.*` stamp key across both footers for a
//!    consistent pair before trusting a result.
//!
//! The result is exactly the row set a full export of the pinned
//! revision would produce; a refresh never leaves stale rows behind.
//!
//! By default, a current export passes on its schemas and stamps alone.
//! Set [`ParquetRefreshChecks::verify_rows`] to decode every row in both
//! tables before reporting [`ParquetRefresh::Current`].

use std::cell::RefCell;
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};

use froe::content::node::NodeState;
#[cfg(test)]
use froe::progress::DiscardedProgress;
use froe::segment::record::RecordIdentifier;
use froe::store::Repository;
use froe::tooling::diff::{NodeDifference, PathDifference, diff_export_paths};

use crate::export::{ExportSink, ExportedNode, export_node};
use crate::output_file::{
    create_export_directory, create_export_output, lock_export_directory, replace_export_output,
    sweep_temporary_outputs, temporary_output_name,
};
use crate::parquet::{
    ExportProvenance, NodeRow, ParquetExportOptions, ParquetSink, PropertyRow, provenance_of,
};

mod assessment;
mod delta;
#[cfg(test)]
mod duplicate_tests;
mod equivalence;
#[cfg(test)]
mod head_tests;
mod merge;
mod ranges;
#[cfg(test)]
mod test_support;

pub use assessment::*;
pub(crate) use delta::*;
pub(crate) use merge::*;
pub(crate) use ranges::*;
#[cfg(test)]
pub(crate) use test_support::*;

/// The nodes table's file name within the export directory.
pub const NODES_FILE_NAME: &str = "nodes.parquet";

/// The properties table's file name within the export directory.
pub const PROPERTIES_FILE_NAME: &str = "properties.parquet";

/// The conceptual file names the delta temp files derive from; the
/// `.delta.` infix keeps their sweep pattern apart from the real
/// tables' temp files.
pub(crate) const NODES_DELTA_FILE_NAME: &str = "nodes.delta.parquet";

pub(crate) const PROPERTIES_DELTA_FILE_NAME: &str = "properties.delta.parquet";

/// The outcome of attempting to refresh an existing Parquet export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParquetRefresh {
    /// The existing export already reflects the repository head; no
    /// table was rewritten.
    Current {
        /// The head revision the export reflects.
        revision: String,
    },
    /// The export was refreshed to the repository head.
    Refreshed {
        /// The head revision the export now reflects.
        revision: String,
        /// How many ranges were replaced, including a possible single
        /// replacement of the entire scope.
        ranges: u64,
        /// How many nodes were re-exported.
        nodes: u64,
    },
    /// The existing files cannot serve as a refresh base.
    NotReusable {
        /// Why the files are unusable, phrased for the operator.
        reason: String,
        /// Whether a full export may replace the files uninvited: they
        /// are absent, or they validated as this tool's own export of
        /// the requested subtree (stale, partial, or corrupt refresh
        /// residue). Foreign files and exports of a different scope
        /// stay untouched until the caller passes the explicit rebuild
        /// flag — replacing them uninvited could destroy data froe
        /// does not own.
        replaceable: bool,
    },
    /// The exported path does not exist at the head revision — the
    /// same verdict a full export reports for a missing path, with the
    /// existing export left untouched.
    Missing,
}

/// Refreshes the Parquet export in `output_directory` to the
/// repository's current head, decoding the affected nodes or subtrees since the
/// export was taken. `root_path` and `depth` must match the original
/// export's, or the export is [`ParquetRefresh::NotReusable`].
/// `on_node` receives the running count of re-exported nodes as the
/// refresh progresses. This can include the entire scope for a wide,
/// shallow tree where a single walk is cheaper than a diff and merge.
///
/// The repository is read at one pinned head revision throughout, so a
/// live writer cannot tear the refresh. A fallback head requires explicit
/// authorization through [`refresh_parquet_export_with_policy`]. Hard errors (an unreadable
/// store, unwritable output) abort; every content-level surprise —
/// missing, foreign, or disagreeing files, a compacted-away stamped
/// revision, rows that do not decode — resolves to
/// [`ParquetRefresh::NotReusable`].
pub fn refresh_parquet_export(
    repository: &Repository,
    root_path: &str,
    depth: Option<usize>,
    output_directory: &Path,
    options: &ParquetExportOptions,
    on_node: &mut dyn FnMut(u64),
) -> froe::Result<ParquetRefresh> {
    refresh_parquet_export_with_stats(
        repository,
        root_path,
        depth,
        output_directory,
        options,
        on_node,
    )
    .map(|(outcome, _)| outcome)
}

/// Like [`refresh_parquet_export`], also returning the number of rows
/// written by the merge across both tables. A direct replacement of
/// the whole scope needs no merge and reports zero.
pub fn refresh_parquet_export_with_stats(
    repository: &Repository,
    root_path: &str,
    depth: Option<usize>,
    output_directory: &Path,
    options: &ParquetExportOptions,
    on_node: &mut dyn FnMut(u64),
) -> froe::Result<(ParquetRefresh, u64)> {
    refresh_parquet_export_with_policy(
        repository,
        root_path,
        depth,
        output_directory,
        options,
        froe::writer::backup::SourceHeadPolicy::RequireNewest,
        on_node,
    )
}

/// Like [`refresh_parquet_export_with_stats`], accepting an explicit
/// decision about an unresolved journal tip. Inspect the pinned
/// [`Repository::head_journal_entry`] before allowing an older head.
pub fn refresh_parquet_export_with_policy(
    repository: &Repository,
    root_path: &str,
    depth: Option<usize>,
    output_directory: &Path,
    options: &ParquetExportOptions,
    policy: froe::writer::backup::SourceHeadPolicy,
    on_node: &mut dyn FnMut(u64),
) -> froe::Result<(ParquetRefresh, u64)> {
    refresh_parquet_export_with_checks(
        repository,
        root_path,
        depth,
        output_directory,
        options,
        ParquetRefreshChecks {
            source_head: policy,
            verify_rows: false,
        },
        on_node,
    )
}

/// Checks applied while refreshing an existing export.
#[derive(Clone, Copy)]
pub struct ParquetRefreshChecks {
    /// Whether an older journal head is authorized.
    pub source_head: froe::writer::backup::SourceHeadPolicy,
    /// Decode all rows before accepting a current export.
    pub verify_rows: bool,
}

/// Like [`refresh_parquet_export_with_policy`], with optional full row
/// decoding under the output directory lock before a current result.
pub fn refresh_parquet_export_with_checks(
    repository: &Repository,
    root_path: &str,
    depth: Option<usize>,
    output_directory: &Path,
    options: &ParquetExportOptions,
    checks: ParquetRefreshChecks,
    on_node: &mut dyn FnMut(u64),
) -> froe::Result<(ParquetRefresh, u64)> {
    if checks.source_head == froe::writer::backup::SourceHeadPolicy::RequireNewest
        && repository.head_requires_confirmation()
    {
        return Err(froe::Error::InvalidFormat {
            details: format!(
                "refusing to refresh from older head {}",
                repository.head_record_identifier()
            ),
        });
    }
    create_export_directory(repository.directory(), output_directory)?;
    let _lock = lock_export_directory(output_directory)?;
    let validated = match validate(repository, output_directory, root_path, depth) {
        Ok(base) => base,
        Err(rejection) => {
            return Ok((
                ParquetRefresh::NotReusable {
                    reason: rejection.reason,
                    replaceable: rejection.replaceable,
                },
                0,
            ));
        }
    };
    let revision = repository.head_record_identifier();
    let revision_text = revision.to_string();
    if validated.provenance.revision() == revision_text {
        return current_export(&validated, revision_text, checks.verify_rows);
    }
    let cache = equivalence::EquivalentHead::inspect(output_directory, &validated, &revision_text);
    if cache.matches() {
        return current_export(&validated, revision_text, checks.verify_rows);
    }
    let ranges = match replacement_ranges(repository, &validated) {
        Ok(ranges) => ranges,
        Err(error @ froe::Error::SegmentNotFound { .. }) => {
            // Validation resolved the stamped revision moments ago, so
            // this is a segment vanishing mid-refresh — a compaction
            // racing us. The base is unusable but undeniably ours.
            return Ok((
                ParquetRefresh::NotReusable {
                    reason: format!(
                        "the stamped revision {} no longer resolves ({error}); \
                     the store was likely compacted since the export",
                        validated.provenance.revision()
                    ),
                    replaceable: true,
                },
                0,
            ));
        }
        Err(error) => return Err(error),
    };
    if ranges.iter().any(|range| {
        range.path == validated.provenance.root_path() && range.replacement == Replacement::Excise
    }) {
        return Ok((ParquetRefresh::Missing, 0));
    }
    if ranges.is_empty() {
        let result = current_export(&validated, revision_text, checks.verify_rows)?;
        if matches!(result.0, ParquetRefresh::Current { .. }) {
            cache.remember(repository.directory());
        }
        return Ok(result);
    }
    apply_ranges(
        repository,
        validated,
        &ranges,
        output_directory,
        options,
        on_node,
    )
}

/// Plan one complete replacement or fold the diff directly into dirty
/// ranges, without retaining the (potentially much larger) change set.
fn replacement_ranges(
    repository: &Repository,
    validated: &ValidatedBase,
) -> froe::Result<Vec<DirtyRange>> {
    #[cfg(test)]
    head_tests::RANGE_PLANS.set(head_tests::RANGE_PLANS.get() + 1);
    let provenance = &validated.provenance;
    let depth = provenance.depth_limit();
    let whole_scope = validated.prefer_whole_scope(repository)?;
    let complete = || DirtyRange {
        path: provenance.root_path().to_owned(),
        subtree: true,
        replacement: Replacement::ReExport { depth },
    };
    if whole_scope && depth.is_none() && !validated.may_have_inline_binaries() {
        return Ok(vec![complete()]);
    }
    // A changed record can reflect only descendants outside the depth
    // limit or new inline bytes of the same length. Confirm a visible
    // change before replacing a wide projection.
    let mut ranges = Vec::new();
    let previous = froe::journal::parse_record_identifier_text(provenance.revision())
        .expect("validated revision");
    diff_export_paths(
        repository,
        previous,
        provenance.root_path(),
        depth,
        &mut |difference| {
            if whole_scope {
                if ranges.is_empty() {
                    ranges.push(complete());
                }
            } else if let Some(range) = dirty_range_for(difference, provenance.root_path(), depth) {
                ranges.push(range);
            }
        },
    )?;
    normalize_dirty_ranges(&mut ranges);
    Ok(ranges)
}

/// Export, merge if necessary, and swap under the same export lock.
/// Keep the validated readers open from inspection through the merge.
fn apply_ranges(
    repository: &Repository,
    validated: ValidatedBase,
    ranges: &[DirtyRange],
    output_directory: &Path,
    options: &ParquetExportOptions,
    on_node: &mut dyn FnMut(u64),
) -> froe::Result<(ParquetRefresh, u64)> {
    let ValidatedBase {
        provenance, base, ..
    } = validated;
    let depth = provenance.depth_limit();
    let revision = repository.head_record_identifier();
    let revision_text = revision.to_string();
    for file_name in [
        NODES_FILE_NAME,
        PROPERTIES_FILE_NAME,
        NODES_DELTA_FILE_NAME,
        PROPERTIES_DELTA_FILE_NAME,
    ] {
        sweep_temporary_outputs(output_directory, file_name)?;
    }
    let mut temporaries = TemporaryFiles::default();
    let merged_nodes =
        temporaries.track(output_directory.join(temporary_output_name(NODES_FILE_NAME)));
    let merged_properties =
        temporaries.track(output_directory.join(temporary_output_name(PROPERTIES_FILE_NAME)));

    let new_provenance =
        ExportProvenance::new(revision_text.clone(), provenance.root_path(), depth);
    let complete = matches!(ranges, [range] if range.subtree
        && range.path == provenance.root_path()
        && range.replacement == (Replacement::ReExport { depth }));
    let (delta_nodes, delta_properties) = if complete {
        (merged_nodes.clone(), merged_properties.clone())
    } else {
        (
            temporaries.track(output_directory.join(temporary_output_name(NODES_DELTA_FILE_NAME))),
            temporaries
                .track(output_directory.join(temporary_output_name(PROPERTIES_DELTA_FILE_NAME))),
        )
    };
    let nodes = export_ranges(
        repository,
        revision,
        provenance.root_path(),
        ranges,
        TablePaths {
            nodes: &delta_nodes,
            properties: &delta_properties,
            stamp: complete.then_some(&new_provenance),
        },
        options,
        on_node,
    )?;
    let merged_rows = if complete {
        0
    } else {
        let [base_nodes, base_properties] = &base;
        match merge_tables(
            repository,
            TableMerge {
                previous: base_nodes,
                delta: &delta_nodes,
                merged: &merged_nodes,
            },
            TableMerge {
                previous: base_properties,
                delta: &delta_properties,
                merged: &merged_properties,
            },
            ranges,
            &new_provenance,
            options,
        )? {
            MergeVerdict::Done(rows) => rows,
            MergeVerdict::Unusable(reason) => {
                return Ok((
                    ParquetRefresh::NotReusable {
                        reason,
                        replaceable: true,
                    },
                    0,
                ));
            }
        }
    };
    drop(base);
    replace_export_output(&merged_nodes, &output_directory.join(NODES_FILE_NAME))?;
    replace_export_output(
        &merged_properties,
        &output_directory.join(PROPERTIES_FILE_NAME),
    )?;
    Ok((
        ParquetRefresh::Refreshed {
            revision: revision_text,
            ranges: ranges.len() as u64,
            nodes,
        },
        merged_rows,
    ))
}

/// Temporary files removed when the guard drops — after success the
/// renames have already moved the merged files out of the list's
/// paths, so only genuine leftovers (a failed delta, an interrupted
/// merge) are swept.
#[derive(Default)]
pub(crate) struct TemporaryFiles(Vec<PathBuf>);

impl TemporaryFiles {
    /// Registers `path` for removal and returns it.
    pub(crate) fn track(&mut self, path: PathBuf) -> PathBuf {
        self.0.push(path.clone());
        path
    }
}

impl Drop for TemporaryFiles {
    fn drop(&mut self) {
        for path in &self.0 {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ParquetRefresh;
    use super::*;
    use crate::parquet::read_export_provenance;
    use froe::content::PropertyType;
    use froe::writer::record_writer::{ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite};
    use std::path::Path;

    #[test]
    fn a_refresh_reproduces_a_full_export() {
        let directory = TestDirectory::new("round-trip");
        populate_first(&directory.store());
        let first_revision = full_export(
            &directory.store(),
            "/content",
            None,
            &directory.export(),
            None,
        );
        assert_eq!(
            read_export_provenance(&directory.export().join("nodes.parquet"))
                .expect("read")
                .expect("stamped")
                .revision(),
            first_revision,
            "the full export stamps its revision"
        );

        populate_second(&directory.store());
        let second_revision = head_revision(&directory.store());
        let outcome = refresh(&directory.store(), "/content", None, &directory.export());
        assert_eq!(
            outcome,
            ParquetRefresh::Refreshed {
                revision: second_revision.clone(),
                ranges: 4,
                nodes: 5,
            },
            "two property changes, one addition, one removal; five re-exported nodes"
        );

        let reference = directory.path.join("reference");
        full_export(&directory.store(), "/content", None, &reference, None);
        assert_eq!(
            node_rows(&directory.export()),
            node_rows(&reference),
            "the refreshed nodes table equals a full export's"
        );
        assert_eq!(
            property_rows(&directory.export()),
            property_rows(&reference),
            "the refreshed properties table equals a full export's"
        );
        assert_eq!(
            read_export_provenance(&directory.export().join("properties.parquet"))
                .expect("read")
                .expect("stamped")
                .revision(),
            second_revision,
            "the refreshed export stamps the new revision"
        );
        // No refresh residue may linger in the export directory.
        let mut leftovers: Vec<String> = std::fs::read_dir(directory.export())
            .expect("read dir")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        leftovers.sort();
        assert_eq!(
            leftovers,
            vec![
                ".froe-export.lock".to_owned(),
                "nodes.parquet".to_owned(),
                "properties.parquet".to_owned(),
            ],
            "only the two tables and the lock file remain"
        );
    }

    #[test]
    fn wide_shallow_refresh_replaces_one_range_only_when_the_scope_moves() {
        assert_wide_refresh(None);
        assert_wide_refresh(Some(1));
    }

    fn assert_wide_refresh(depth: Option<usize>) {
        let directory = TestDirectory::new("wide");
        let store = directory.store();
        let output = directory.export();
        let reference = directory.path.join("reference");
        let mut entries = Vec::new();
        let mut first = None;
        revise(&store, |writer| {
            let shared = writer.leaf(&[]);
            entries = (0..4096).map(|i| (format!("item{i}"), shared)).collect();
            let folder = writer.node(&[], &ChildNodesToWrite::Many(entries.clone()));
            first = Some(folder);
            writer.child("folder", folder, &[])
        });
        let base = full_export(&store, "/folder", depth, &output, None);
        revise(&store, |writer| writer.child("folder", first.unwrap(), &[]));
        assert_eq!(
            refresh(&store, "/folder", depth, &output),
            ParquetRefresh::Current {
                revision: head_revision(&store)
            }
        );

        if depth.is_some() {
            // Only a grandchild is new. The folder record changed but
            // the exported rows and both footers should stay untouched.
            revise(&store, |writer| {
                let deep = writer.leaf(&[]);
                entries[45].1 = writer.child("outside", deep, &[]);
                let folder = writer.node(&[], &ChildNodesToWrite::Many(entries.clone()));
                writer.child("folder", folder, &[])
            });
            head_tests::expect_current(&store, "/folder", depth, &output, 1);
            head_tests::expect_current(&store, "/folder", depth, &output, 0);
            for name in [NODES_FILE_NAME, PROPERTIES_FILE_NAME] {
                let stamp = read_export_provenance(&output.join(name)).unwrap().unwrap();
                assert_eq!(stamp.revision(), base);
            }
        }
        revise(&store, |writer| {
            let changed = writer.property("title", PropertyType::String, "new");
            entries[45].1 = writer.leaf(&[changed]);
            let folder = writer.node(&[], &ChildNodesToWrite::Many(entries));
            writer.child("folder", folder, &[])
        });
        let revision = full_export(&store, "/folder", depth, &reference, None);
        let repository =
            Repository::open_regular_with_journal_limit(&store, 0, &mut DiscardedProgress).unwrap();
        let mut reported = 0;
        let (outcome, merged_rows) = refresh_parquet_export_with_stats(
            &repository,
            "/folder",
            depth,
            &output,
            &ParquetExportOptions::default(),
            &mut |count| reported = count,
        )
        .unwrap();
        assert_eq!(merged_rows, 0);
        assert_eq!(reported, 4097);
        assert_eq!(
            outcome,
            ParquetRefresh::Refreshed {
                revision: revision.clone(),
                ranges: 1,
                nodes: reported,
            }
        );
        for name in [NODES_FILE_NAME, PROPERTIES_FILE_NAME] {
            let stamp = read_export_provenance(&output.join(name)).unwrap().unwrap();
            assert_eq!(stamp.revision(), revision);
            assert_eq!(stamp.root_path(), "/folder");
            assert_eq!(stamp.depth_limit(), depth);
        }
        assert_eq!(node_rows(&output), node_rows(&reference));
        assert_eq!(property_rows(&output), property_rows(&reference));
    }

    #[test]
    fn a_removed_export_root_reports_missing() {
        let directory = TestDirectory::new("root-removed");
        populate_first(&directory.store());
        full_export(
            &directory.store(),
            "/content",
            None,
            &directory.export(),
            None,
        );

        revise(&directory.store(), |writer| writer.leaf(&[]));
        let outcome = refresh(&directory.store(), "/content", None, &directory.export());
        assert_eq!(
            outcome,
            ParquetRefresh::Missing,
            "a vanished export root follows the missing-path contract"
        );
        assert_eq!(
            node_rows(&directory.export()).len(),
            6,
            "the existing export stays untouched"
        );
    }

    #[test]
    fn a_depth_limited_export_refreshes_within_the_limit() {
        let directory = TestDirectory::new("depth-limited");
        populate_first(&directory.store());
        full_export(
            &directory.store(),
            "/content",
            Some(1),
            &directory.export(),
            None,
        );
        let nodes_before = node_rows(&directory.export());
        assert_eq!(nodes_before.len(), 4, "depth 1 keeps the children only");

        populate_second(&directory.store());
        let outcome = refresh(&directory.store(), "/content", Some(1), &directory.export());
        assert!(
            matches!(outcome, ParquetRefresh::Refreshed { .. }),
            "the limited export refreshes: {outcome:?}"
        );

        let reference = directory.path.join("reference");
        full_export(&directory.store(), "/content", Some(1), &reference, None);
        assert_eq!(node_rows(&directory.export()), node_rows(&reference));
        assert_eq!(
            property_rows(&directory.export()),
            property_rows(&reference)
        );
        assert!(
            node_rows(&directory.export())
                .iter()
                .all(|row| row.depth <= 1),
            "nothing below the limit appears"
        );
    }

    #[test]
    fn depth_zero_refresh_skips_the_export_roots_child_map() {
        assert_refresh_stops_at_depth(0);
    }

    #[test]
    fn depth_limited_refresh_skips_child_maps_at_the_boundary() {
        assert_refresh_stops_at_depth(2);
    }

    fn assert_refresh_stops_at_depth(depth: usize) {
        use froe::segment::identifier::SegmentIdentifier;
        use froe::tooling::diff::diff_revisions_visiting_paths;

        let directory = TestDirectory::new(&format!("unreadable-child-map-at-depth-{depth}"));
        let store = directory.store();
        let output = directory.export();
        let write = |title, children| {
            revise(&store, |writer| {
                let property = writer.property("title", PropertyType::String, title);
                let mut node = writer.node(&[property], &children);
                for _ in 0..depth {
                    node = writer.child("inside", node, &[]);
                }
                writer.child("content", node, &[])
            });
        };
        write("before", ChildNodesToWrite::Zero);
        let previous = full_export(&store, "/content", Some(depth), &output, None);

        let missing_segment = SegmentIdentifier::new(1, 0xA000_0000_0000_0000);
        let missing_map = RecordIdentifier::new(missing_segment, 1);
        write("after", ChildNodesToWrite::ManyExistingMap(missing_map));
        let current = head_revision(&store);
        let unlimited = diff_revisions_visiting_paths(
            &store,
            &previous,
            &current,
            "/content",
            &mut DiscardedProgress,
            &mut |_| {},
        );
        assert!(matches!(
            unlimited,
            Err(froe::Error::SegmentNotFound { segment_identifier }) if segment_identifier == missing_segment
        ));

        assert_eq!(
            refresh(&store, "/content", Some(depth), &output),
            ParquetRefresh::Refreshed {
                revision: current,
                ranges: 1,
                nodes: 1,
            }
        );
        let reference = directory.path.join("reference");
        full_export(&store, "/content", Some(depth), &reference, None);
        assert_eq!(node_rows(&output), node_rows(&reference));
        assert_eq!(property_rows(&output), property_rows(&reference));
    }

    #[test]
    fn an_out_of_depth_removal_reports_current() {
        let directory = TestDirectory::new("deep-removal");
        populate_first(&directory.store());
        full_export(
            &directory.store(),
            "/content",
            Some(1),
            &directory.export(),
            None,
        );
        let before = std::fs::read(directory.export().join("nodes.parquet")).expect("read");

        // Remove only /content/kept/leaf — depth 2, outside the export.
        revise(&directory.store(), |writer| {
            let ratio = writer.property("ratio", PropertyType::Double, "2.5");
            let jcr_content = writer.leaf(&[ratio]);
            let kept = writer.leaf(&[]);
            let x_node = writer.leaf(&[]);
            let flag = writer.property("flag", PropertyType::Boolean, "true");
            let subtree = writer.child("x", x_node, &[flag]);
            let title = writer.property("title", PropertyType::String, "Hello");
            let count = writer.property("count", PropertyType::Long, "42");
            let data = writer.binary("data", &[1, 2, 3]);
            let content = writer.node(
                &[title, count, data],
                &ChildNodesToWrite::Many(vec![
                    ("jcr:content".to_owned(), jcr_content),
                    ("kept".to_owned(), kept),
                    ("subtree".to_owned(), subtree),
                ]),
            );
            writer.child("content", content, &[])
        });
        let outcome = refresh(&directory.store(), "/content", Some(1), &directory.export());
        assert!(
            matches!(outcome, ParquetRefresh::Current { .. }),
            "a removal outside the depth limit is a no-op: {outcome:?}"
        );
        assert_eq!(
            std::fs::read(directory.export().join("nodes.parquet")).expect("read"),
            before,
            "and the tables are not rewritten"
        );
    }

    #[test]
    fn a_wide_export_skips_replacement_for_new_bytes_of_the_same_length() {
        let directory = TestDirectory::new("wide-inline");
        let store = directory.store();
        let output = directory.export();
        let write = |byte| {
            revise(&store, |writer| {
                let shared = writer.leaf(&[]);
                let entries = (0..4096).map(|i| (format!("item{i}"), shared)).collect();
                let data = writer.binary("data", &[byte]);
                writer.node(&[data], &ChildNodesToWrite::Many(entries))
            });
        };
        write(1);
        full_export(&store, "/", None, &output, None);
        write(2);
        assert_eq!(
            refresh(&store, "/", None, &output),
            ParquetRefresh::Current {
                revision: head_revision(&store)
            }
        );
    }

    #[test]
    fn inline_binaries_compare_by_exported_length_only() {
        let directory = TestDirectory::new("inline-length");
        let store = directory.store();
        let output = directory.export();
        let write = |byte, length, reference: &str| {
            revise(&store, |writer| {
                let data = writer.binary("data", &[byte; 3]);
                let inline = writer
                    .writer
                    .write_binary_content(&vec![byte; length])
                    .unwrap();
                let external = writer
                    .writer
                    .write_external_binary_identifier(reference)
                    .unwrap();
                let files = PropertyToWrite {
                    name: "files".to_owned(),
                    property_type: PropertyType::Binary,
                    values: PropertyValuesToWrite::Multiple(vec![inline, external]),
                };
                writer.leaf(&[data, files])
            });
        };
        write(1, 50_000, "ref-a");
        let before = full_export(&store, "/", None, &output, None);
        write(2, 50_000, "ref-a");
        let head = head_revision(&store);
        let differences = froe::tooling::diff::diff_revisions(&store, &before, &head, "/").unwrap();
        assert_eq!(
            differences.len(),
            2,
            "ordinary diff compares both binaries by bytes"
        );
        assert_eq!(
            refresh(&store, "/", None, &output),
            ParquetRefresh::Current { revision: head }
        );
        for name in [NODES_FILE_NAME, PROPERTIES_FILE_NAME] {
            let stamp = read_export_provenance(&output.join(name)).unwrap().unwrap();
            assert_eq!(stamp.revision(), before);
        }

        for reference in ["ref-a", "ref-b"] {
            write(2, 50_001, reference);
            assert!(matches!(
                refresh(&store, "/", None, &output),
                ParquetRefresh::Refreshed { .. }
            ));
            let expected = directory.path.join("reference");
            full_export(&store, "/", None, &expected, None);
            assert_eq!(property_rows(&output), property_rows(&expected));
        }
    }

    #[test]
    fn duplicate_property_occurrences_refresh_independently() {
        let directory = TestDirectory::new("duplicate-properties");
        let store = directory.store();
        let output = directory.export();
        let reference = directory.path.join("reference");
        let write = |values: &[&str]| {
            revise(&store, |writer| {
                let properties: Vec<_> = values
                    .iter()
                    .map(|value| writer.property("?abc", PropertyType::String, value))
                    .collect();
                writer.leaf(&properties)
            });
        };
        write(&["same", "other"]);
        full_export(&store, "/", None, &output, None);
        for values in [&["same"][..], &["same", "same"], &["same", "new"]] {
            write(values);
            let revision = full_export(&store, "/", None, &reference, None);
            assert_eq!(
                refresh(&store, "/", None, &output),
                ParquetRefresh::Refreshed {
                    revision,
                    ranges: 1,
                    nodes: 1
                }
            );
            assert_eq!(property_rows(&output), property_rows(&reference));
        }
        write(&["same", "new"]);
        assert!(matches!(
            refresh(&store, "/", None, &output),
            ParquetRefresh::Current { .. }
        ));
    }

    #[test]
    fn a_type_only_property_change_refreshes() {
        let directory = TestDirectory::new("type-only");
        let populate = |directory: &Path, property_type: PropertyType| {
            revise(directory, |writer| {
                let tags = PropertyToWrite {
                    name: "tags".to_owned(),
                    property_type,
                    values: PropertyValuesToWrite::Multiple(Vec::new()),
                };
                let content = writer.leaf(&[tags]);
                writer.child("content", content, &[])
            });
        };
        populate(&directory.store(), PropertyType::String);
        full_export(
            &directory.store(),
            "/content",
            None,
            &directory.export(),
            None,
        );

        populate(&directory.store(), PropertyType::Long);
        let outcome = refresh(&directory.store(), "/content", None, &directory.export());
        assert!(
            matches!(outcome, ParquetRefresh::Refreshed { .. }),
            "an empty String[] to Long[] retype is a change: {outcome:?}"
        );
        let rows = property_rows(&directory.export());
        let tags: Vec<_> = rows.iter().filter(|row| row.name == "tags").collect();
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].property_type, "Long", "the retyped property row");
    }
}
