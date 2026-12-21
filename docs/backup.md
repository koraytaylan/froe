# Backup and restore

`froe backup SOURCE TARGET` copies the selected super-root, including the
content root, all checkpoints and their metadata. It copies inline binaries
in full. **Back up any external blob store separately.** The segment store
contains only those blobs' identifiers. Earlier source revisions and
`gc.log` history stay at the source.

`froe restore BACKUP TARGET` always publishes the selected snapshot, even
when the target already has the same content. Both commands create an
absent target and take its exclusive repository lock. The source stays
read-only. Both commands refuse a target that resolves to the source
or any directory inside it, including through symbolic links. They also
refuse paths that would create an intermediate directory inside the source.
Any target prefix ending in `..` must already resolve before froe creates
directories. Before opening the target, both commands require a complete,
resolved source journal tip, a content root and a snapshot root for each
checkpoint. Use `--allow-older-head` to accept the
reported revision after inspecting an incomplete tip or a fallback.
See [older journal heads](cli-output.md#older-journal-heads) for
the source selection and confirmation rules.

## Repeated property values

Backup, restore and compaction reuse a completed destination value when
the source record and property type match. The cache belongs to one copy
and holds identifiers and decoded sizes with an 8 MiB accounting budget.
Eviction can cause a later reference to write the value again. Each array
element still counts against the decoded property limit.

Cross-store copies always write inline binary blocks into the destination
before caching the destination record. Only within-store compaction may
retain existing bulk blocks. External blob identifiers still refer to the
external store. Node identity, generation selection, publication ordering
and recovery follow the same rules with or without a cache hit. See
[compaction and record reuse](analysis/write-compaction.md#34-deduplication-semantics--required-vs-optional).

## Repeating a backup

Repeat the same command to verify an existing backup. When the current
destination head matches, froe writes no archives or journal revisions.
There is no sidecar file to maintain. A changed snapshot still requires a
full copy. Earlier target revisions can take up space until you
[compact the target](compact.md).

The comparison runs under the destination lock before writable startup.

1. The destination journal must end at a complete, resolved revision. An
   unresolved or torn suffix, incomplete fields, or a missing line terminator
   disqualifies a match, even if the revision still resolves. A complete
   historical two-field line is accepted. The normal writer can append a
   complete revision if it can still open the store.
2. The heads must have the same garbage collection generation and stable
   node identity. A compaction that changes the generation requires a copy.
3. froe walks both trees, comparing stable identities, child names, node
   types, stored properties, external blob identifiers and every inline
   binary byte. The destination's child counts must agree with enumeration,
   and each name must resolve to the same child that enumeration returned.
   Matching record identifiers alone cannot prove that two directories
   still contain the same data.
4. For a matching tree, froe checks the destination archives reached from
   the head. This includes TAR entry checksums, indexes, generation
   metadata, segment graphs and binary reference catalogs. Read errors and
   failed checks on indexed archives stop verification. A logical
   difference or a reached archive that requires index recovery takes
   the ordinary copy path.

Verification costs a read of the snapshot and the relevant target archives.
It checks shared subtrees once, uses a heap stack to detect cycles and
compares binary data in 4 KiB chunks. When child maps share storage order,
froe checks bucket placement and stored hashes as it walks the destination.
Unusual layouts or reordered names fall back to individual lookups.
Memory for matching nodes grows with
distinct source nodes and pending child references. Archive validation
tracks distinct segments and checks one archive at a time. It does not
certify unrelated historical archives or the external blob store.

## Write safety

Backup and restore scan the entire source journal to select the head and
detect an incomplete tip. They retain just the selected entry. Library
callers can use `CopySource::open_with_journal_limit` to retain additional
entries or `CopySource::open_with_progress` to inspect the full history.

Before asking for confirmation, backup and restore record the target
directory and head, including whether either is absent. The prompt holds
no lock. If another operation changes the target directory or publishes a
different head, froe refuses the stale confirmation. Review the target
and run the command again. If only the source advances, froe still copies
the source revision shown in the prompt. `--yes` skips the prompt and
its preliminary target scan.

An unchanged backup can still verify with a full journal. Before copying
nodes, backup and restore check that the target journal has room for at
least a revision with a single-digit record number. Publication checks
the actual length again once the final record number is known.

The same lock protects verification and any subsequent copy. If absent,
`repo.lock` may be created. An interruption during comparison leaves
archives, the manifest and the journal untouched. Retry the command after
the lock is released. A mismatch enters normal writable startup, including
any necessary manifest upgrade and archive recovery. The ordinary writer
flushes segments before appending the journal revision. An interruption
after the append can leave a readable head in an archive whose index
was never written. A retry runs normal recovery under the lock, keeps
the original archive as a `.bak` file and writes a fresh copy. The next
run can then verify the backup without writing another revision.

If closing the target fails after the journal was synced, backup and
restore exit 1 and report the source revision, the committed target head
and the previous target head, if any. The copy has already committed.
Keep the target offline and run `froe check --strict TARGET`. Compare
`froe journal TARGET` with the reported revisions and inspect the copied
content and checkpoints before retrying. A restore always publishes
another revision. See [publication errors](cli-output.md#publication-errors).

The library's `froe::writer::backup::CopySource::backup_to_with_outcome`
returns `BackupOutcome::Unchanged` for a verified match and
`BackupOutcome::Copied` after a successful copy and close. Both backup
and restore return `froe::Error::CommittedButCloseFailed` if the journal
commit succeeded but closing the target failed.
