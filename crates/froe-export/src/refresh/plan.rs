//! Choosing between incremental and whole-scope Parquet refreshes.
#[cfg(test)]
use super::head_tests;
use super::{
    DirtyRange, Replacement, Repository, ValidatedBase, diff_export_paths_until, dirty_range_for,
    normalize_dirty_ranges,
};
use std::ops::ControlFlow;

/// Plan one complete replacement or fold the diff directly into dirty
/// ranges, without retaining the (potentially much larger) change set.
pub(super) fn replacement_ranges(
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
    // The merge must rewrite every old row. Stop when even the lower
    // bound on changed nodes reaches a quarter of a substantial base.
    // Charge one path per node, not one per changed property, and cap
    // the estimated footprint before building the merge index.
    let limit = validated.node_rows().div_ceil(4).max(1024);
    let mut bytes = 0usize;
    let mut ranges: Vec<DirtyRange> = Vec::new();
    let previous = froe::journal::parse_record_identifier_text(provenance.revision())
        .expect("validated revision");
    diff_export_paths_until(
        repository,
        previous,
        provenance.root_path(),
        depth,
        &mut |difference| {
            let Some(range) = dirty_range_for(difference, provenance.root_path(), depth) else {
                return ControlFlow::Continue(());
            };
            // The root disappearing must report Missing, even for a large base.
            if range.path == provenance.root_path() && range.replacement == Replacement::Excise {
                ranges.push(range);
                return ControlFlow::Break(());
            }
            // Properties are adjacent. A namesake subtree replacement
            // reported after them must still supersede the node-only range.
            if !range.subtree && ranges.last().is_some_and(|last| last.path == range.path) {
                return ControlFlow::Continue(());
            }
            bytes = bytes.saturating_add(size_of::<DirtyRange>() + range.path.capacity());
            if whole_scope || ranges.len() as u64 + 1 >= limit || bytes >= 32 * 1024 * 1024 {
                ranges = vec![complete()];
                return ControlFlow::Break(());
            }
            ranges.push(range);
            ControlFlow::Continue(())
        },
    )?;
    normalize_dirty_ranges(&mut ranges);
    Ok(ranges)
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use froe::content::PropertyType;
    use froe::writer::record_writer::ChildNodesToWrite;

    #[test]
    fn dense_changes_below_a_narrow_root_switch_to_one_replacement() {
        let directory = TestDirectory::new("dense");
        let store = directory.store();
        let output = directory.export();
        let write = |title: &str| {
            revise(&store, |writer| {
                let property = writer.property("title", PropertyType::String, title);
                let leaf = writer.leaf(&[property]);
                let children = (0..1200).map(|i| (format!("n{i}"), leaf)).collect();
                let folder = writer.node(&[], &ChildNodesToWrite::Many(children));
                writer.child("folder", folder, &[])
            });
        };
        write("old");
        full_export(&store, "/", None, &output, None);
        write("new");
        let repository = Repository::open(&store).unwrap();
        let (outcome, merged) = refresh_parquet_export_with_stats(
            &repository,
            "/",
            None,
            &output,
            &ParquetExportOptions::default(),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(merged, 0);
        assert!(matches!(
            outcome,
            ParquetRefresh::Refreshed {
                ranges: 1,
                nodes: 1202,
                ..
            }
        ));
        let reference = directory.path.join("reference");
        full_export(&store, "/", None, &reference, None);
        assert_eq!(node_rows(&output), node_rows(&reference));
        assert_eq!(property_rows(&output), property_rows(&reference));
    }
}
