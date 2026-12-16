//! Merging the old rows with the delta rows: old rows inside a dirty
//! range are dropped and the range's replacements written in their
//! place, keeping the result nearly document-ordered.

use super::{
    DirtyRange, ExportProvenance, ExportSink, NodeRow, ParquetExportOptions, ParquetSink, Path,
    PropertyRow, RangeIndex, RefCell, Repository, create_export_output, path_in_range,
};

/// The verdict of merging: fresh merged files, or the discovery that
/// the existing files' rows do not decode as a froe export.
#[derive(Debug)]
pub(crate) enum MergeVerdict {
    Done(u64),
    Unusable(String),
}

/// Merges the old tables with the delta tables into fresh files at the
/// merged paths, stamped with `provenance`. The old tables arrive as
/// the readers validation opened and the refresh held ever since — an
/// open handle keeps its bytes even if its pathname is replaced, so a
/// base swapped by a writer outside the lock can never be merged and
/// stamped under the new head.
///
/// Each table carries its own three files together, so the nodes and
/// properties sides cannot be interleaved by a transposed argument.
#[derive(Clone, Copy)]
pub(crate) struct TableMerge<'merge> {
    /// The table already on disk, opened by the caller and validated.
    pub(crate) previous: &'merge ::parquet::file::reader::SerializedFileReader<std::fs::File>,
    /// The delta this run wrote for the dirty ranges.
    pub(crate) delta: &'merge Path,
    /// Where the merged table is written before the atomic swap.
    pub(crate) merged: &'merge Path,
}

pub(crate) fn merge_tables(
    repository: &Repository,
    nodes: TableMerge<'_>,
    properties: TableMerge<'_>,
    ranges: &[DirtyRange],
    provenance: &ExportProvenance,
    options: &ParquetExportOptions,
) -> froe::Result<MergeVerdict> {
    use ::parquet::file::reader::SerializedFileReader;

    let open_delta = |path: &Path| -> froe::Result<SerializedFileReader<std::fs::File>> {
        SerializedFileReader::new(std::fs::File::open(path)?).map_err(parquet_read_error)
    };
    let delta_nodes_reader = open_delta(nodes.delta)?;
    let delta_properties_reader = open_delta(properties.delta)?;

    // A decode or read failure inside an old stream does not abort the
    // merge; it ends the affected stream, and the flag turns the
    // verdict into Unusable afterwards — the partial merged files are
    // then discarded and a full export replaces the unparseable base.
    let failure = RefCell::new(None::<String>);
    let previous_nodes = NodeRows::new(nodes.previous, &failure, RowSource::PreviousExport)?;
    let previous_properties =
        PropertyRows::new(properties.previous, &failure, RowSource::PreviousExport)?;
    if let Some(reason) = failure.borrow().clone() {
        return Ok(MergeVerdict::Unusable(reason));
    }

    let nodes_out = create_export_output(repository.directory(), nodes.merged)?;
    let properties_out = create_export_output(repository.directory(), properties.merged)?;
    let mut sink = ParquetSink::new_with_provenance(
        std::io::BufWriter::with_capacity(1 << 20, nodes_out),
        std::io::BufWriter::with_capacity(1 << 20, properties_out),
        options,
        provenance,
    )?;
    let index = RangeIndex::new(ranges);
    let mut written = 0;
    merge_row_streams(
        previous_nodes,
        NodeRows::new(&delta_nodes_reader, &failure, RowSource::FreshDelta)?,
        ranges,
        &index,
        |row| {
            written += 1;
            sink.append_node_row(
                &row.path,
                row.parent_path.as_deref(),
                &row.name,
                row.depth,
                row.primary_type.as_deref(),
            )
        },
    )?;
    if let Some(reason) = failure.borrow().clone() {
        return Ok(MergeVerdict::Unusable(reason));
    }
    merge_row_streams(
        previous_properties,
        PropertyRows::new(&delta_properties_reader, &failure, RowSource::FreshDelta)?,
        ranges,
        &index,
        |row| {
            written += 1;
            sink.append_property_columns(
                &row.path,
                &row.name,
                &row.property_type,
                row.multiple,
                row.position,
                row.value.as_deref(),
                row.long_value,
                row.double_value,
                row.boolean_value,
                row.binary_length,
                row.binary_reference.as_deref(),
            )
        },
    )?;
    sink.finish()?;
    if let Some(reason) = failure.into_inner() {
        return Ok(MergeVerdict::Unusable(reason));
    }
    Ok(MergeVerdict::Done(written))
}

/// The row shape the merge needs: every table's rows carry their node
/// path.
pub(crate) trait MergeRow {
    /// The row's node path.
    fn path(&self) -> &str;
}

impl MergeRow for NodeRow {
    fn path(&self) -> &str {
        &self.path
    }
}

impl MergeRow for PropertyRow {
    fn path(&self) -> &str {
        &self.path
    }
}

/// Merges one table's old and delta rows into `write`, streaming.
///
/// Old rows inside a dirty range are dropped wherever they appear —
/// the containment test, not row order, decides — and each range's
/// replacement rows (contiguous in the delta, ranges exported in path
/// order) are written where the merge walk passes the range. Rows
/// therefore stay ordered exactly as far as the old file and document
/// order agree, which keeps path-column statistics selective.
pub(crate) fn merge_row_streams<R: MergeRow>(
    old_rows: impl Iterator<Item = froe::Result<R>>,
    delta_rows: impl Iterator<Item = froe::Result<R>>,
    ranges: &[DirtyRange],
    index: &RangeIndex<'_>,
    mut write: impl FnMut(R) -> froe::Result<()>,
) -> froe::Result<()> {
    let mut old_rows = old_rows.peekable();
    let mut delta_rows = delta_rows.peekable();
    let mut peeked_old_clean = false;
    for range in ranges {
        loop {
            match old_rows.peek() {
                Some(Ok(row)) if !peeked_old_clean && index.contains(row.path()) => {
                    old_rows.next();
                    peeked_old_clean = false;
                }
                Some(Ok(row)) if row.path() < range.path.as_str() => {
                    write(old_rows.next().expect("the peeked row")?)?;
                    peeked_old_clean = false;
                }
                Some(Ok(_)) => {
                    peeked_old_clean = true;
                    break;
                }
                None => {
                    peeked_old_clean = false;
                    break;
                }
                Some(Err(_)) => return Err(take_error(&mut old_rows)),
            }
        }
        loop {
            match delta_rows.peek() {
                Some(Ok(row)) if path_in_range(row.path(), range) => {
                    write(delta_rows.next().expect("the peeked row")?)?;
                }
                Some(Ok(_)) | None => break,
                Some(Err(_)) => return Err(take_error(&mut delta_rows)),
            }
        }
    }
    for row in old_rows {
        let row = row?;
        if peeked_old_clean {
            peeked_old_clean = false;
            write(row)?;
        } else if !index.contains(row.path()) {
            write(row)?;
        }
    }
    if delta_rows.next().is_some() {
        return Err(froe::Error::InvalidFormat {
            details: "the refresh delta holds rows outside the changed ranges".to_owned(),
        });
    }
    Ok(())
}

/// Extracts the error a peek showed from a row stream.
pub(crate) fn take_error<R, I: Iterator<Item = froe::Result<R>>>(
    rows: &mut std::iter::Peekable<I>,
) -> froe::Error {
    if let Some(Err(error)) = rows.next() {
        return error;
    }
    froe::Error::InvalidFormat {
        details: "a row stream changed underneath the merge".to_owned(),
    }
}

/// Where a row stream came from, which decides whether a read error is
/// fatal or merely recorded.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowSource {
    /// The export already on disk, which may legitimately be corrupt: a
    /// read error is recorded and ends the stream.
    PreviousExport,
    /// A delta this run just wrote, where a read error is a hard failure.
    FreshDelta,
}

/// An iterator decoding nodes-table rows. A decode failure records in
/// `failure` and ends the stream. A Parquet format or corruption error
/// on the previous export's stream records in `failure` and ends the
/// stream; OS I/O errors and fresh-delta errors remain hard failures.
pub(crate) struct NodeRows<'a> {
    pub(crate) inner: Option<::parquet::record::reader::RowIter<'a>>,
    pub(crate) failure: &'a RefCell<Option<String>>,
    pub(crate) source: RowSource,
}

impl<'a> NodeRows<'a> {
    /// Decodes nodes-table rows from `reader`.
    pub(crate) fn new(
        reader: &'a ::parquet::file::reader::SerializedFileReader<std::fs::File>,
        failure: &'a RefCell<Option<String>>,
        source: RowSource,
    ) -> froe::Result<Self> {
        use ::parquet::file::reader::FileReader;
        Ok(Self {
            inner: resolve_row_iter_result(reader.get_row_iter(None), failure, source)?,
            failure,
            source,
        })
    }
}

impl Iterator for NodeRows<'_> {
    type Item = froe::Result<NodeRow>;

    fn next(&mut self) -> Option<Self::Item> {
        decode_next_row(
            self.inner.as_mut()?.next(),
            self.failure,
            self.source,
            NodeRow::decode,
        )
    }
}

/// An iterator decoding properties-table rows; behaves like
/// [`NodeRows`].
pub(crate) struct PropertyRows<'a> {
    pub(crate) inner: Option<::parquet::record::reader::RowIter<'a>>,
    pub(crate) failure: &'a RefCell<Option<String>>,
    pub(crate) source: RowSource,
}

impl<'a> PropertyRows<'a> {
    /// Decodes properties-table rows from `reader`.
    pub(crate) fn new(
        reader: &'a ::parquet::file::reader::SerializedFileReader<std::fs::File>,
        failure: &'a RefCell<Option<String>>,
        source: RowSource,
    ) -> froe::Result<Self> {
        use ::parquet::file::reader::FileReader;
        Ok(Self {
            inner: resolve_row_iter_result(reader.get_row_iter(None), failure, source)?,
            failure,
            source,
        })
    }
}

impl Iterator for PropertyRows<'_> {
    type Item = froe::Result<PropertyRow>;

    fn next(&mut self) -> Option<Self::Item> {
        decode_next_row(
            self.inner.as_mut()?.next(),
            self.failure,
            self.source,
            PropertyRow::decode,
        )
    }
}

fn is_parquet_format_error(error: &::parquet::errors::ParquetError) -> bool {
    !matches!(
        error,
        ::parquet::errors::ParquetError::External(source)
            if source
                .downcast_ref::<std::io::Error>()
                .is_some_and(|io_error| io_error.raw_os_error().is_some())
    )
}

fn resolve_row_iter_result<'a>(
    result: ::parquet::errors::Result<::parquet::record::reader::RowIter<'a>>,
    failure: &'a RefCell<Option<String>>,
    source: RowSource,
) -> froe::Result<Option<::parquet::record::reader::RowIter<'a>>> {
    match result {
        Ok(iter) => Ok(Some(iter)),
        Err(error) if source == RowSource::PreviousExport && is_parquet_format_error(&error) => {
            record_read_failure(
                failure,
                format!("the existing export's rows are not readable: {error}"),
            );
            Ok(None)
        }
        Err(error) => Err(parquet_read_error(error)),
    }
}

fn decode_next_row<R>(
    next_result: Option<::parquet::errors::Result<::parquet::record::Row>>,
    failure: &RefCell<Option<String>>,
    source: RowSource,
    decode: impl FnOnce(&::parquet::record::Row) -> Option<R>,
) -> Option<froe::Result<R>> {
    match next_result? {
        Ok(row) => {
            if let Some(decoded) = decode(&row) {
                Some(Ok(decoded))
            } else {
                record_read_failure(
                    failure,
                    "an export file's rows do not match the export schema; \
                     the files were not written by this export"
                        .to_owned(),
                );
                None
            }
        }
        Err(error) => {
            if source == RowSource::PreviousExport && is_parquet_format_error(&error) {
                record_read_failure(
                    failure,
                    format!("the existing export's rows are not readable: {error}"),
                );
                None
            } else {
                Some(Err(parquet_read_error(error)))
            }
        }
    }
}

/// Records the first read or decode failure; later failures keep the
/// first's message.
pub(crate) fn record_read_failure(failure: &RefCell<Option<String>>, message: String) {
    let mut failure = failure.borrow_mut();
    if failure.is_none() {
        *failure = Some(message);
    }
}

/// Wraps a Parquet read error as an output error.
pub(crate) fn parquet_read_error(error: ::parquet::errors::ParquetError) -> froe::Error {
    froe::Error::InputOutput(std::io::Error::other(error))
}

#[cfg(test)]
mod tests {
    use super::{ExportProvenance, MergeRow, ParquetSink, merge_row_streams};
    use crate::parquet::ParquetExportOptions;
    use crate::refresh::ranges::{DirtyRange, RangeIndex, Replacement};
    use crate::refresh::refresh_parquet_export;
    use crate::refresh::test_support::*;
    use froe::store::Repository;

    /// A merge test row: just a path.
    struct TestRow(&'static str);

    impl MergeRow for TestRow {
        fn path(&self) -> &str {
            self.0
        }
    }

    fn merged(
        old: Vec<&'static str>,
        delta: Vec<&'static str>,
        ranges: &[DirtyRange],
    ) -> Vec<&'static str> {
        let index = RangeIndex::new(ranges);
        let mut out = Vec::new();
        merge_row_streams(
            old.into_iter().map(|path| Ok(TestRow(path))),
            delta.into_iter().map(|path| Ok(TestRow(path))),
            ranges,
            &index,
            |row| {
                out.push(row.0);
                Ok(())
            },
        )
        .expect("merge");
        out
    }

    fn excise(path: &str) -> DirtyRange {
        DirtyRange {
            path: path.to_owned(),
            subtree: true,
            replacement: Replacement::Excise,
        }
    }

    #[test]
    fn the_merge_without_ranges_passes_the_old_rows_through() {
        assert_eq!(
            merged(vec!["/a", "/a/b"], Vec::new(), &[]),
            vec!["/a", "/a/b"]
        );
    }

    #[test]
    fn the_merge_excises_a_subtree() {
        assert_eq!(
            merged(
                vec!["/a", "/a/b", "/a/b/x", "/a/c"],
                Vec::new(),
                &[excise("/a/b")],
            ),
            vec!["/a", "/a/c"]
        );
    }

    #[test]
    fn the_merge_filters_dirty_rows_wherever_they_sort() {
        // Non-alphabetical storage order: the dirty subtree's rows sit
        // after a row that sorts past the range.
        assert_eq!(
            merged(
                vec!["/a/z", "/a/m/1", "/a/m/2", "/a/a"],
                Vec::new(),
                &[excise("/a/m")],
            ),
            vec!["/a/z", "/a/a"],
            "containment, not position, decides — dirty rows never leak"
        );
    }

    #[test]
    fn the_merge_injects_an_added_subtree() {
        assert_eq!(
            merged(
                vec!["/a", "/a/c"],
                vec!["/a/b", "/a/b/x"],
                &[DirtyRange {
                    path: "/a/b".to_owned(),
                    subtree: true,
                    replacement: Replacement::ReExport { depth: None },
                }],
            ),
            vec!["/a", "/a/b", "/a/b/x", "/a/c"]
        );
    }

    #[test]
    fn the_merge_replaces_a_changed_nodes_own_rows_only() {
        assert_eq!(
            merged(
                vec!["/a", "/a/b", "/a/b/c"],
                vec!["/a/b"],
                &[DirtyRange {
                    path: "/a/b".to_owned(),
                    subtree: false,
                    replacement: Replacement::ReExport { depth: Some(0) },
                }],
            ),
            vec!["/a", "/a/b", "/a/b/c"],
            "the descendant row survives the exact replacement"
        );
    }

    #[test]
    fn the_merge_handles_multiple_ranges() {
        assert_eq!(
            merged(
                vec!["/r", "/r/a", "/r/a/x", "/r/b", "/r/c"],
                vec!["/r/a", "/r/d", "/r/d/y"],
                &[
                    DirtyRange {
                        path: "/r/a".to_owned(),
                        subtree: true,
                        replacement: Replacement::ReExport { depth: Some(0) },
                    },
                    excise("/r/c"),
                    DirtyRange {
                        path: "/r/d".to_owned(),
                        subtree: true,
                        replacement: Replacement::ReExport { depth: None },
                    },
                ],
            ),
            vec!["/r", "/r/a", "/r/b", "/r/d", "/r/d/y"],
            "/r/a's subtree collapses to its new root row, /r/c is excised, /r/d injected"
        );
    }

    #[test]
    fn the_merge_refuses_leftover_delta_rows() {
        let index = RangeIndex::new(&[]);
        let result = merge_row_streams(
            Vec::new().into_iter().map(|path| Ok(TestRow(path))),
            vec!["/stray"].into_iter().map(|path| Ok(TestRow(path))),
            &[],
            &index,
            |_| Ok(()),
        );
        assert!(
            result.is_err(),
            "delta rows outside every range are an error"
        );
    }

    #[test]
    fn the_merge_propagates_stream_errors() {
        let failing: Vec<froe::Result<TestRow>> = vec![Err(froe::Error::InvalidFormat {
            details: "corrupt".to_owned(),
        })];
        let index = RangeIndex::new(&[]);
        let result = merge_row_streams(
            failing.into_iter(),
            Vec::new().into_iter(),
            &[],
            &index,
            |_| Ok(()),
        );
        assert!(result.is_err());
    }

    #[test]
    fn a_same_stamp_swap_mid_refresh_is_never_merged() {
        let directory = TestDirectory::new("swap-mid-refresh");
        populate_first(&directory.store());
        let first_revision = full_export(
            &directory.store(),
            "/content",
            None,
            &directory.export(),
            None,
        );

        // The rogue pair: a different repository's export carrying the
        // same stamp — footer equality is not content identity.
        let rogue = TestDirectory::new("swap-rogue");
        revise(&rogue.store(), |writer| {
            let evil = writer.leaf(&[]);
            let content = writer.child("evil", evil, &[]);
            writer.child("content", content, &[])
        });
        full_export(
            &rogue.store(),
            "/content",
            None,
            &rogue.export(),
            Some(first_revision),
        );

        populate_second(&directory.store());

        // Rename the rogue pair over the base from the delta-export
        // progress callback: after validation, before the merge.
        let mut swapped = false;
        let mut on_node = |_: u64| {
            if !swapped {
                swapped = true;
                for name in ["nodes.parquet", "properties.parquet"] {
                    std::fs::rename(rogue.export().join(name), directory.export().join(name))
                        .expect("swap");
                }
            }
        };
        let repository = Repository::open(&directory.store()).expect("open");
        let outcome = refresh_parquet_export(
            &repository,
            "/content",
            None,
            &directory.export(),
            &ParquetExportOptions::default(),
            &mut on_node,
        )
        .expect("refresh");
        assert!(swapped, "the swap really happened mid-refresh: {outcome:?}");

        // The merge consumed the readers validation opened — the honest
        // base — so the result is exactly a full export of the new head.
        let reference = directory.path.join("reference");
        full_export(&directory.store(), "/content", None, &reference, None);
        assert_eq!(
            node_rows(&directory.export()),
            node_rows(&reference),
            "the swapped-in rogue rows never entered the merge"
        );
        assert_eq!(
            property_rows(&directory.export()),
            property_rows(&reference)
        );
        assert!(
            node_rows(&directory.export())
                .iter()
                .all(|row| !row.path.contains("evil")),
            "no rogue row survives under the new stamp"
        );
    }

    #[test]
    fn row_iterator_open_format_errors_on_previous_export_record_unusable() {
        let failure = std::cell::RefCell::new(None::<String>);
        let previous = super::resolve_row_iter_result(
            Err(::parquet::errors::ParquetError::General(
                "corrupt schema".to_owned(),
            )),
            &failure,
            super::RowSource::PreviousExport,
        )
        .expect("previous export format error becomes unusable");
        assert!(
            previous.is_none(),
            "failed previous iterator yields no rows"
        );
        let reason = failure.into_inner().expect("failure recorded");
        assert!(
            reason.contains("not readable"),
            "unexpected failure reason: {reason}"
        );

        let delta_failure = std::cell::RefCell::new(None::<String>);
        let delta_err = super::resolve_row_iter_result(
            Err(::parquet::errors::ParquetError::General(
                "corrupt delta".to_owned(),
            )),
            &delta_failure,
            super::RowSource::FreshDelta,
        )
        .err()
        .expect("fresh delta error must remain fatal");
        assert!(matches!(delta_err, froe::Error::InputOutput(_)));

        let os_failure = std::cell::RefCell::new(None::<String>);
        let os_err = super::resolve_row_iter_result(
            Err(::parquet::errors::ParquetError::External(Box::new(
                std::io::Error::from_raw_os_error(5),
            ))),
            &os_failure,
            super::RowSource::PreviousExport,
        )
        .err()
        .expect("OS I/O error must remain fatal");
        assert!(matches!(os_err, froe::Error::InputOutput(_)));
    }

    #[test]
    fn corrupt_base_row_data_with_intact_footer_falls_back_to_not_reusable() {
        let directory = TestDirectory::new("corrupt-base-rows");
        populate_first(&directory.store());
        full_export(
            &directory.store(),
            "/content",
            None,
            &directory.export(),
            None,
        );

        // Overwrite column-chunk page bytes while leaving the leading magic
        // and trailing Thrift footer + provenance stamp intact.
        for name in ["nodes.parquet", "properties.parquet"] {
            let path = directory.export().join(name);
            let mut bytes = std::fs::read(&path).expect("read parquet");
            let footer_len = u32::from_le_bytes(
                bytes[bytes.len() - 8..bytes.len() - 4]
                    .try_into()
                    .expect("footer len"),
            ) as usize;
            let body_end = bytes.len() - 8 - footer_len;
            assert!(body_end > 32, "unexpectedly small parquet body");
            for byte in &mut bytes[4..body_end.min(64)] {
                *byte ^= 0xFF;
            }
            std::fs::write(&path, bytes).expect("write corrupt parquet");
        }

        populate_second(&directory.store());
        let outcome = refresh(&directory.store(), "/content", None, &directory.export());
        let crate::refresh::ParquetRefresh::NotReusable {
            reason,
            replaceable,
        } = outcome
        else {
            panic!("corrupt base rows must return NotReusable: {outcome:?}");
        };
        assert!(
            reason.contains("not readable"),
            "unexpected reason: {reason}"
        );
        assert!(
            replaceable,
            "stamped corrupt base must be eligible for automatic rebuild"
        );
    }

    #[test]
    fn stalled_deep_clean_rows_evaluate_containment_once_and_match_output() {
        use std::cell::Cell;
        use std::fmt::Write as _;
        use std::rc::Rc;

        struct CountingRow {
            path: String,
            path_calls: Rc<Cell<usize>>,
        }

        impl MergeRow for CountingRow {
            fn path(&self) -> &str {
                self.path_calls.set(self.path_calls.get() + 1);
                &self.path
            }
        }

        let range_count = 2_000usize;
        let ranges: Vec<DirtyRange> = (0..range_count)
            .map(|i| DirtyRange {
                path: format!("/r/{i:04}"),
                subtree: false,
                replacement: Replacement::ReExport { depth: Some(0) },
            })
            .collect();
        let index = RangeIndex::new(&ranges);

        let mut deep_suffix = String::new();
        for i in 0..250 {
            let _ = write!(deep_suffix, "/seg{i}");
        }
        let mid_clean_path = format!("/r/0500{deep_suffix}");
        let tail_clean_path = format!("/z{deep_suffix}");

        let mid_calls = Rc::new(Cell::new(0));
        let tail_calls = Rc::new(Cell::new(0));
        let old_rows = vec![
            ("/a/before".to_owned(), Rc::new(Cell::new(0))),
            ("/r/0010".to_owned(), Rc::new(Cell::new(0))),
            (mid_clean_path.clone(), Rc::clone(&mid_calls)),
            ("/r/1500".to_owned(), Rc::new(Cell::new(0))),
            (tail_clean_path.clone(), Rc::clone(&tail_calls)),
        ]
        .into_iter()
        .map(|(path, path_calls)| Ok(CountingRow { path, path_calls }));

        let delta_rows = (0..range_count).map(|i| {
            Ok(CountingRow {
                path: format!("/r/{i:04}"),
                path_calls: Rc::new(Cell::new(0)),
            })
        });

        let mut actual = Vec::new();
        merge_row_streams(old_rows, delta_rows, &ranges, &index, |row| {
            actual.push(row.path);
            Ok(())
        })
        .expect("merge");

        let mut expected = Vec::with_capacity(range_count + 3);
        expected.push("/a/before".to_owned());
        for i in 0..=500 {
            expected.push(format!("/r/{i:04}"));
        }
        expected.push(mid_clean_path);
        for i in 501..range_count {
            expected.push(format!("/r/{i:04}"));
        }
        expected.push(tail_clean_path);
        assert_eq!(actual, expected);

        // `mid_clean_path` becomes peeked at range 0000 (after `/a/before` drains and
        // `/r/0010` is dropped) and stalls across ranges 0000..=0500 (501 ranges) before
        // draining at 0501: 1 containment check + 501 `<` checks + 1 drain `<` check = 503.
        assert_eq!(mid_calls.get(), 503);
        // `tail_clean_path` becomes peeked at range 0501 (after `/r/1500` is dropped) and
        // stalls across ranges 0501..=1999 (1499 ranges), then drains in the trailing
        // `for row in old_rows` loop without another `index.contains` call:
        // 1 containment check + 1499 `<` checks = 1500.
        assert_eq!(tail_calls.get(), 1_500);
    }

    #[test]
    fn merge_tables_skips_properties_merge_after_previous_nodes_error() {
        use ::parquet::file::reader::SerializedFileReader;

        let directory = TestDirectory::new("merge-short-circuit");
        populate_first(&directory.store());
        let first_revision = full_export(
            &directory.store(),
            "/content",
            None,
            &directory.export(),
            None,
        );

        // Corrupt only `nodes.parquet` page bytes while keeping the Thrift footer intact
        // so `NodeRows::new` succeeds and the decode error triggers during `merge_row_streams`.
        let nodes_path = directory.export().join("nodes.parquet");
        let mut nodes_bytes = std::fs::read(&nodes_path).expect("read nodes.parquet");
        let footer_len = u32::from_le_bytes(
            nodes_bytes[nodes_bytes.len() - 8..nodes_bytes.len() - 4]
                .try_into()
                .expect("footer len"),
        ) as usize;
        let body_end = nodes_bytes.len() - 8 - footer_len;
        for byte in &mut nodes_bytes[4..body_end.min(64)] {
            *byte ^= 0xFF;
        }
        std::fs::write(&nodes_path, nodes_bytes).expect("write corrupt nodes.parquet");

        // Build valid delta tables containing a non-empty delta properties row outside `ranges`:
        // if `merge_tables` did not short-circuit after `previous_nodes` failed, merging
        // `previous_properties` would fail on the leftover delta row instead of returning Unusable.
        let delta_dir = directory.path.join("delta");
        full_export(&directory.store(), "/content", None, &delta_dir, None);
        let empty_delta_nodes = directory.path.join("empty-delta-nodes.parquet");
        {
            use super::ExportSink;
            let empty_nodes =
                std::fs::File::create(&empty_delta_nodes).expect("create empty delta nodes");
            let empty_props = std::fs::File::create(directory.path.join("empty-delta-props"))
                .expect("create empty delta props");
            let mut sink =
                ParquetSink::new(empty_nodes, empty_props, &ParquetExportOptions::default())
                    .expect("empty sink");
            sink.finish().expect("finish empty sink");
        }

        let prev_nodes =
            SerializedFileReader::new(std::fs::File::open(&nodes_path).expect("open prev nodes"))
                .expect("prev nodes reader");
        let prev_props = SerializedFileReader::new(
            std::fs::File::open(directory.export().join("properties.parquet"))
                .expect("open prev props"),
        )
        .expect("prev props reader");

        let repository = Repository::open(&directory.store()).expect("open repo");
        let provenance = ExportProvenance::new(first_revision, "/content", None);
        let merged_nodes = directory.path.join("merged-nodes.parquet");
        let merged_props = directory.path.join("merged-props.parquet");

        let verdict = super::merge_tables(
            &repository,
            super::TableMerge {
                previous: &prev_nodes,
                delta: &empty_delta_nodes,
                merged: &merged_nodes,
            },
            super::TableMerge {
                previous: &prev_props,
                delta: &delta_dir.join("properties.parquet"),
                merged: &merged_props,
            },
            &[],
            &provenance,
            &ParquetExportOptions::default(),
        )
        .expect("merge_tables must convert previous_nodes failure into Unusable");

        let super::MergeVerdict::Unusable(reason) = verdict else {
            panic!("expected Unusable verdict, got {verdict:?}");
        };
        assert!(
            reason.contains("not readable"),
            "unexpected failure reason: {reason}"
        );
    }
}
