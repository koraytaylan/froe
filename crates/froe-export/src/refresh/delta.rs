//! Exporting the replacement rows a dirty range needs, at the revision
//! the refresh pinned.

use super::{
    DirtyRange, ExportProvenance, ExportSink, ExportedNode, NodeState, ParquetExportOptions,
    ParquetSink, Path, RecordIdentifier, Replacement, Repository, Write, create_export_output,
    export_node, path_depth,
};

/// The pair of files one export writes, kept together so the two
/// same-typed paths cannot be transposed.
#[derive(Clone, Copy)]
pub(crate) struct TablePaths<'paths> {
    pub(crate) nodes: &'paths Path,
    pub(crate) properties: &'paths Path,
    /// Only a replacement of the entire scope is stamped and published
    /// directly. Partial deltas remain unstamped until the merge.
    pub(crate) stamp: Option<&'paths ExportProvenance>,
}

/// Exports the ranges at the pinned revision and reports nodes written.
pub(crate) fn export_ranges(
    repository: &Repository,
    revision: RecordIdentifier,
    root_path: &str,
    ranges: &[DirtyRange],
    delta: TablePaths<'_>,
    options: &ParquetExportOptions,
    on_node: &mut dyn FnMut(u64),
) -> froe::Result<u64> {
    let nodes_file = create_export_output(repository.directory(), delta.nodes)?;
    let properties_file = create_export_output(repository.directory(), delta.properties)?;
    let nodes = std::io::BufWriter::with_capacity(1 << 20, nodes_file);
    let properties = std::io::BufWriter::with_capacity(1 << 20, properties_file);
    let mut sink = match delta.stamp {
        Some(stamp) => ParquetSink::new_with_provenance(nodes, properties, options, stamp)?,
        None => ParquetSink::new(nodes, properties, options)?,
    };
    let mut written = 0u64;
    let root_depth = path_depth(root_path);
    for range in ranges {
        let Replacement::ReExport {
            depth: replacement_depth,
        } = range.replacement
        else {
            continue;
        };
        let node = replacement_node(repository, revision, &range.path)?;
        let mut offset_sink = DepthOffsetSink {
            inner: &mut sink,
            offset: path_depth(&range.path).saturating_sub(root_depth),
            written: &mut written,
            on_node: &mut *on_node,
        };
        export_node(node, &range.path, replacement_depth, &mut offset_sink)?;
    }
    sink.finish()?;
    Ok(written)
}

/// Resolves the stored path the diff traversed at the pinned revision.
fn replacement_node<'repository>(
    repository: &'repository Repository,
    revision: RecordIdentifier,
    path: &str,
) -> froe::Result<NodeState<'repository>> {
    let super_root = repository.node(revision);
    let missing = || froe::Error::InvalidFormat {
        details: format!("replacement path {path:?} is missing at revision {revision}"),
    };
    let mut current = super_root.child_node("root")?.ok_or_else(missing)?;
    for name in path.split('/').filter(|segment| !segment.is_empty()) {
        if let Some(child) = current.child_node(name)? {
            current = child;
            continue;
        }
        // A map key containing a lone Java surrogate is stored with '?'
        // under the hash of its original UTF-16 spelling. The diff saw
        // the stored spelling while enumerating this parent.
        let mut matching = current
            .child_node_entries()?
            .into_iter()
            .filter(|(stored, _)| stored == name);
        current = matching.next().ok_or_else(missing)?.1;
        if matching.next().is_some() {
            return Err(froe::Error::InvalidFormat {
                details: format!(
                    "replacement path {path:?} has multiple entries for {name:?} at revision {revision}"
                ),
            });
        }
    }
    Ok(current)
}

/// A sink forwarding nodes into the delta sink with their `depth`
/// shifted by the range's depth below the export root — a re-exported
/// subtree starts its traversal at depth 0, but its rows must carry
/// the depth they hold in the full export.
pub(crate) struct DepthOffsetSink<'a, W: Write + Send> {
    pub(crate) inner: &'a mut ParquetSink<W>,
    pub(crate) offset: usize,
    pub(crate) written: &'a mut u64,
    pub(crate) on_node: &'a mut dyn FnMut(u64),
}

impl<W: Write + Send> ExportSink for DepthOffsetSink<'_, W> {
    fn write_node(&mut self, node: &ExportedNode<'_>) -> froe::Result<()> {
        self.inner.write_node(&ExportedNode {
            path: node.path,
            depth: node.depth + self.offset,
            properties: node.properties,
        })?;
        *self.written += 1;
        (self.on_node)(*self.written);
        Ok(())
    }

    fn write_visited(&mut self, visited: &froe::content::VisitedNode<'_, '_>) -> froe::Result<()> {
        self.inner.write_visited(&froe::content::VisitedNode {
            depth: visited.depth + self.offset,
            ..*visited
        })?;
        *self.written += 1;
        (self.on_node)(*self.written);
        Ok(())
    }

    fn finish(&mut self) -> froe::Result<()> {
        // The inner sink finishes once, after the last range.
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn a_delta_streams_earlier_properties_without_counting_a_failed_node() {
    let directory = super::TestDirectory::new("partial-node");
    let store = froe::writer::WritableRepository::open(&directory.store()).expect("store");
    let node = crate::export::node_with_invalid_last_property(&store);
    let mut sink =
        ParquetSink::new(Vec::new(), Vec::new(), &ParquetExportOptions::default()).expect("sink");
    let mut written = 0;
    let mut offset = DepthOffsetSink {
        inner: &mut sink,
        offset: 2,
        written: &mut written,
        on_node: &mut |_| panic!("incomplete node"),
    };
    let error = export_node(node, "/a/b", None, &mut offset).expect_err("invalid long");
    assert!(matches!(error, froe::Error::InvalidFormat { .. }));
    assert_eq!(sink.nodes.depths, [2]);
    assert_eq!(sink.properties.row_count(), 256);
    assert_eq!(written, 0);
    store.close().expect("close");
}
