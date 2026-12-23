# oak-segment-tar feature map

This document inventories every feature of Apache Jackrabbit Oak's
[`oak-segment-tar`](https://github.com/apache/jackrabbit-oak/tree/trunk/oak-segment-tar)
module — the TarMK storage engine used by Apache Jackrabbit Oak and Adobe
Experience Manager — and maps each feature to `froe`. It was produced by
a systematic analysis of the Java sources (the `org.apache.jackrabbit.oak.segment`
package tree) and the official storage documentation.

Every entry carries one of three statuses:

| Status | Meaning |
| --- | --- |
| **Implemented** | Available in `froe` today (crate `froe`, binary `froe`). |
| **Planned** | Fits `froe`'s scope; a natural next step. |
| **Not applicable** | JVM-, OSGi-, or cluster-specific machinery with no Rust counterpart. |

`froe` reads and writes TarMK repositories. The reading API is read-only
and safe against a live repository (no lock, no writes; like Oak it
memory-maps archives and relies on the store's never-modify-in-place file
protocol). The writing API takes the exclusive repository lock and
produces stores byte-for-byte compatible with what Oak writes (one
documented rendering residue: extreme-subnormal doubles; see
`double_to_text`), so it must run only against a *stopped* repository —
after which a normal AEM start consumes the result cleanly.

## 1. Core library

### 1.1 Node store API (`SegmentNodeStore`)

| Feature | Java | froe | Status |
| --- | --- | --- | --- |
| Root access | `SegmentNodeStore.getRoot()` | `Repository::content_root` | **Implemented** |
| Node traversal | `SegmentNodeState`, `getChildNode`, `getChildNodeEntries` | `NodeState::child_node`, `NodeState::child_node_entries` | **Implemented** |
| Properties | `SegmentPropertyState`, typed accessors | `NodeState::properties`, `NodeState::property`, typed `PropertyValue` | **Implemented** |
| `jcr:primaryType` / `jcr:mixinTypes` synthesis from templates | `Template` head fields | synthesized in `NodeState::properties` | **Implemented** |
| Checkpoint listing and reading | `checkpoints()`, `retrieve(String)` | `Repository::checkpoints`, `writer::list_checkpoints` | **Implemented** |
| Checkpoint create / release / remove | `checkpoint(long)`, `release(String)` | `writer::create_checkpoint`, `release_checkpoint`, `remove_all_checkpoints`, `remove_unreferenced_checkpoints` | **Implemented** |
| Commit (content mutation) | `merge` | `writer::commit::rewrite_node_with_child_edits` and the record writer (single-writer, hookless) | **Implemented** |
| Content edits through an administrative session: the session layer and the commit hooks | `SessionImpl`, `Workspace.copy`, `LockManager`, `VersionManager`, `JackrabbitAccessControlManager`, `UserManager`, the registries; `VersionHook`, `TypeEditor`, `NameValidator`, `AtomicCounterEditor`, `IndexUpdate`, `VersionablePathHook`, `PermissionHook`, the validators | `writer::content_edit` (`apply_edit`, `plan_edit`, `PreparedEdit`); `froe get`, `froe apply`, `froe set`, `froe remove`, `froe move`, `froe copy` | **Implemented**: a batch of JSON-lines operations — content, structure, locks, registration, explicit and automatic versioning, access control (resource- and principal-based), users and groups — is written as Oak's calls, saves and commits would write it and published with one head move; new binaries go to segments or a `FileDataStore` (`--data-store`). Locked planning pins file inputs by SHA-256 and refuses changed bytes before publication. The CLI requires a complete `--generated` log to replay a plan. The library also accepts partial overrides through `plan_edit` and `PreparedEdit::prepare`. Refused: what Oak fails, with Oak's exception or code, and the cases plan 0012 decided ([guide](content-edits.md#what-is-refused)). |
| Rebase / reset, observation | `rebase`, `reset`, `Observable` | — | **Not applicable** (offline single-writer tooling: there is no concurrent committer to rebase against or observer to notify) |
| Blob creation | `createBlob(InputStream)` | `RecordWriter::write_binary_content` / `write_external_binary_identifier` | **Implemented** |
| Blob reading (inline) | `SegmentBlob`, `SegmentStream` | `BinaryValue::Inline`, `content::value::read_binary_content` | **Implemented** |
| Blob reading (external blob store) | `BlobStore` integration | `BinaryValue::External` exposes the blob identifier; content requires the external store | **Implemented** (identifier surface); external blob store connectors **Planned** |

### 1.2 Stores

| Feature | Java | froe | Status |
| --- | --- | --- | --- |
| Read-only store over tar archives | `ReadOnlyFileStore` + `ReadOnlyRevisions` | `Repository::open` | **Implemented** |
| Read-write store lifecycle | `FileStore` | `writer::WritableRepository::open` | **Implemented** |
| Head resolution with journal rewind | `FileStoreUtil.findPersistedRecordId` | journal scan in both stores | **Implemented** |
| Manifest validation and update | `ManifestChecker` | `store::check_manifest` (read); rewrite on ordinary write open; conditional atomic v1-to-v2 upgrade during a maintenance run | **Implemented** |
| Tar generation selection (destructive on write) | `TarReader.open` / `openRO` | `tar_archive::select_newest_file_generations`; write-mode deletes stale letters | **Implemented** |
| Recovery of archives without a valid index | `TarReader` recovery (writes `.ro.bak`) | in-memory on read; write-mode backs up to `.bak` and regenerates | **Implemented** |
| Repository lock | `TarPersistence.lockRepository` (blocking `FileChannel.lock`) | `writer::RepositoryLock` (classic POSIX `fcntl` lock on Unix, fails fast) | **Implemented** |
| Durability ordering (segment fsync before journal append) | `FileStore.doFlush` | `WritableRepository::flush` | **Implemented** |
| Initial-node bootstrap for a fresh store | `FileStore.initialNode` | `WritableRepository::write_initial_node` | **Implemented** |
| Segment identifier generation | `SegmentTracker.newSegmentId` | `writer::identifier_generator` (version-4 UUID, kind nibble) | **Implemented** |
| Memory mapping | `FileStoreBuilder.withMemoryMapping` | always memory-mapped (`memmap2`) | **Implemented** |
| In-memory store for tests | `memory/MemoryStore` | the `SegmentProvider` / `SegmentSink` traits | **Implemented** |
| Pluggable persistence (Azure, AWS) | `spi/persistence` | the `SegmentProvider` / `SegmentSink` traits are the seam | **Planned** |

### 1.3 Reading, writing, and caching

| Feature | Java | froe | Status |
| --- | --- | --- | --- |
| Segment parsing (versions 12 and 13) | `Segment`, `SegmentDataV12/V13` | `segment::ParsedSegment` | **Implemented** |
| Segment building and flushing | `SegmentBufferWriter` | `writer::SegmentBufferBuilder` | **Implemented** |
| Record decoding (values, lists, maps, templates, nodes) | `CachingSegmentReader`, `MapRecord`, `ListRecord`, `Template` | `content` module | **Implemented** |
| Record serialization (all record kinds, HAMT maps, bulk block lists) | `RecordWriters`, `DefaultSegmentWriter` | `writer::RecordWriter` | **Implemented** |
| Segment-info record (`{"wid","sno","t"}`) | `SegmentBufferWriter.newSegment` | written as record 0 by `RecordWriter` | **Implemented** |
| Deduplication caches | `WriterCacheManager`, `PriorityCache` | source-record cache during compaction; content preservation by identity during commit | **Implemented** (correctness; a global write-side dedup cache is **Planned** as a size optimization) |
| Segment, string, and template caches | `SegmentCache`, `StringCache`, `TemplateCache` | bounded caches on `Repository` | **Implemented** |
| Streaming reads of large binaries | `SegmentStream` | `content::read_binary_stream`, `BinaryStream` (`Read` plus typed `read_chunk`) | **Implemented** (lazy 4 KiB block traversal with constant stream state; the opener reports a long external value by record without resolving its identifier; `read_binary_content` remains an explicitly materializing compatibility helper with the legacy identifier-bearing error) |
| Record space usage analysis | `RecordUsageAnalyser` | `froe segment` prints per-type record counts | **Implemented** (summary form) |
| Segment hex dump | `SegmentDump` | `tooling::dump_segment`, `tooling::dump_segment_bytes`, `froe segment --hex` | **Implemented** (Oak headers, hexadecimal record numbers, and Commons IO byte layout; structurally corrupt segments retain a raw dump and terminal-safe parse diagnostic, while over-size input is rejected before parsing/render allocation; the Windows CRLF path is cross-target compile-checked, but its assertions have not run on a native Windows runner) |

### 1.4 Journal and metadata files

| Feature | Java | froe | Status |
| --- | --- | --- | --- |
| Journal reading (backwards, tolerant) | `JournalReader` | `journal::read_journal` | **Implemented** with [byte and short-line limits](storage-format.md#journal-lines) |
| Journal append and rewrite | `TarRevisions.doFlush`, `Compact` rewrite | `WritableRepository::flush` and the compaction's byte-preserving journal rewrite | **Implemented** (appends and recovered journals must fit the reader's 64 MiB limit) |
| Record identifier string forms | `RecordId.fromString`/`toString10` | `journal::parse_record_identifier_text` | **Implemented** |
| `gc.log` writing | `GCJournal.persist` | successful offline compaction appends and syncs Oak's seven-field line | **Implemented** (reduced form: no Oak-style no-op suppression; a run that does not compact leaves the file untouched) |
| `gc.log` parsing | `GCJournal.read`, `readAll` | `gc_journal::{read_gc_journal, read_all_gc_journal, read_gc_journal_with_options, read_all_gc_journal_with_options}` | **Implemented** (six/seven-field layouts, Java split/numeric fallbacks, line-ending and unreadable-file behavior; streaming readers default to 64 MiB/file, 1 MiB/line, and 250,000 entries, with constructible custom limits and typed errors; default wrappers preserve Oak's I/O/decoding fallback but surface froe-only limit failures) |

## 2. Garbage collection and compaction

| Feature | Java | froe | Status |
| --- | --- | --- | --- |
| Reading generation metadata | segment headers, index entries | `ParsedSegment`, `SegmentIndexEntry` | **Implemented** |
| Tolerating mixed generations | reader-side invariants | no generation homogeneity assumed | **Implemented** |
| Stable identifiers across compaction | `SegmentNodeState.getStableId` | `NodeState::stable_identifier`, preserved through the tree copier | **Implemented** |
| Generation arithmetic (full/tail transitions) | `GCGeneration.nextFull/nextTail` | `writer::compaction` | **Implemented** |
| Offline compaction (deep copy into a fresh generation) | `Compact` + `ClassicCompactor` | `writer::compact` (`CompactionKind::Full` / `Tail`) | **Implemented** |
| Post-compaction cleanup / reclaim predicate | `Reclaimers`, `DefaultCleanupStrategy`, `FileReaper` | `WritableRepository::reclaim_old_generations` (Oak's `newOldReclaimer` with one retained generation) | **Implemented** |
| Reclamation and repository hygiene | `FileStore.cleanup`, journal/checkpoint maintenance | `plan_compaction`, `PreparedCompaction`, and `froe compact` (FULL policy with **one** retained generation — Oak's own offline value — unconditional journal retirement, and confirmed-by-default recovery-backup removal) | **Implemented** (merged into compaction: there is no separate cleanup command) |
| Orphaned version-history purge | *(none — Oak's `VersionGarbageCollector` is DocumentNodeStore-only; segment stores have no offline equivalent)* | always-on detection in every plan; removal is part of every confirmed full run (`--skip-purging-orphaned-version-histories` keeps them, `--purged-history-minimum-age-days` bounds the removal) | **Implemented** (froe extension; full compaction required, checkpoint snapshots and `nt:configuration` histories kept) |
| Parallel compaction | `ParallelCompactor` | the copy and full-tree verification of `froe compact` use up to eight threads; the public `deep_copy_*` functions, backup and restore stay sequential | **Implemented** (froe's own scheduling; same content, different record placement) |
| Online GC, estimation, checkpoint compactor, memory barrier | `GarbageCollector`, `CheckpointCompactor` | — | **Planned** (the offline deep copy produces an equivalent result) |

## 3. Tooling (oak-run segment commands)

| oak-run command | Java | froe command | Status |
| --- | --- | --- | --- |
| `check` | `tool/Check` | `froe check` | **Implemented** |
| `tarmkdiff --diff` | `tool/Diff` | `froe difference` | **Implemented** |
| `tarmkdiff --list` | `tool/Revisions` | `froe journal` | **Implemented** |
| `history` | `tool/History` | `froe history` | **Implemented** |
| `search-nodes` | `tool/SearchNodes` | `froe search-nodes` | **Implemented** |
| `compact` | `tool/Compact` | `froe compact` | **Implemented** |
| standalone cleanup | `FileStore.cleanup` plus maintenance tools | `froe compact` (merged; no separate command) | **Implemented** |
| `backup` / `restore` | `tool/Backup`, `tool/Restore` | `froe backup`, `froe restore` (plus content export via `froe export`) | **Implemented** |
| `recover-journal` | `tool/RecoverJournal` | `froe recover-journal` | **Implemented** |
| `checkpoints` | `oak-run checkpoints` | `froe checkpoint list/create/remove/remove-all/remove-unreferenced` | **Implemented** |
| `debug PATH` (store statistics) | `tool/DebugStore` | `froe summary`, `froe archives`, `froe segments` | **Implemented** (reachability analysis **Planned**) |
| `debug PATH uuid:record/path` | `tool/DebugSegments` | `froe segment`, `froe node` | **Implemented** |
| `explore` (GUI) | `oak-run` + `file/proc/Proc` | `froe tree`, `froe node` | **Implemented** (terminal form) |
| `debug PATH file.tar` | `tool/DebugTars` | `tooling::debug_archive`, `tooling::debug_archive_with_options`, `froe debug PATH file.tar…` | **Implemented** (bounded total work/result text/per-node expansion; Oak UTF-16 STRING preview and full other values; unavailable or corrupt scalar binary `{-1 bytes}`; all-kind long-value block segment attribution; stored graph set/last-row semantics and archive-local reconstruction) |
| `iotrace` | `tool/iotrace` | — | **Not applicable** (measures the Java store's IO behavior) |
| `segment-copy` (remote persistences) | `oak-segment-azure` tooling | — | **Planned** alongside remote persistence support |

### Oak indexes (oak-run `index`)

oak-run's other half. See [`index.md`](index.md) for what each subcommand
proves and the exit codes `froe index check` contracts.

| oak-run option | Java | froe command | Status |
| --- | --- | --- | --- |
| `--index-info` | `IndexPrinter`, `IndexInfoServiceImpl` | `froe index list` | **Implemented** |
| `--index-definitions` | `IndexDefinitionPrinter`, `JsonSerializer` | `froe index definitions` | **Implemented** |
| `--index-consistency-check` | `IndexConsistencyChecker` | `froe index check` | **Implemented** (Lucene level 1, plus a structural check of the index's own table of contents — `segments_N`, each `.si`, the compound file's entries — that Oak has no equivalent of. Oak's level 2 is Lucene's own `CheckIndex` reading the postings and is **not** ported: the interop suite gets that verdict from `CheckIndex` itself. The property family's check is froe's own: oak-run ignores every definition whose type is not `lucene`.) |
| `--index-dump` | `LuceneIndexDumper` | `froe index dump` | **Implemented** (**beta** in `v0.12.0`; plan 0008's review is frozen — [its evidence](plans/0008-lucene-index-transport/ARCHITECTURE.md)) |
| `--reindex` | `OutOfBandIndexer`, `IndexUpdate` | `froe index reindex` | **Implemented** for the property family — `property`, `unique`, `reference`, `counter` (**beta** in `v0.12.0`; plan 0007's review is frozen — [its evidence](plans/0007-property-index-reindex/ARCHITECTURE.md)) — and for fulltext-enabled `lucene` definitions (**beta** in `v0.12.0`; plan 0010's review is frozen — [its evidence](plans/0010-lucene-offline-reindex/ARCHITECTURE.md)), which need `--binary-text` (`oak` extracts the text as the image's Tika does). A definition nested under a content node's `oak:index` is rebuilt over its owner's subtree with owner-relative paths, as Oak's `IndexUpdate` creates its editors at the owner; one whose owner the lane checkpoint does not hold is refused. A froe extension: Oak has no offline reindex that writes the result back, and rebuilds synchronously inside the first commit after startup instead. Refused by name for a Lucene definition: a `codec` nothing registers (Oak's own `Codec.forName` failure), a definition-level `valueRegex` Java cannot compile, a hybrid or synchronous definition, `similarityTags`, `useInSimilarity`, `dynamicBoost`, `function`, `compatVersion 1`, `maxFieldLength = 0`, two rules typing one `:dv` field differently, an `nt:base` rule with a `nullCheckEnabled` property, an analyzer whose answer depends on the consumer JVM or deployment (`R-analysis-undecidable`) or a hyphenation grammar's XML the parser port refuses (`R-hyphenation-xml`) — and, at document time, a `DATE` value that does not parse. A document whose inversion throws an `IllegalArgumentException` is kept deleted, as Lucene keeps it. |
| `--index-import` | `IndexImporter`, `IndexDefinitionUpdater` | `froe index import` | **Implemented** (**beta** in `v0.12.0`; plan 0008's review is frozen — [its evidence](plans/0008-lucene-index-transport/ARCHITECTURE.md)). froe replaces oak-run's live bring-up-to-date with a precondition — the directory's checkpoint must resolve to the state the lane resumes from — because an offline tool has no editors to replay commits with. A definition is imported at its own index path, nested under a content node's `oak:index` or not, as `IndexImporter` addresses it. |

### Queries (JCR `QueryManager`)

Not an `oak-run` command: what a JCR caller gets from
`QueryManager.createQuery(statement, language).execute()`. See
[`query.md`](query.md) for the languages, options, output, exit codes, what
is assumed about the JVM, and what is refused.

| Feature | Java | froe command | Status |
| --- | --- | --- | --- |
| JCR-SQL2, SQL (JCR 1.0) and XPath queries over the store's own indexes, for an admin session | `QueryEngineImpl`, `QueryImpl`, `SQL2Parser`, `XPathToSQL2Converter`, the property family's and Lucene's `QueryIndex` implementations | `froe query` | **In progress** (plan [0013](plans/0013-oak-exact-query/SCOPE.md)). The command line, the text and JSON output, the exit codes, the caller's checks (`setLimit`, `setOffset`, typed bind values, `bindValue`'s names) and the engine are built and wired; the answers are not yet proven against the image, and a few inputs are still refused with `not-built` (exit code 4). When the plan closes: the same rows, order, columns, scores, excerpts, facets, spellcheck, suggest, `EXPLAIN`/`MEASURE` text and exceptions as Oak 1.90.0 in the pinned image, read-only; refused by name: `R-query-stack-depth`, `R-query-external-blob` (S3 or Azure) |

### The `froe` command surface

Every command accepts the global `-s`/`--silent` and
`--progress <auto|always|never>` flags and reports its long-running steps
on standard error; standard output carries only the command's data. See
[`cli-output.md`](cli-output.md) for the reporting contract and the steps
each command reports.

Read-only (safe against a live repository, under the store's
never-modify-in-place file protocol — see the mmap note in the
introduction above):

| Command | Purpose |
| --- | --- |
| `froe summary REPOSITORY` | Archives, segment counts, journal size, selected head and its timestamp, checkpoints. Warns when newer journal entries were skipped. |
| `froe journal REPOSITORY [--limit N]` | Revisions newest first, with validity annotations. |
| `froe archives REPOSITORY` | Per-archive size, segment count, index version or recovery state. |
| `froe segments REPOSITORY` | Every segment with kind, size, and generation data. |
| `froe segment REPOSITORY UUID [--hex]` | One segment's summary, or an Oak-compatible `SegmentDump` header, record table, and raw-byte dump that remains available after structural parse failure. |
| `froe debug REPOSITORY dataNNNNNa.tar…` | Current-head super-root attribution plus one graph row per active-archive segment, with default 250,000 attribution-row, 64-MiB text, 100,000,000-work-unit, 250,000-child-per-node, 16-MiB stored-name-per-node, 250,000-pending-node, 250,000-graph-row, and 1,000,000-graph-edge bounds; each archive argument performs a separate bounded traversal. |
| `froe node REPOSITORY PATH [--limit N]` | Record identifiers, typed properties and at most N children when limited. |
| `froe tree REPOSITORY [PATH] [--depth N] [--limit N]` | Depth-first tree with primary types. The limit counts the root. |
| `froe checkpoints REPOSITORY` | Checkpoint names with creation and expiry times. |
| `froe export REPOSITORY [--path P] [--depth N] [--format json-lines\|parquet\|sqlite] [--output FILE\|DIRECTORY]` | Export the subtree as JSON lines (default), Parquet tables or a SQLite database. JSON lines files and SQLite databases require hard links and appear only when complete. With an older journal head, an existing Parquet table requires `--allow-older-head` even with `--full`. Parquet refresh verifies table schemas before reuse and limits the revision diff to the exported path and depth. Progress is reported unless the export streams to a terminal's standard output. |
| `froe check REPOSITORY [--path P]… [--binaries] [--data-store DIR] [--revisions N] [--strict]` | Each path’s newest good revision. A named FileDataStore enables external content checks. Strict mode requires all requested paths at the complete journal tip. |
| `froe digest REPOSITORY [--strict] [--expect-head RECORD] [--allow-older-head] [--output FILE] [--baseline FILE] [--exclude-subtree PATH]… [--exclude-property-prefix PREFIX]…` | Strict mode requires a complete journal tip. A pinned digest requires the specified revision. Replacing an existing file from a fallback head requires explicit permission. Digest format 3 escapes `=` in property names and records the exact number of values in each array. Regenerate older baselines from the original store before maintenance. Comparison requires canonical order and shows up to 20 paths per category with exact totals. The repository's content rendered canonically — every node, property, type, arity, value and binary checksum, over the head and every checkpoint — for comparing a store before and after an operation. `--exclude-subtree` omits named content subtrees and stamps the exclusion into the output, so a digest bracketing a confirmed purge excuses the purge and nothing else. `--exclude-property-prefix` omits properties by name at every node and stamps its own header, which is how two indexes built from identical content are compared despite Oak's approximate counters, whose `:count_<uuid>` property names are drawn from a random generator. Oak has no equivalent: `oak-run check` answers whether records parse, not whether the content is the content. |
| `froe difference REPOSITORY BEFORE AFTER [--path P] [--strict]` | Changes between two revisions, specified by super-root record identifiers (the second column of `history`) or `head`. Reports the selected head on fallback. Strict mode requires a complete journal tip when a revision is `head`, before emitting changes. An unreadable indexed head or a revision without a `root` child fails the comparison. |
| `froe history REPOSITORY PATH` | A content node's record across journal revisions. Each row contains timestamp, revision (super-root record identifier), and node record identifier or `absent`. Use `--super-root` to trace internal paths such as `/checkpoints`. Reports missing head segments, invalid revisions and a torn journal tail. Malformed indexed heads fail the command. |
| `froe search-nodes REPOSITORY [--has-property N]… [--value N=V]…` | Streams matching nodes in archive order. Use `--limit 0` for every match. An unreadable data segment fails the scan. |
| `froe index list REPOSITORY [--index PATH]…` | Every index definition with its type, lane, lane checkpoint, sizes, estimates and drift verdict, plus warnings on standard error. |
| `froe index definitions REPOSITORY [--output FILE] [--index PATH]…` | The definitions in oak-run's own JSON form, byte-compatible with `oak-run index --index-definitions-file` and Oak's definition updater. `--output` refuses an existing file rather than truncating it. |
| `froe query REPOSITORY STATEMENT [--language sql2\|sql\|xpath] [--no-literals] [--limit N] [--offset N] [--bind NAME=[TYPE:]VALUE]… [--format text\|json] [--max-row-bytes N] [--data-store DIR]` | A query answered as Oak 1.90.0 answers an admin session: column names, then one line per row; an Oak exception on standard error as `<class>: <message>` (exit 3), a refusal exit 4. **In progress**: answered through the wired engine, not yet proven against the image; a few inputs are still refused `not-built`. See [`query.md`](query.md). |
| `froe index check REPOSITORY [--index PATH]…` | Each index against the state it indexes — the head for a synchronous definition, the lane's checkpoint for an asynchronous one. Exits 0 when every checked index is consistent, 3 when any is inconsistent, 4 when none is inconsistent but some index with an applicable check could not be run. |

Maintenance (mutating forms require a stopped repository and confirmation).
Confirmation is supplied by `--yes` or an affirmative answer on standard
input, including a pipe. EOF declines the requested action. See
[confirmation prompts](cli-output.md#confirmation-prompts).
Every mutating command requires same-directory hard-link and durable
directory-fsync support when `repo.lock` is absent so the lock can be published
safely; archive rewrites have the additional hard-link requirement noted below:

| Command | Purpose |
| --- | --- |
| `froe compact REPOSITORY [--tail] [--dry-run] [--yes] [--skip-*]` | The one maintenance command: offline full or tail compaction, the reclamation it makes possible, and the journal retirement, in one run. Every plan reports orphaned version histories, and every confirmed full run purges them; an index-less archive is repaired and old recovery backups are removed, each behind its own yes/no question (`--yes` answers all, `--skip-purging-orphaned-version-histories` / `--skip-repairing-archive-indexes` / `--skip-removing-recovery-backups` decline one). A full compaction that would only swap identical generations is gated off with `the head is already fully compacted` in the plan (`--always-copy` overrides). `--dry-run` previews it read-only. Archive rewrites require same-directory hard-link support. |
| `froe index dump REPOSITORY --output DIRECTORY [--index PATH]…` | Write Lucene index data to the filesystem in oak-run's layout, read-only against the store. `<output>/index-dumps` is what `froe index import --input` and oak-run's `--index-import-dir` read. `indexer-info.properties` is written only when every dumped definition is on one lane whose checkpoint resolves; otherwise the files are a backup and the reason is named. See [`index.md`](index.md) §6. **Beta** in `v0.12.0`; plan 0008's review is frozen, and [its evidence](plans/0008-lucene-index-transport/ARCHITECTURE.md) is what the label rests on. |
| `froe index import REPOSITORY --input DIRECTORY [--index PATH]… [--dry-run] [--yes]` | Install Lucene index data built out of band back into a stopped store: the mapped index directories, the bookkeeping Oak's own importer leaves, one head move under the lock. In place of oak-run's live bring-up-to-date it requires a precondition — the directory's checkpoint must resolve to the state the definition's lane resumes from — so a directory built at any other state is refused naming both. `index-definitions.json` must describe the definitions as the store holds them. No checkpoint is released and `:suggest-data` is never imported. `--dry-run` previews it read-only without the lock. See [`index.md`](index.md) §7. **Beta** in `v0.12.0`; plan 0008's review is frozen, and [its evidence](plans/0008-lucene-index-transport/ARCHITECTURE.md) is what the label rests on. |
| `froe index reindex REPOSITORY [--index PATH]… [--dry-run] [--yes] [--work-directory DIRECTORY] [--from-head] [--sort-budget-mebibytes N] [--binary-text oak\|marker\|skip] [--pre-extracted-text-directory DIRECTORY]` | Rebuild flagged property, unique, reference, counter and fulltext-enabled `lucene` indexes offline, from the state Oak's own editors would index — one head move under the lock, one journal line, the content tree untouched. `--dry-run` previews it read-only without the lock. `--from-head` is consulted only for a definition whose lane cannot be resolved; a counter and a Lucene definition are then **reset** — the hidden children removed and `reindex` raised — so Oak's own next cycle rebuilds from scratch rather than doubling what a froe rebuild would have left. `--binary-text` is required for every Lucene definition, binaries or not: `oak` reproduces Oak's extraction, `marker` and `skip` extract nothing; `--pre-extracted-text-directory` reads Oak's own store first. See [`index.md`](index.md) §5. **Beta** in `v0.12.0`; plans [0007](plans/0007-property-index-reindex/ARCHITECTURE.md)'s and [0010](plans/0010-lucene-offline-reindex/ARCHITECTURE.md)'s reviews are frozen, and their evidence is what the label rests on. |
| `froe apply REPOSITORY EDITS [--dry-run] [--yes] [--expect-head RECORD] [--user ID] [--now DATE] [--time-zone ZONE] [--no-auto-version] [--data-store DIR] [--generated FILE] [--output text\|json]`; `froe set`, `remove`, `move`, `copy` | Publish content changes in one head move on a stopped store. With `--generated`, refuse missing, unused or incompatible values before publication. Validate supplied external references before publishing. Matching external assignments keep the original property. Confirm and report external data store writes even when a batch leaves the head unchanged — see [content edits](content-edits.md). |
| `froe backup SOURCE TARGET [--allow-older-head]` | Copy the selected head and report the source revision. The target must be outside the source repository. An incomplete source tip or an older source head requires `--allow-older-head` even with `--yes`. [Verifies an unchanged backup](backup.md) without appending another revision only when the destination journal tip is complete. |
| `froe restore BACKUP TARGET [--allow-older-head]` | Create the target if absent and replace its head with the backup's head. The target must be outside the backup repository. Reports the source revision. Restoring from an incomplete tip or an [older head](cli-output.md#older-journal-heads) requires explicit permission even with `--yes`. |
| `froe recover-journal REPOSITORY` | Rebuild `journal.log` from the segments. |
| `froe checkpoint create/remove/remove-all/remove-unreferenced REPOSITORY` | Manage checkpoints in an existing store. The journal tip must be complete and resolve both before confirmation and under the lock unless you explicitly accept the selected revision with `--allow-older-head`. A missing or empty store is refused. |

## 4. Replication and cold standby

The `standby/` package (Netty-based primary/standby segment streaming,
TLS, JMX status beans) keeps a second *writing* store in sync.

| Feature | Status |
| --- | --- |
| Standby client (writes segments into a local store) | **Planned** (the writer and segment provider are the building blocks) |
| Standby server (serves segments from a primary) | **Planned** — serving segments read-only fits `froe`'s model |

## 5. Monitoring

JMX beans (`SegmentNodeStoreStats`, `FileStoreStats`, `SegmentRevisionGC`)
instrument a running Java store. **Not applicable** as JMX; the equivalent
*facts* — archive counts and sizes, segment counts, journal length,
compaction outcomes — are exposed by the `froe` library API and by
`froe summary` and `froe compact`.

## 6. Using `froe` as a Rust dependency

Reading:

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

Writing (against a stopped repository):

```rust
use froe::writer::{CompactionKind, CompactionOptions, compact};

fn main() -> froe::Result<()> {
    let options = CompactionOptions::new().with_compaction(CompactionKind::Full);
    let outcome = compact(std::path::Path::new("/path/to/segmentstore"), options)?;
    println!(
        "reclaimed {} bytes",
        outcome.archive_bytes_before - outcome.archive_bytes_after
    );
    Ok(())
}
```

The crate exposes each layer independently: `tar_archive` (archives,
indexes, graphs, binary reference catalogs), `segment` (segment parsing,
addressing, and building), `content` (records to node states), `journal`,
`gc_journal`, `store` (the read-only repository), `writer` (the write path),
`tooling` (check, diff, history, search, `tooling::segment_dump` /
`dump_segment`, archive debug), and `index` (index definitions, async lanes,
status nodes, the property family's and Lucene's index storage, and the
inventory over them).
Custom backends implement the `SegmentProvider` and `SegmentSink` traits and
reuse the whole content and writer layers unchanged. Rebuilding an index from
a program rather than from the command line goes through `writer::reindex`
and its planned and observed twins; §7 says what each type's rebuild
produces.

## 7. Indexing

What the library rebuilds, as distinct from §3's commands. oak-run's
`--reindex` drives Oak's own `IndexUpdate` through `OutOfBandIndexer`; froe
rebuilds the same storage from the same state without an Oak runtime, under
`froe compact`'s open protocol — one lock, one head move, one journal line,
and a content tree that is never rewritten.

| Feature | Java | froe | Status |
| --- | --- | --- | --- |
| Property index rebuild (`ContentMirrorStoreStrategy`) | `PropertyIndexEditor`, `ContentMirrorStoreStrategy` | `writer::index::reindex`, `plan_reindex`, `PreparedReindex` | **Implemented** (**beta** in `v0.12.0`; plan 0007's review is frozen — [its evidence](plans/0007-property-index-reindex/ARCHITECTURE.md)) |
| Unique index rebuild (`UniqueEntryStoreStrategy`) | `PropertyIndexEditor`, `UniqueEntryStoreStrategy` | the same entry point, selected by the definition's strict `unique` | **Implemented** (beta; a duplicate key is an apply-time refusal, before publication) |
| Reference index rebuild | `ReferenceEditor` | the same entry point, `:references` and `:weakreferences` | **Implemented** (beta) |
| Counter index rebuild | `NodeCounterEditor`, `SipHash` | the same entry point; a definition with no `seed` gains one | **Implemented** (beta; a counter on an unresolvable lane is **reset** rather than rebuilt — Oak's own replay would double a rebuilt one — and the interop suite's `property_reindex` scenario ends in Oak's own from-scratch rebuild) |
| Lucene index rebuild | `LuceneIndexEditor`, `FulltextDocumentMaker`, `OakAnalyzer` | the same entry point, with `ReindexOptions::with_binary_text_policy`; `index::lucene::analysis`, `index::lucene::documents` | **Implemented** as a library capability (**beta** in `v0.12.0`; plan 0010's review is frozen — [its evidence](plans/0010-lucene-offline-reindex/ARCHITECTURE.md)). Documents are made from the definition's own rules and analyzed with Oak's own chain, a segment is written with plan 0009's writer and copied into `:data`. Refused by name: a `codec` nothing registers (Oak's own `Codec.forName` failure), a definition-level `valueRegex` Java cannot compile, a hybrid or synchronous definition, a definition parked on the `async-reindex` lane, `function`, `dynamicBoost`, `useInSimilarity`, `similarityTags`, `compatVersion 1`, a `maxFieldLength` of zero, an `nt:base` rule with a `nullCheckEnabled` property, two rules typing one `:dv` field differently, a `unique` or `sync` property definition, an analyzer whose answer depends on the consumer JVM or deployment (`R-analysis-undecidable`) or a hyphenation grammar's XML the parser port refuses (`R-hyphenation-xml`) — and, at document time, a `DATE` value that does not parse. Token payloads are written as Lucene writes them, and a document whose inversion throws an `IllegalArgumentException` is kept deleted with its partial postings. **froe extracts no binary text**: the policy supplies Oak's own pre-extracted text or the extraction-error marker. |
| Lucene **segment writer** as a library capability | `IndexWriter` over the `oakCodec` composition — `Lucene41` postings, `Lucene45` doc values, `Lucene46` field infos and segment info, `Lucene42` norms, uncompressed `Lucene40` stored fields | `index::lucene::writer::LuceneIndexWriter`, `Document`, `Field` | **Implemented** (**beta** in `v0.12.0`; plan 0009's review is frozen — [its evidence](plans/0009-lucene-segment-writer/ARCHITECTURE.md)). Writes one compound segment and the commit over it, for **fulltext-enabled** definitions, which is the scope `oakCodec` covers — and with Lucene's `Lucene46` and Oak's `compressingCodec` (`SegmentCodec`), whose stored fields Lucene's own writer in the pinned image writes byte for byte; the read-only `Lucene40`–`Lucene45` codecs fail where Lucene's writer fails; analysis is the caller's, since Oak's analyzer chain is Oak's. |
| Lucene index **transport** — out to the filesystem and back into a stopped store | `LuceneIndexDumper`, `IndexImporter`, `IndexDefinitionUpdater` | `index::lucene::dump_lucene_indexes`, `writer::lucene_import`, `writer::plan_lucene_import`, `writer::PreparedLuceneImport`; `froe index dump`, `froe index import` | **Implemented** (**beta** in `v0.12.0`; plan 0008's review is frozen — [its evidence](plans/0008-lucene-index-transport/ARCHITECTURE.md)). The import replaces oak-run's live bring-up-to-date with a precondition: the directory's checkpoint root must equal the definition's lane checkpoint root by identity, so no catch-up is owed. Recorded departures: no checkpoint is released, `:suggest-data` is never imported, and `refresh` is not copied. |
| Out-of-band indexing to a new store | `OutOfBandIndexer` | — | **Not planned**; froe rebuilds in place under the repository lock |
| Async lane checkpoint as the indexed state | `AsyncIndexUpdate`, `/:async` | the lane's checkpoint, or the head under `from_head` | **Implemented** |
| Index lifecycle inside a content edit | `IndexUpdate`, `IndexDisabler`, `NodeCounterEditor`, `LuceneIndexEditor` (hybrid `:property-index`) | `writer::content_edit::index_maintenance`; `index::lucene::term_lookup` | **Implemented** for `froe apply`: definitions added, changed, removed, renamed, moved or copied — at the root or nested under any content node, with owner-relative paths — are judged as Oak's `IndexUpdate` judges them; a new definition or a pending `reindex` is rebuilt in the same commit (`async-reindex` honoured), the disabler's `supersedes` acts one commit later, a synchronous counter draws its seed, composite-mount children are left alone incrementally and dropped by a rebuild, and a hybrid definition keeps its `:property-index` with the uniqueness check reading the persisted Lucene index. A `lucene` definition without `async` is built with plan 0010's document maker, fed into the writer session Oak's `IndexWriter` runs (a segment per 16 MiB RAM-buffer flush), when new or reindexed, and otherwise updated incrementally as Oak's `IndexWriter` updates it (new segments, `.del` files, the definition's merge policy, `segments_N`); on that path froe also builds what plan 0010's offline reindex refuses but Oak's synchronous editor indexes — `sync` and `unique` property definitions and a synchronous `nodeTypeIndex` rule (Oak creates no `PropertyIndexUpdateCallback` without `nrt`/`sync`, so they only force `propertyIndex`), `compatVersion` 1 (analyzed fields named without `full:`, `:version` 1), two rules typing one ordered property differently (content that gives the `:dv` field two doc-value types leaves the deleted document Lucene's `IllegalArgumentException` leaves, with its `.del` file), `function` restrictions, `dynamicBoost`, `similarityTags`, `useInSimilarity` (Oak's `LSHAnalyzer` min-hash fields and the `simbin:` bytes), Lucene's default `Lucene46` codec (LZ4 stored-field chunks, per-field postings and doc-value files) and Oak's `compressingCodec` (Deflate stored-field chunks of 1 KiB) — a read-only 4.x codec fails as Lucene's writer fails — a `maxFieldLength` of zero, the binaries' extracted text, custom analyzers, and an old-format definition without `indexRules`, which is rewritten in the commit as Oak's `IndexDefinition.updateDefinition` rewrites it (rules synthesized by `createIndexRules`, JDK 21 hash orders) — and skips, as Oak's `IndexUpdate` does, a definition with an externally stored binary setting (`IllegalStateException`). A commit Oak's editor makes no document for and removes nothing from leaves `:data` and `:status` untouched, as Oak opens no writer for it. Binaries are extracted as Oak's `FulltextBinaryTextExtractor` extracts them (the image's Tika parsers, `maxExtractLength`, the extracted-text cache, `TextExtractionError`) and an `analyzers` node builds the default analyzer as Oak builds it. Where Oak's output depends only on thread scheduling, froe writes one interleaving a real Oak run produces: the copy-on-write copier reaching each file Lucene deletes before the commit after Lucene deleted it (no data-store record for it), and the concurrent merge thread running ahead of Oak's (a near-real-time reader's merges and their cascade, a merge found after a mid-session flush). Refused: the commits Oak itself fails, named by Oak's exception; `R-tika-undecidable` — a parse whose outcome depends on the consumer JVM (stack, heap, timeout, a PDFBox hang, static state); `R-tika-config` — a custom `tika/config.xml`; `R-analysis-undecidable` — an analyzer whose answer depends on the consumer JVM or deployment, named; `R-hyphenation-xml` — a hyphenation grammar's XML the parser port refuses, named; `R-merge-mitigated` — a `mitigated` merge policy, whose merges follow the consumer JVM's wall clock; `R-lucene-ram-flush` — a commit whose RAM-buffer flush falls on different calls under compressed and plain object references (the consumer JVM's heap), the flushes both agree on being written as Oak writes them (token payloads, a failing document Lucene keeps deleted and the earlier document an update that throws leaves live are built); a malformed Hunspell file or a factory without `affix` fails with Oak's own exception, an analyzer resource or binary in an external blob store is read through `--data-store`, and `:status/indexedNodes` is the commit's own count, as Oak's; a setting stored as an inline binary is read as its UTF-8 text, as `SegmentPropertyState` does; `R-java-stack-depth` — a `function` nested past 1000 levels, whose parse Java completes or overflows depending on the consumer JVM's stack. See [`analysis/write-index-lifecycle.md`](analysis/write-index-lifecycle.md) §6.6. |

The rebuild is bounded in memory rather than in the JVM heap: entries spill
to a work directory and merge k-way, so a rebuild's residency does not grow
with the number of indexed nodes. See
[`plans/0007-property-index-reindex/ARCHITECTURE.md`](plans/0007-property-index-reindex/ARCHITECTURE.md)
for the safety case and what each mutation is guarded by.
