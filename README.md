# froe

A fast, dependency-light Rust implementation of Apache Jackrabbit Oak's
`segment-tar` ("TarMK") storage format — the repository format used by
Apache Jackrabbit Oak and Adobe Experience Manager.

`froe` opens a segment store directly from disk, without a running Oak
instance and without the JVM's startup and garbage collection overhead:

* **Reading** is read-only and safe against a *live* repository — it never
  takes the repository lock and never writes. Traverse the content tree,
  export node data as JSON lines, Parquet, or SQLite, inspect archives and
  segments, check consistency, diff revisions, trace node history, and
  search nodes.
  Like Oak itself, the reader memory-maps archives and relies on the
  store's file protocol (existing archive bytes are never modified in
  place); a process that truncates or rewrites archives outside that
  protocol would disturb froe and a running Oak instance alike.
* **Writing** takes the exclusive repository lock and produces stores
  byte-for-byte compatible with what Oak writes, so a subsequent AEM start
  consumes the result cleanly. Compact offline, back up and restore,
  safely clean orphaned storage and stale metadata, recover a lost journal,
  and manage checkpoints — against a *stopped* repository.
  [Repeated backups](docs/backup.md) verify a matching destination without
  writing another copy. A changed snapshot still requires a full copy.

The writing path reproduces every invariant Oak depends on — locking,
durability ordering, generation arithmetic, archive and trailer layout —
verified against byte-exact specifications extracted from the Oak sources.
(One documented rendering residue: a handful of extreme-subnormal doubles
re-render during compaction to a different — equally round-tripping —
shortest form than Java's; see `double_to_text`.)

> **Maintenance is verified against a real Oak instance.** The
> interoperability suite ([`docs/interop.md`](docs/interop.md)) round-trips
> the write path through Apache Jackrabbit Oak `oak-segment-tar` 1.90.0,
> running inside Apache Sling: Oak writes the store, froe reads it, then
> froe commits content, creates and removes checkpoints, compacts (full and
> tail), cleans up orphan segments, stale archives, expired checkpoints and
> corrupt journal lines, backs up, restores, and rebuilds a deleted journal.
> After each operation Oak boots against the result, serves the same content
> tree it served before, and logs none of its own repair messages — so Oak
> consumed what froe wrote rather than reconstructing it. Each operation is
> also held to a canonical content digest taken before and after it: every
> node, property name, type, arity, value and binary checksum, across the head
> and every checkpoint, must be unchanged except where the phase declares
> otherwise. The uploaded binary is fetched back from Oak and compared byte for
> byte.
>
> Still unverified against a live instance: `store.version=1` stores (see
> [Repository format versions](#repository-format-versions)), external blob
> stores, native macOS or Windows execution, and Adobe AEM itself, which
> ships its own Oak build. Maintenance commands still require a stopped
> repository, and keeping a copy before a destructive operation on
> irreplaceable data remains ordinary prudence. The read-only commands never
> write anything.

## Why froe?

The reading and maintenance paths each solve a class of problem that is
awkward or slow to address against a running Oak/AEM instance.

**Repair a damaged store offline.** When `journal.log` is missing or
corrupt, `froe recover-journal` rebuilds it from the surviving segments.
Froe limits `journal.log` to 64 MiB. A commit or recovery that would
exceed this limit fails before publishing the new journal revision.
`froe check` locates the newest consistent revision for each requested
path. For automation, `froe check --strict` requires every requested path
at the newest complete journal entry and fails on a torn tail.
`froe difference --strict` refuses to compare a fallback head. `froe compact` reclaims orphan storage,
prunes dead journal entries, and removes stale archives left by
interrupted compactions. `froe compact`, `backup`, and `restore` round
out the offline maintenance set, and `froe checkpoint` manages
checkpoints beyond what the runtime exposes. Every mutating command
requires a *stopped* repository and a `store.version=2` store; the
read-only commands write nothing and are safe against a live instance.

**Read Oak's indexes.** `froe index list` shows every index definition a
store holds with its type, async lane, lane checkpoint, sizes, estimates and
whether the definition has drifted from the clone Oak keeps beside it.
`froe index definitions` prints them in oak-run's own JSON form, byte-
compatible with `oak-run index --index-definitions-file` and Oak's
definition updater. `froe index check` checks each index against the state it
indexes — the head for a synchronous definition, the lane's checkpoint for an
asynchronous one — and exits 0, 3 or 4 so a runbook can gate on it, a
contract oak-run's `--index-consistency-check` never had. All three are
read-only and take no lock. See the [index guide](docs/index.md).

**Query a store as Oak would answer it.** `froe query` takes a JCR-SQL2,
SQL or XPath statement and returns what Oak 1.90.0 returns to an admin
session of the pinned Sling image — rows, order, columns, scores, excerpts,
facets, spellcheck, suggest, `EXPLAIN`/`MEASURE` and exceptions — from the
store's own indexes, read-only and without a lock, proved across all five
query interop phases and the full 27-phase interop chain. See the
[query guide](docs/query.md).

**Read and fix one property without booting the instance.** `froe get`
reads one or more paths from a single snapshot and prints a typed JSON line for each.
For example, `froe get STORE /content/page /content/page/@jcr:title` reads both at the same revision.
`froe set`, `remove`, `move`, `copy` and `froe apply` (a batch of edits) change a
stopped repository in one head move, written as an administrative Oak
session would write it: properties and nodes, locks, namespace, node type
and privilege registration, versions (a changed versionable node gets a
new version), access control with its permission store, users and groups,
every synchronous index and new binaries into a file data store. What Oak
would reject is refused with Oak's failure, every generated identifier and
time is reported, and `--generated` reuses a complete log of those values.
Missing, unused or incompatible entries stop the edit before publication.
See [content edits](docs/content-edits.md).

**Reclaim what online GC leaves behind.** Oak's online garbage collector
runs opportunistically and only sweeps segments — it does not prune the
journal, remove stale archives from failed compactions, expire
checkpoints, or clean up staging files. `froe compact` is froe's one
maintenance command and does all of it in a single run: it deep-copies the
head and every retained checkpoint into a fresh garbage-collection
generation, retires `journal.log` to that one revision, runs a store-wide
FULL mark/sweep against the generation it just wrote, reclaims every segment
the new head does not reach, removes superseded archives only after
reconstructing their full segment graph as proof, drops expired checkpoints
unless `/:async` references them, and deletes only staging files it can prove
redundant.
Every plan also reports the orphaned version histories no structural sweep
can touch — reachable subtrees whose versionables were deleted years ago —
and every confirmed full run purges them, the one content mutation froe
has (`--skip-purging-orphaned-version-histories` keeps them). When a full compaction would only swap a
generation for an identical one, the plan says the store is already fully
compacted and drops the pointless copy instead of running it.
`--dry-run` previews the whole plan without writing a byte or taking the
lock.

**Move a Lucene index out without a JVM.** `froe index dump` writes a
definition's index data to the filesystem in the layout oak-run's importer
reads, straight out of the segment store — no Oak runtime, and not one byte
written inside the repository. It reads the index's own table of contents on
the way, so `froe index check` can say whether the files are a coherent
Lucene index rather than only whether their blobs resolve.

**Put an out-of-band Lucene index back.** `froe index import` installs index
data built elsewhere into a stopped store — the index directories, and the
bookkeeping Oak's own importer leaves behind — under the same lock, plan and
confirmation every mutating froe command uses. Where oak-run brings the
imported index up to date by replaying commits against a *live* repository,
froe requires that there is nothing to catch up on: the index must have been
built at the checkpoint the definition's lane resumes from, and a directory
built at any other state is refused naming both. Every copied file is read
back out of the store and compared byte for byte before the head moves.
Labelled **beta** in `v0.12.0`, the release that first ships it: the
range's frozen adversarial review is this release's own.

**Rebuild a flagged index without waiting for Oak to do it.** Oak rebuilds a
flagged property index synchronously inside the first commit after startup,
and on a large store that blocks AEM for hours. `froe index reindex` does it
offline instead — property, unique, reference, counter and fulltext-enabled
`lucene` definitions, from the state Oak's own editors would have indexed:
the head for a synchronous definition, the lane's own checkpoint for an
asynchronous one, never the head in its place. One head move under the lock,
one journal line, and a content tree that is never rewritten. The sort
spills to disk, so the memory a rebuild needs does not grow with the number
of indexed nodes.

A Lucene index is built natively: froe makes the documents from the
definition's own rules, analyzes them with Oak's own chain — the same
Unicode 6.3 tokenizer Lucene 4.7.2 baked in — and writes one compound
segment. `--binary-text` is required and says what a binary contributes:
`oak` extracts it as the image's Tika does, `marker` and `skip` extract
nothing; `--pre-extracted-text-directory` reads Oak's own extracted text
first. Everything froe cannot rebuild exactly — a
`valuePattern` regular expression, a composite mount's index data, a
definition whose codec verdict is not `oakCodec`, and each unported Lucene
feature by name — is refused rather than approximated. Labelled
**beta** in `v0.12.0` for the same reason as the transport above.

Exactly one generation is retained — the value Oak's own offline tool uses
(`SegmentGCOptions.setOffline`) — and, unlike Oak, froe rewrites *every*
archive holding identified garbage rather than only those a rewrite would
shrink by a quarter. So one run leaves nothing reclaimable behind, where the
older split of compaction and cleanup could identify hundreds of megabytes it
was unable to remove. `--archive-rewrite-policy oak-savings-gate` restores
Oak's heuristic. Journal history is retired rather than retained, and the
safety gate fails closed rather than guessing.

**Prove maintenance changed nothing.** `froe check` answers whether a store
still *parses*, which a store whose properties decoded at the wrong arity also
does. `froe digest` answers the question an operator actually has — *did this
maintenance change my content?* — by rendering the repository canonically:
every node, property name, type, arity, value and binary checksum, across the
head and every checkpoint, sorted by name and stripped of the record and
segment identifiers that compaction legitimately changes.
`--exclude-subtree` names content subtrees to leave out — and stamps the
exclusion into the digest itself — so a digest taken before a confirmed
purge compares against one taken after it with the purge and nothing else
excused. `--exclude-property-prefix` does the same for properties by name,
at every node, for content that differs by design: Oak's approximate
counters write `:count_<uuid>` properties whose names and values are both
drawn from a random generator, so two indexes built from identical content
never match until those are excused. Take one before a maintenance run and compare after:

```console
$ froe digest /path/to/segmentstore --strict --output before.digest
$ froe compact /path/to/segmentstore --yes
$ froe digest /path/to/segmentstore --strict --baseline before.digest --output after.digest
```

Both exclusion flags reject empty values. Use `--exclude-subtree /` to omit the entire head content tree explicitly.

Digest format 3 starts with a `#froe-digest` line and escapes `=` in property
names as `\u003d`. It records each array's length, so `String[0]:` is empty
and `String[1]:` holds one empty string. Baseline comparison requires format 3.
Regenerate older baselines from the original store before maintenance.

Use `--strict` to require a complete journal tip and `--expect-head RECORD`
to pin the selected revision. See the [automation example](docs/cli-output.md#older-journal-heads).

Keep `--output` separate from `--baseline`. Froe refuses aliases of the baseline, including hard links.
Comparison reads the baseline in the order froe wrote it. It reports exact
counts and up to 20 paths per category. It reads each baseline path and
compares property bytes in a fixed-size buffer. Reordered or duplicate
baseline paths fail comparison.
It exits non-zero if anything differs and names the paths. Roughly 0.3 s over
a 51,000-node store, and it also verifies every child and property is
reachable by *lookup* rather than only by enumeration — a mis-ordered map leaf
leaves nodes visible to a traversal while an application resolving the path
finds nothing.

**Query a repository in minutes, not hours.** Auditing a running Oak/AEM
repository — finding unused DAM assets, mapping references, inventorying
types — usually means a full JCR traversal that takes hours on a
moderately sized store and loads the instance while it runs. `froe export
--format parquet` writes the whole tree as two zstd-compressed Parquet
tables in minutes. A re-export into the same directory can skip subtrees
unchanged since the stamped head revision. Merging a delta
still reads and rewrites both tables. The result is analytical
SQL in DuckDB, DataFusion, or Polars — seconds per query, no Oak process
required:

```console
# Inventory by primary type, ranked — seconds on a Parquet export
$ duckdb -c "
  SELECT primary_type, count(*) AS nodes
  FROM './export/nodes.parquet'
  GROUP BY primary_type ORDER BY nodes DESC LIMIT 10;"
```

The same pattern extends to reference audits (which assets are pointed at
from nowhere), property outliers, and schema drift — all as ordinary SQL
over a snapshot you control. See the export section below for the
stamp/consistency model and the incremental-rebuild contract.

## Platform support

Rust 1.89 or newer. Linux and macOS are fully supported and CI-tested;
other Unixes build with a classic POSIX `fcntl` lock in the same lock
space Oak uses, but are not CI-verified. On Windows the reading API works;
the writing API refuses to open because segment identifiers require an
operating system entropy source, which froe currently reads only from
`/dev/urandom`.

### Repository format versions

Reading supports both segment-tar manifest versions: `store.version=1`
(Oak 1.6, AEM 6.3 and earlier) and `store.version=2` (Oak 1.8 and later,
so AEM 6.4 onwards). Maintenance is scoped to version two, and that is a
deliberate choice rather than an omission.

Every AEM line still in support has written version two for roughly eight
years, so a version-one store encountered today is almost always an
archive: a decommissioned instance, an old backup, a repository someone
needs to extract content from. That work is reading, which is supported and
carries no caveat. Spending the interoperability and maintenance-hardening
effort on version two puts it where real repositories are.

Cleanup is the one maintenance path that touches a version-one store, and
only conditionally: if a run would write version-two state, it first
upgrades the manifest. That upgrade is one-way, appears as an explicit
action in the read-only preview before anything is confirmed, and is
described in [`docs/compact.md`](docs/compact.md). The journal,
stale-archive, stale-temporary, and recovery-backup passes never upgrade.
If you need to keep a version-one store readable by the Oak that created
it, copy it before running a maintenance command.

## Quick start

```console
$ cargo build --release

# Read-only — safe against a live repository:
$ target/release/froe summary /path/to/segmentstore
$ target/release/froe tree /path/to/segmentstore /content --depth 2 --limit 100
$ target/release/froe node /path/to/segmentstore /content --limit 10
$ target/release/froe export /path/to/segmentstore --path /content --output content.jsonl
$ target/release/froe export /path/to/segmentstore --path /content --format parquet --output ./export
$ target/release/froe check /path/to/segmentstore
$ target/release/froe segment /path/to/segmentstore SEGMENT-UUID --hex
$ target/release/froe debug /path/to/segmentstore data00000a.tar

# Maintenance — stopped repository only (mutating forms ask for confirmation):
$ target/release/froe compact /path/to/segmentstore --dry-run
$ target/release/froe compact /path/to/segmentstore
$ target/release/froe backup /path/to/segmentstore /path/to/backup
$ target/release/froe recover-journal /path/to/segmentstore
```

Archive debug output follows Oak's UTF-16 STRING preview and full rendering for
other values; unavailable scalar external binaries appear as `{-1 bytes}`.
Each named archive is a separate read-only traversal, bounded by default to
250,000 retained attribution rows, 64 MiB of retained path/name/value text,
100,000,000 logical work units, 250,000 materialized children per node, and
16 MiB of stored child/template-name bytes per node, with at most 250,000
pending child visits, 250,000 graph rows, and 1,000,000 graph edges.
Crossing a bound is a typed refusal rather than partial successful output;
multiple archive arguments are not yet batched under one global work budget.

`froe compact` plans exactly once, under the exclusive repository lock: the
plan the operator confirms is byte-for-byte the plan that applies, and a
directory change during the confirmation prompt is refused rather than
silently replanned. `--dry-run` runs the same planning pass strictly
read-only, without creating or taking `repo.lock` at all. The conservative defaults preserve
every readable journal revision while pruning dangling or unreadable journal
entries, reclaiming eligible segments, removing unreferenced expired
checkpoints, and cleaning only proven stale files. See the [compaction guide](docs/compact.md) for
task selection, retention rules, resource expectations, and failure behavior.
When a planned checkpoint removal, segment-archive rewrite, or archive-index
repair needs to write version-two state, the plan also shows the one-way
`store.version=1` to `2` manifest upgrade before apply.

A confirmed run also rebuilds the index of an archive a killed Oak left
untrailered — the state that otherwise blocks every generation-dependent
task — retaining each original under a `.bak` name, and removes the
recovery backups earlier runs left behind. Each of these is a yes/no
question: `--yes` answers them all, the prompts read standard input otherwise, and
`--skip-repairing-archive-indexes` / `--skip-removing-recovery-backups`
turn them off.

Confirmation prompts accept `y` or `yes` (also `Y` or `YES`) from standard
input, including a pipe. Supply an answer to each applicable prompt, or
use `--yes`. An absent answer (EOF) declines the requested action. See the
[confirmation rules](docs/cli-output.md#confirmation-prompts).

Every mutating command takes `repo.lock`. If that file is absent, froe first
creates and fsyncs a mode-`0600` staging inode, then publishes it with an
absent-only, same-directory hard link. Consequently, all mutating commands
require same-directory hard-link and durable directory-fsync support when
`repo.lock` has not already been created; unsupported filesystems fail without
falling back to an unsafe lock-creation sequence.

Archive rewrites performed by
`froe compact` publish validated successors with absent-only, same-directory
hard links. A filesystem that does not support those links cannot perform such
a rewrite; the operation fails with the original archive still active.

### Knowing what a command is doing

Planning a compaction, compacting, checking consistency, and exporting all
run for minutes against a real repository. Every command reports what it
is doing on **standard error**, so standard output stays pure data and a
plan or an export can still be piped anywhere:

```console
$ froe search-nodes /path/to/segmentstore --has-property jcr:primaryType
froe: searching segments [█████████████░░░░░░░░░░░░]  52% 64/123 0:00 eta 0:00
```

A step that cannot count its work in advance reports what it has done so
far and how long it has been running, without a bar:

```console
$ froe compact /path/to/segmentstore --dry-run
froe: verifying the current head 29,184 nodes 0:01
```

On a terminal that is one live line, rewritten in place; into a pipe or a
CI log it becomes whole lines, at most one every two seconds. Either way
a finished step leaves a summary — `froe: verifying the current head:
300,004 nodes in 4.4s (67,817 nodes/s)`. Nothing is reported for a step
that finishes within 300 milliseconds, so a command that simply did its
job stays quiet.

* `-s`, `--silent` — report nothing. Errors, warnings, confirmation
  prompts, and every command's own output are unaffected: `--silent`
  hides what froe is doing, never what it found or what it is about to
  change. `--quiet` is a compatibility alias for the same thing.
* `--progress <auto|always|never>` — `always` reports every step from the
  moment it begins, which is what a script wanting the reports in its log
  should pass; `never` matches `--silent`.

Both flags work on every command. The full contract — which stream
carries what, what each command reports, and the guarantees the
destructive commands depend on — is in
[`docs/cli-output.md`](docs/cli-output.md).

Every command takes the segment store directory (the one containing
`journal.log` and the `data*.tar` archives). `froe export` is the fast
path for pulling content out of a repository. Its default format,
`json-lines`, streams one JSON object per node — typed property values
included — to a file or standard output. Omit `--path` or pass `--path /`
to export the whole repository. An explicit empty path is rejected. `--format parquet` writes two
zstd-compressed Parquet tables (`nodes.parquet` and `properties.parquet`)
ready for analytical SQL in DuckDB, DataFusion, or Polars; `--format sqlite`
writes a single SQLite database (interned `nodes`/`properties` tables with
`node_paths` and `properties_expanded` views on top) for querying with any
SQLite client:

```console
$ duckdb -c "
  SELECT primary_type, count(*) AS nodes,
         rank() OVER (ORDER BY count(*) DESC) AS rank
  FROM './export/nodes.parquet'
  GROUP BY primary_type ORDER BY nodes DESC LIMIT 10;"
```

Parquet buffers up to 262,144 rows or an estimated 32 MiB of column data
per table, whichever comes first. A larger individual row gets its own row
group. Decoding, compression, and the tree traversal use additional memory.

When you rerun a Parquet export, froe checks both tables' schemas and
revision stamps. A current export normally skips row decoding. Pass
`--verify-rows` to decode every row in both tables before accepting it as
current. This reads the full export under the output directory lock and
automatically rebuilds it if the rows are unreadable. Swapped tables or
unexpected columns require an explicit `--full` rebuild. If the journal tip is incomplete or resolves only by falling back, and
either table already exists, pass `--allow-older-head` to authorize a
refresh or a full rebuild. Normally froe compares the stamped revision to the head,
skips unchanged subtrees and stops at the requested depth. For a wide,
shallow tree, froe can instead rewrite the selected subtree directly.
A diff also switches to a full rewrite when its range count reaches
a quarter of the previous node count (at least 1,024 ranges) or its
estimated range storage reaches 32 MiB. With a depth limit, it first checks for changes inside
that limit so deeper edits leave the files untouched. When a comparison finds
the exported rows unchanged, froe records the equivalent head in
`.froe-parquet-equivalent-head` in the export directory. A repeat refresh
at that head skips the tree comparison after checking both table identities,
schemas and stamps. Removing the cache makes the next refresh compare again.
The Parquet footers retain the revision at which the files were written.

The summary reports nodes re-exported and, when a merge is needed, the
total rows the merge wrote across both tables. The export stores only the length of an inline
binary, so changing its bytes without changing its length requires no
refresh. `froe difference` still compares the binary contents.

Each file is written out completely,
forced to disk, and swapped in atomically, keeping the previous file's Unix
permission bits, and a lock file serializes concurrent exports into
the same directory. The two files are swapped one after the other — a
completed run always leaves their stamps agreeing, but a crash or a
query mid-swap can observe a mixed pair. The next froe run detects the
disagreement and rebuilds; a query-side sanity check (diagnostic, not
a snapshot guarantee) can demand every stamp key, present and agreeing
in both files:

```console
$ duckdb -c "
  WITH required(key) AS (
    VALUES ('froe.format'), ('froe.revision'), ('froe.root_path'), ('froe.depth_limit')
  ), stamps AS (
    SELECT 'nodes' AS file, CAST(key AS VARCHAR) AS key, CAST(value AS VARCHAR) AS value
    FROM parquet_kv_metadata('./export/nodes.parquet')
    UNION ALL
    SELECT 'properties', CAST(key AS VARCHAR), CAST(value AS VARCHAR)
    FROM parquet_kv_metadata('./export/properties.parquet')
  ), per_key AS (
    SELECT required.key,
           count(stamps.value) AS entries,
           count(DISTINCT stamps.file) AS files,
           count(DISTINCT stamps.value) AS values
    FROM required LEFT JOIN stamps ON stamps.key = required.key
    GROUP BY required.key
  )
  SELECT bool_and(entries = 2 AND files = 2 AND values = 1) AS consistent_pair FROM per_key;"
```

A base whose stamped revision no longer resolves (the store was
compacted since, or the export belongs to a different repository —
the two are indistinguishable) is rebuilt only with an explicit
`--full`; files froe did not write, or an export of a different root
path or depth, are likewise never replaced uninvited. The `json-lines`
and `sqlite` formats never overwrite an existing file. Both publish a
completed file using a same-directory hard link. An interruption can
leave a hidden `.froe-export-*.tmp` file. If the requested path is still
absent, retry using that path. The built-in exporters decode one property
at a time, including all elements of an array. JSON lines sent to stdout
stream directly. If the command fails, the final line may be incomplete.
Use `--output` when the destination must contain only a complete export.

`froe --help` lists every command.

As a library:

```rust
use froe::store::Repository;

fn main() -> froe::Result<()> {
    let repository = Repository::open(std::path::Path::new("/path/to/segmentstore"))?;
    if let Some(node) = repository.node_at_path("/content")? {
        for property in node.properties()? {
            println!("{} = {:?}", property.name, property.values);
        }
    }
    Ok(())
}
```

## Workspace layout

| Crate | Purpose |
| --- | --- |
| [`crates/froe`](crates/froe) | The core library: tar archive parsing, segment and record decoding, journal handling, and the node traversal API. Published to crates.io as `froe`. |
| [`crates/froe-export`](crates/froe-export) | Content tree export: one traversal, pluggable format sinks — JSON lines, Parquet behind the `parquet` feature, SQLite behind the `sqlite` feature. |
| [`crates/froe-cli`](crates/froe-cli) | The `froe` command-line interface built on the core library. |

## Documentation

* [`docs/oak-segment-tar-feature-map.md`](docs/oak-segment-tar-feature-map.md)
  — the complete feature inventory of `oak-segment-tar` and how each feature
  maps to `froe` (implemented, planned, or intentionally out of scope).
* [`docs/storage-format.md`](docs/storage-format.md)
  — the on-disk format as implemented by this workspace: tar archive layout,
  segment headers, and every record encoding.
* [`docs/compact.md`](docs/compact.md)
  — the safety model, default and opt-in tasks, retention rules, and examples
  for offline repository maintenance.
* [`docs/cli-output.md`](docs/cli-output.md)
  — which stream carries what, how progress is reported and silenced, and
  what each command says while it works.
* [`docs/index.md`](docs/index.md)
  — what an Oak index is in `froe`'s terms, the read-only index commands,
  and what `froe index check` proves, does not prove, and exits with.
* [`docs/query.md`](docs/query.md)
  — `froe query`: languages, options, the text and JSON output, exit codes,
  what is assumed about Oak's JVM, deviations and refusals, and what is not
  built yet.
* [`docs/content-edits.md`](docs/content-edits.md)
  — reading by path with `froe get`, the edit commands and their batch
  format, what happens to indexes, and what is refused.

## Relationship to Apache Jackrabbit Oak

`froe` is an independent implementation of the storage format defined and
maintained by the [Apache Jackrabbit Oak](https://jackrabbit.apache.org/oak/)
project in its
[`oak-segment-tar`](https://github.com/apache/jackrabbit-oak/tree/trunk/oak-segment-tar)
module. It is not a byte-for-byte translation of the Java code: the format
semantics are preserved exactly, while the implementation follows Rust idioms.
Apache Jackrabbit Oak is a trademark of the Apache Software Foundation.

## License

Licensed under the [Apache License, Version 2.0](LICENSE).
