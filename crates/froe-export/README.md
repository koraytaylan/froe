# froe-export

Exports Apache Jackrabbit Oak `segment-tar` ("TarMK") content trees to
flat, analysis-friendly formats, built on the [`froe`](../froe) core
library.

One depth-first traversal drives every format: `export_subtree` walks the
tree once and hands each node to an `ExportSink`, so a new output format
is a new sink, not a new traversal. Three sinks ship today:

* `JsonLinesSink` — one JSON object per node, the `froe export` default
  format.
* `ParquetSink` (behind the `parquet` feature) — two flat,
  zstd-compressed tables built for analytical SQL: `nodes` (one row per
  node: `path`, `parent_path`, `name`, `depth`, `primary_type`) and
  `properties` (one row per property value, multi-valued properties
  exploded with a `position`, typed value columns). Rows arrive in
  depth-first path order, so row-group statistics prune subtree
  predicates like `WHERE path LIKE '/content/dam/%'`. Query them with
  DuckDB, DataFusion, Polars, or anything else that reads Parquet. The
  tables carry a revision stamp in their footers, so
  `refresh_parquet_export` can replace changed ranges or export a wide,
  shallow subtree in one pass. Each file is forced to disk and swapped
  in atomically, with a directory sync on Unix. Both stamps agree after
  a completed run. By default, refresh accepts current tables after inspecting
  their schemas and stamps. When a diff finds the projection unchanged,
  the export directory caches the equivalent head for that pair of files.
  Repeating the refresh at that head skips the diff. Use `refresh_parquet_export_with_checks` with
  `verify_rows: true` to stream and decode both tables before accepting them.
* `SqliteSink` (behind the `sqlite` feature) — a single `.db` file:
  `nodes` and `properties` tables that intern every string once in a
  shared dictionary (the manual equivalent of Parquet's dictionary
  encoding, ~9× smaller than the store on binary-heavy repositories),
  a `WITHOUT ROWID` properties table clustered on
  `(node_id, name_id, position)`, and zero-cost `node_paths` /
  `properties_expanded` views presenting flat, directly queryable rows.
  Secondary indexes are opt-in via `SqliteExportOptions`.

Exporting is read-only and safe against a live repository. Binary
*content* is never embedded — binaries appear as an inline length or an
external blob reference.

The built-in sinks use `NodeState::visit_properties` to decode one
property at a time. A multi-valued property still holds its whole array.
Custom sinks can override `ExportSink::write_visited` to stream as well.
The default implementation collects all properties for `write_node`.

The CLI publishes JSON lines files and `SqliteSink` publishes databases
only after finishing and syncing a temporary in the output directory.
Publication requires hard links and refuses to replace an existing file,
even if it appeared during the export. Unix also syncs the directory.
An interruption can leave a hidden `.froe-export-*.tmp` file. Once the
export has stopped, you can safely remove its temporary and retry if the
destination is absent. JSON lines on stdout stream as
properties are read, so an error can leave the last line incomplete.

```rust
use froe::store::Repository;
use froe_export::{JsonLinesSink, export_subtree};

fn main() -> froe::Result<()> {
    let repository = Repository::open(std::path::Path::new("/path/to/segmentstore"))?;
    let mut sink = JsonLinesSink::new(std::io::stdout().lock());
    if let Some(node_count) = export_subtree(&repository, "/content", None, &mut sink)? {
        eprintln!("exported {node_count} nodes");
    }
    Ok(())
}
```
