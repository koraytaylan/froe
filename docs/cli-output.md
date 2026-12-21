# Command-line output and progress reporting

`froe` commands run for minutes against a real repository. This document
is the contract for what they say while they do it: which stream carries
what, when a report appears, what silence hides, and what a contributor
adding a new reported step owes.

The implementation is `froe::progress` (the observation API) and
`crates/froe-cli/src/progress.rs` (the renderer).

## The streams are not interchangeable

* **Standard output is data.** A compaction plan, a JSON lines export, a
  node listing, a segment dump, a consistency report. Nothing else ever
  goes there. Piping any command into a consumer gives exactly what it
  gave before progress reporting existed, byte for byte.
* **Standard error is everything else**: progress, status, warnings,
  errors, and confirmation prompts.

`reporting_never_reaches_the_standard_output_of_a_compaction_plan` pins this
by running the same plan under `--progress always`, under the default,
and under `--silent`, and requiring the three standard outputs to be
byte-identical.

## Confirmation prompts

Repository mutations that require confirmation write their questions to
standard error and read one line per question from standard input, including
redirected input and pipes. After trimming whitespace, `y`, `Y`, `yes` and
`YES` authorize the requested action. Every other answer declines it. EOF or
an unreadable input stream also declines the action, and an absent final
confirmation cancels the pending mutation. `--yes` answers all applicable
prompts without reading standard input.

Compaction may ask separate questions before its final plan confirmation.
An archive-index repair authorized by an earlier answer can already be
durable when the final plan is declined. See the
[compaction guide](compact.md#repairing-index-less-archives).
When `apply STORE -` reads its batch from standard input, it reads through
EOF, so use `--yes` to authorize the changes.

## Three styles, chosen once at startup

| Style | When | What it looks like |
| --- | --- | --- |
| Animated | standard error is a terminal | one live line rewritten in place: `froe: searching segments [█████████████░░░░░░░░░░░░]  52% 64/123 0:00 eta 0:00` |
| Plain | standard error is a pipe, a file, or a CI log | the same information as whole lines, at most one every two seconds |
| Silent | `--silent` or `--progress never` | nothing |

Reporting can never change what a command does. Standard error is a pipe
often enough — `froe compact --yes 2>&1 | less`, quit early — and `main`
restores SIGPIPE to its terminating disposition so that piping *data*
into `head` ends quietly. Those two facts together once let a progress
line kill a destructive run between its mutations. The reporter's
writes therefore suppress that signal: a closed
stream yields `EPIPE` and the reporter falls silent for the rest of the
run, rather than felling the process.

Two mechanisms, because the signal is not directed the same way on every
Unix. **Linux** raises it on the thread that wrote, so blocking it there
suffices. **Darwin** raises it on the *process* — XNU's `sys_generic.c`
write path calls `psignal(vfs_context_proc(ctx), SIGPIPE)` — and hands it
to any thread that does not have it masked; froe always has one, because
the ticker inherits an empty mask. A per-thread mask is therefore
structurally insufficient there, so on Darwin standard error's
`F_SETNOSIGPIPE` flag is set for the duration of the write instead — the
flag that same XNU path tests before raising anything. Both are restored
afterwards, including on unwind, so the conventional
terminate-on-closed-*standard-output* behaviour the CLI deliberately
keeps is untouched.

### Completed operations and closed pipes

After checkpoint changes, backup, restore, journal recovery, edits,
compaction, index import or reindexing, froe preserves the operation's
exit status if the result cannot be written. It attempts one warning on
standard error, including the revision or checkpoint details, even with
`--silent`. Check the repository before retrying. A missing receipt does
not imply rollback. An incomplete cleanup still exits unsuccessfully.

Only final result writes get this treatment on standard output. Read-only
streams and plans shown before confirmation retain normal pipe behaviour.

Reporting is deliberately conservative about the terminal:

* **No ANSI escape sequences at all.** The cursor moves with a carriage
  return and the line is cleared with spaces. There is no colour. A
  progress line can therefore never carry an escape sequence to a
  terminal, whatever a repository contains — the same property the
  diagnostic commands already had, extended to the reporter.
* **Repository-controlled text is sanitized** through
  `output::sanitize_terminal_text` before it is rendered, and every line
  is truncated to the terminal width, so a hostile archive name cannot
  wrap the line or defeat the erase.
* **The bar falls back to ASCII** (`[####----]`) where the locale does
  not declare UTF-8, rather than emitting block characters a terminal
  might render as mojibake. On Windows, Rust writes to a console through
  `WriteConsoleW`, so the code page cannot mangle them and the block
  characters are used.
* The terminal width comes from `COLUMNS`, then from `TIOCGWINSZ` on
  Unix, then from an assumed 80 columns.

## Publication errors

Content edits, `froe index reindex`, `froe index import`, checkpoint changes,
backup and restore can exit 1 even when the new revision is on disk.
Check the diagnostic on standard error before retrying, including when
using `--silent` or JSON output.

* **Publication uncertain** means closing the store failed. The diagnostic
  names the previous head and the candidate. Either may be visible.
* **Committed head … but closing the store failed** means the journal
  already records the checkpoint change, backup or restore. The archive
  may still need recovery. For checkpoint changes, compare the reported
  name or removal count with `froe checkpoints STORE`. Repeating creation
  can create a second checkpoint.
* **Committed head … but verification failed** means the writer committed
  the reported revision and the subsequent reopen or verification failed.
  The writer did not roll back the change.

Keep the store offline. Run `froe check --strict STORE` and compare the
newest entry in `froe journal STORE` with the reported revisions. Inspect
the affected content or index before any further write. If the check
fails or the head is unexpected, investigate before proceeding. Replaying
a committed operation can duplicate its effects.

Library callers can match `froe::Error::PublicationUncertain`,
`froe::Error::CommittedButCloseFailed` and
`froe::Error::CommittedButVerificationFailed`. All three retain the
underlying failure. Content edits wrap publication errors in `EditError::Store`.

## Older journal heads

The reader scans `journal.log` newest first for a valid revision whose
head segment exists. If a newer entry has an invalid revision or a missing
segment, commands such as `summary`, `query`, `digest`, `export`, `backup` and
`restore` warn on standard error even under `--silent`. The warning names the
selected revision and counts skipped entries. Lines without a space produce
no journal entry. A nonempty line of that kind after the newest entry
triggers a separate torn-journal warning and requires the same explicit
permission for copying or replacing an export. Blank lines and CRLF separators are harmless.
The timestamp in `summary` belongs to the selected entry.
Opening a head only establishes that its segment exists. Use `froe check`
to check the tree.

`backup` and `restore` open the source once, before asking for confirmation.
The prompt and completion line name the source revision. The copy uses that
same snapshot even if the source journal advances while you decide.
Both commands require a complete, resolved source journal tip before
opening or creating the target. A resolvable line with incomplete fields
or a missing line terminator also requires `--allow-older-head`. A terminated
historical two-field line is accepted. This is independent of the usual confirmation.
For example, after verifying the older revision, a scripted restore can run
`froe restore BACKUP TARGET --allow-older-head --yes`.

For maintenance verification, use `digest --strict` for both the baseline
and the comparison. A skipped newer entry, unparsed journal tail, or
incomplete newest journal line then fails the command before it writes
digest bytes or compares content. A complete line ends with LF, CRLF or
CR and has the fields `RECORD root TIMESTAMP` (a signed 64-bit decimal
timestamp), or the historical `RECORD root` form. An unterminated line
can contain a truncated timestamp even when its fields parse, so strict
diagnostics refuse it. Ordinary reads continue to tolerate these lines.
If automation records the intended revision for each step, add
`--expect-head RECORD` to require that exact record in the snapshot being
digested. Compaction can change record identifiers, so use the revision
expected at each step.

```sh
froe digest STORE --strict --expect-head "$before_head" --output before.digest
# Run maintenance and obtain its expected new head.
froe digest STORE --strict --expect-head "$after_head" --baseline before.digest --output after.digest
```

For digest and Parquet output, the same replacement rules apply to a
fallback head and to a resolvable tip with incomplete fields or no line
terminator. Both commands warn even under `--silent`.

If a digest detects lookup failures or dangling async checkpoint references,
it exits 1 and preserves any existing output, even with `--allow-older-head`.
Use a fresh `--output` path on a filesystem supporting hard links to save
the diagnostic digest. A difference from the baseline alone still permits
replacement when the journal policy allows it.

A digest can still match a baseline and exit zero.
A fresh output file can be
created from this revision on a filesystem supporting hard links.
Replacing an existing output from a fallback requires `--allow-older-head`,
even when `--expect-head` matches the selected record. Verify the revision
named in the warning before authorizing replacement. Choose an output
separate from the baseline.

An export from an older head may create fresh Parquet tables. If either
`nodes.parquet` or `properties.parquet` already exists, both refresh and
`--full` require `--allow-older-head`. The export checks the table names
under its output directory lock. JSON lines and SQLite retain their usual
create-only file behavior.

The library's Parquet refresh functions refuse fallback heads by default.
After inspecting the pinned head, a caller can use
`refresh_parquet_export_with_policy` with `SourceHeadPolicy::AllowOlder`.

Checkpoint creation and removal require a complete, resolved journal tip by default,
even under `--yes`. Inspect the journal first. To accept a verified
revision, run for example `froe checkpoint create STORE --allow-older-head`.
Every interactive checkpoint command displays the selected revision.
Bulk removal also shows how many checkpoints it will remove. The command
rechecks the revision under the writer lock before any manifest upgrade
or archive recovery. A new checkpoint created while the prompt is open
changes the revision and aborts the operation. Without `--allow-older-head`,
a newly torn journal also aborts it even if the selected revision is unchanged.
For unattended operation add `--yes`. Checkpoint listing stays read-only.

Content edits, reindexing and index imports require a complete, resolved journal
tip for both preview and apply. Inspect the journal and resolve missing
archives or incomplete writes before retrying. Journal repair and the
journal cleanup plan in `compact` retain their own recovery procedures.

Checkpoint changes finish closing the archive before printing success.
A closed output pipe can still end the process on Unix after publication.
Inspect `froe checkpoints STORE` before retrying an interrupted command.

The library's `backup` and `restore` functions and their progress variants
require a complete, resolved source tip. To accept a different tip, open
`froe::writer::backup::CopySource`, inspect the repository's
`head_journal_entry()` and `has_complete_journal_tip()`, and pass
`SourceHeadPolicy::AllowOlder` to the corresponding copy method.
`skipped_journal_entries()` counts parsed entries only. Check
`has_unparsed_journal_tail()` for a trailing fragment without a space.
As with other journal reads, a revision followed by a space is an entry
even when its timestamp is missing.

## Numbers

Counts carry thousands separators on both streams: `18,796,598 nodes`.

Byte counts are scaled to binary (IEC) units with one decimal place, truncated
toward zero so a figure never claims more than is there: `612.4 MiB`,
`54.7 GiB`. Counts below one kibibyte keep their exact value and the plain
noun — `512 bytes` — because at that size the exact number is both shorter and
more useful. Binary units, not decimal: the format is binary throughout, a
segment caps at 262144 bytes and an archive rotates at 256 MiB, and an operator
comparing froe's figure against `du` needs the ambiguity of "GB" gone. The
implementation is `froe::format_byte_size`, shared by the library warnings and
the CLI so one rule serves both.

The count grouping is `froe::format_count`, one implementation for the
library's step conclusions and the reporter's own lines, so the two can never
group differently.

## Step conclusions

A step that established a fact worth more than its own count reports it as a
*conclusion*: one short clause the reporter appends to the completion line
after a semicolon. `predicting the shared binary content` concludes with how
many pre-existing bulk segments the copy will share in place and their size;
`tracing segments reachable from the head` concludes with the head's
composition (node data versus shared binary blocks); `predicting the
reclamation` concludes with what the sweep removes and rewrites; and
`checking references into purged histories` concludes with how many purge
candidates it demoted, when it demoted any. A concluded
step always leaves its completion line, even when it finished inside the
announcement delay — the conclusion is a result, not a heartbeat — and
`--silent` hides it like every other progress line, because the same facts
reach standard output through the plan.

Conclusions ride `ProgressObserver::step_concluded`, reported at most once
per step before the step ends. Like every observation they are strictly
additive: an operation runs identically whether or not anything renders them.

Four renderings deliberately stay unscaled, because their exact integer is the
thing being reported rather than a size an operator is comparing:

* `froe summary`'s `archive bytes` and `froe segment`'s `size` print the scaled
  figure *and* the exact count, one labelled value per line;
* `froe archives` and `froe segments` print tabular rows whose fields are split
  on whitespace by downstream consumers, so no field may gain a token;
* `froe segment --debug`'s `Debug file {path}({length})` header reproduces
  Oak's `oak-run debug` output byte-for-byte;
* the `{-1 bytes}` / `{N bytes}` binary-size rendering in archive debug output
  reproduces Oak's `AbstractPropertyState.getBinarySize`, and the
  segment-size-limit diagnostic names an exact format boundary.

## Nothing is reported for work that finishes promptly

A step that completes within 300 milliseconds reports nothing at all —
not its start, not its completion. A command that simply did its job
stays quiet, scripted standard error keeps whatever it had, and only a
command that makes the operator wait explains itself.

The deferral measures the **operation**, not one step. A command that
opens a step per item — `check` opens one per revision — would otherwise
restart the delay on each and stay silent however long the whole run
took. After that delay, both terminal and plain output limit the rate
of updates across steps. On a terminal, `check` shows the current revision
and its node count on the live line. The final report summarizes the
search without leaving a completion line for every revision.

`--progress always` sets that delay to zero. Scripts wanting the reports
in a log, and tests asserting them, pass it.

An export streaming to a terminal's *standard output* shares the screen
with its own data, so it reports nothing; a redirected export keeps its
progress.

## What `--silent` hides, and what it never hides

`-s` / `--silent` suppresses progress reports and informational status
lines. `--quiet` is a hidden compatibility alias — `froe export --quiet`
predates uniform reporting — and means exactly the same thing.

It never suppresses:

* **errors** — `silence_never_hides_an_error`;
* **warnings** — a maintenance warning is a fact about the repository, not a
  progress report;
* **confirmation prompts** — a silenced destructive run still prints
  its plan and still asks, in full:
  `silence_never_hides_the_destructive_confirmation_prompt`;
* **any command's own output** on standard output.

`--silent` hides what froe is doing. It never hides what froe found or
what froe is about to change.

## What each command reports

Every command reports the archive scan behind it (`opening archives`),
because that is the first thing that takes time on a large store — except
`froe query`, which reports nothing (below). Beyond that:

| Command | Steps |
| --- | --- |
| `compact` (the one locked plan; `--dry-run` runs the same pass read-only) | `verifying the current head` (nodes — the content tree, pruned at version storage, walked first so every live identifier is seen under live content before anything else is certified), `scanning version storage` (nodes, when the store has one — covering exactly what the pruning left out), `verifying the checkpoints` (nodes — the super-root and every checkpoint snapshot, cheap because the memo already holds what they share with the head), `analyzing journal revisions` (journal lines), `checking references into purged histories` (nodes, only when a purge is selected and has candidates), `scanning for stale archives` (archives), `tracing segments reachable from the head` (segments), `planning residue retirement` (archives, only when an interrupted earlier run left output ahead of the head); then, with a copy selected, `predicting the shared binary content` (nodes) and `predicting the reclamation` (archives) — the pass that lets the plan name the archives the run will remove or rewrite — or, when no copy is selected (no compaction requested, or the convergence gate dropped it), `tracing segments reachable from history` (segments), `planning segment reclamation` (segments), `pricing the journal-history protection` (segments), and `validating the prospective plan` (segments); then `scanning for stale temporary files` (files) |
| `compact` (apply) | `checking archive indexes for repair` (archives, only when an index repair is authorized, and before the plan exists; it counts every archive number examined, of which only the damaged ones are rebuilt), `opening archives`; a run without a copy applies its standalone sweep first — `replanning segment reclamation` and `sweeping archives` — then `removing stale archives` (files) and `retiring interrupted-compaction residue` (archives, only when there is any; the residue sweep reuses those same two step names, so a copy run with residue shows them too); with a copy: `certifying source archives` (archives), `copying nodes into a fresh generation` (nodes), `verifying the compacted copy` (nodes — the full walk of the fresh copy through the open session, before the head is published or anything is unlinked, which is the one moment a defect costs nothing), `reclaiming old generations` (archives); the journal rewrite (byte-level checks — after a copy it adds no walk of its own, while a run without one reopens and re-verifies the head as part of the rewrite), then a final reopen / head verification / journal analysis for the closing proof, and only then `removing stale temporary files` and `removing old recovery backups` (files), which are deliberately the last mutation of all |
| `backup` | For an existing destination with a nonempty journal, `opening archives` (archives), then for matching candidates `verifying backup` (nodes) and `certifying backup archives` (reachable archives). A verified match reports `backup verified, already current` and writes no revision. Otherwise the copy uses the steps listed for restore. See [backup verification](backup.md). |
| `restore` | `opening archives for writing` for the target (archives), `copying nodes` (nodes) |
| `checkpoint create\|remove\|remove-all\|remove-unreferenced` | `opening archives for writing` (archives) |
| `recover-journal` | `scanning segments for super-roots` (segments), `probing candidates for consistency` (revisions) |
| `check` | one step per revision — `checking revision N of M` — counting the nodes that revision's walk resolves |
| `search-nodes` | `searching segments` (segments) |
| `history` | `tracing revisions` (revisions) |
| `difference` | `comparing revisions` (nodes) |
| `export` | `exporting nodes` / `refreshing export` (nodes); the command then reports its own outcome, naming the destination |
| `digest` | the archive scan only; the rendering itself is a single streaming walk, fast enough on real stores (~0.3 s over 51,000 nodes and 124 MB of binary content) that a counter would finish before it drew |
| `index list`, `index definitions` | `inventorying indexes` (nodes — one per definition node read) |
| `index check` | `inventorying indexes` (nodes), then `checking indexes` (nodes — the definitions checked) |
| `index dump` | `dumping index files` (files — every index file streamed out of `:data` and `:suggest-data`) |
| `index import` (plan; `--dry-run` runs the same pass read-only) | no step of its own: the plan reads the input directory's metadata files and the store's definitions, and finishes before a bar would draw |
| `index import` (apply) | `copying index files` (files — every file streamed into `:data`), then `verifying the imported index` (files — every one of them read back out and compared byte for byte before the head moves) |
| `index reindex` (plan; `--dry-run` runs the same pass read-only) | `inventorying indexes` (nodes), then per definition `collecting index entries` (nodes — the counting walk, so the plan can name a number) and `sorting index entries` (entries, only when the walk spilled). A `lucene` definition opens `making index documents` (nodes) for its own counting walk instead |
| `index reindex` (apply) | per definition `collecting index entries` and `sorting index entries` again — the collecting walk this time — then `writing index records` (nodes) and, once over every rebuilt definition, `verifying the rebuilt indexes` (nodes). A confirmed run therefore walks the content twice per definition and no more: once to count, once to collect. The tail adds no walk of its own; it checks the entries it was given against the content they name |
| `index reindex` (apply, a `lucene` definition) | `making index documents` (nodes — one document per included node with a rule), `writing index segments` (index documents — the writer's own merge of what it spilled) and `copying index files` (files — the segment's own file set into `:data`), then the shared `verifying the rebuilt indexes`. The same two-walk rule holds: one counting walk in the plan, one making walk in the apply |
| `query` | No progress, even for the archive scan. Standard output carries the column names and the rows. Standard error carries any [older head warning](#older-journal-heads) and any exception as `<class>: <message>` after the rows (exit code 3), refusal as `<rule>: <message>` (exit code 4), or froe's own failure (exit code 1). The exception text keeps its line breaks and tabs, as the caller's `toString()` has them, and escapes every other control and bidirectional formatting character as `\uXXXX`. See [`query.md`](query.md) |
| `summary`, `journal`, `archives`, `segments`, `segment`, `node`, `tree`, `checkpoints`, `debug` | the archive scan only — these do no other work worth waiting for |

`get`, `node`, `tree`, `query`, `checkpoints`, `checkpoint list`, and JSON
lines export to standard output scan the journal backwards in blocks and
stop at the first resolvable revision. They still warn about skipped newer
entries and an unparsed tail. The 64 MiB size limit applies to the whole
journal. Only scanned lines count toward the short-line limit for these reads.

`summary`, `journal --limit N`, file exports and maintenance still scan
the full journal. The journal command retains only the requested entries.
A line spanning blocks can need scratch space up to the journal size limit.

`history` streams results newest first. If a later read fails, output
already printed is partial. It reports invalid identifiers, missing head
segments and an unparsed journal tail on standard error. The `head` argument
to `difference` warns on the same issues at the tip and names the selected
revision. With `difference --strict`, a fallback or incomplete tip exits 1
before printing any changes. Two explicit revisions do not consult the journal.
If the indexed head is malformed, both commands report the read error.
`search-nodes --limit 0` streams every match in archive order. Search reuses
its workers across windows and buffers at most one window of segment results.
It reports skipped unreadable records when it can enumerate the
segment. If a data segment itself cannot be read, the search exits with an
error. Any matches printed before the error are partial results.

The `overall` line of `check` names a revision only when every requested
head and checkpoint path verified at that revision. If different paths
verified at different revisions, the command reports that it could not
verify a single common revision. It stops checking each path after its
first success, so a common older revision might still exist. Exit status
zero by default means that at least one path verified. A warning about an
unparsed tail is independent of the number of revisions examined.

Use `froe check --strict STORE` to require every requested path at the
newest complete entry, including each checkpoint. It examines just the newest
entry even when a larger revision limit was given. A torn tail, incomplete
line, invalid or missing head, or any unverified path exits 1. Add `--binaries`
to read inline binary blocks. Add `--data-store DIR` to verify external
references under the same paths and checkpoints. For example, use
`froe check STORE --strict --binaries --data-store DIR` to require both.
This checks every declared length and verifies SHA-256 record names
against their content. On Unix a single check can reuse successful reads
within a 16 MiB cache. Each reference reopens the record and compares
file identity, size, modification time and change time before reuse.
Other platforms read the content for every reference. Legacy SHA-1 records get
readability and length checks. In-memory IDs must contain valid hex.
A plain check or digest can succeed even when an external file is missing.
To recover a missing record, restore it from the matching data-store backup
and rerun the strict check before editing. A segment backup alone contains
only the identifier.

`check` gets one step *per revision* rather than one bar across all of
them, because a healthy store pins every path at the first revision: a
single step counting revisions would sit at `0` of the whole journal for
the entire run, which is the silence this reporting exists to remove. The
revision's position rides in the description, where a step counting one
unit can still carry it. The declared total also respects `--revisions`,
so a bounded run never advertises a total it is forbidden to reach.

Known granularity limits, stated rather than hidden:

* `debug` reports no traversal step of its own. Its work is already
  bounded by explicit budgets, and it prints as it goes.
* `reclaiming old generations`, `removing checkpoints`, and the
  prospective-plan validation have no counter of their own — they are
  single indivisible commits — so they report the time they took rather
  than a count. The ticker still announces them and prints their
  completion, in both rendering styles.
* `digest` writes the digest to standard output and its summary — counts,
  the number of properties excused by `--exclude-property-prefix` when any
  were, lookup failures, dangling `/:async` checkpoint references, and any
  difference from `--baseline` — to standard error, **including** when
  `--output` sends the digest to a file. The summary never moves to standard
  output, because a command whose stream layout depends on its flags is
  exactly what the contract above exists to prevent: `froe digest store |
  diff - before.digest` and `froe digest store --output after.digest` report
  the same way.
* `query` departs from the archive-scan rule on purpose: it plays a JCR
  caller, whose standard error a comparison against Oak reads as exactly
  one exception line, so a progress line there would be indistinguishable
  from part of the answer. `--silent` and `--progress` are accepted and
  change nothing. A query over a large store therefore opens its archives
  silently.
* A step whose first work is one long call — the head verification of a
  node with hundreds of thousands of children must materialise them all
  before it can walk any — shows the clock moving with no count until
  that call returns.

## Rules for adding a reported step

1. **A function that reports owns its step.** Never wrap a step around a
   call that opens one of its own: the inner step would end the outer
   one, and two different counters would share a single report. This
   rule was written after `ObservationLog` caught exactly that in two
   apply-path phases.
2. **Report items completed, never started.** A bar that shows a hundred
   per cent while the last item is still being worked on is a lie a
   one-item step tells for its entire duration. Advance at the top of a
   loop with the index (items behind you), and report the exact total
   once after it. The same rule holds when the loop is an iterator the
   engine pulls lazily: pulling item N means items `0..N` are resolved,
   so report the count *before* incrementing it, and flush the final
   count once the engine has stopped pulling.
3. **Never declare a total the run cannot reach.** A step bounded by a
   limit declares the bounded figure, and a phase that is one indivisible
   commit declares no total at all rather than a total it will never
   advance toward.
4. **Report on a stride in an inner loop**, and flush the exact final
   count when the loop ends — `StrideCounter::finish` — or the last
   partial batch is never reported and a short step reports nothing.
5. **Bracket a fallible loop** with `progress::observe`, so an error can
   never leave a step open.
6. **A hook reads; it never decides.** Every call passes an
   already-computed value. Nothing may collect a collection to compute a
   total, choose what is visited, or change an order.

## Safety guards

| Guard and production callers | Named regression | Neutralization | Observed failing result |
| --- | --- | --- | --- |
| Reports never reach standard output. Every command; exercised through `compact --dry-run`, `index reindex --dry-run` and `index import --dry-run`, the three plans an operator confirms a destructive run from, and through `index dump`, whose data an operator pipes. | `reporting_never_reaches_the_standard_output_of_a_compaction_plan`, `reporting_never_reaches_the_standard_output_of_a_reindex_plan`, `reporting_never_reaches_the_standard_output_of_an_import_plan`, `reporting_never_reaches_the_standard_output_of_a_dump` | `Reporter::new` constructs with `std::io::stdout()` instead of `std::io::stderr()`. | The reported and silent standard outputs differ: every progress line is prepended to the plan. Four unrelated export tests also fail, their data streams contaminated. |
| Silence never hides a destructive confirmation. `mutation::confirm`, reached by every mutating command including `index reindex` and `index import`; exercised through an interactive `compact --silent`, through `index reindex` with EOF on standard input, which plans and cancels naming the flag, and through `index import` with EOF on standard input, which prints its plan and leaves the store byte-identical. | `silence_never_hides_the_destructive_confirmation_prompt`, `a_scripted_run_without_yes_plans_and_cancels_naming_the_flag`, `an_unconfirmed_import_changes_nothing` | `confirm` writes the prompt through `Reporter::status`, which silence suppresses. | The test times out after 15s waiting for a prompt that never arrives, with the plan printed and the process blocked on an invisible question. |
| The observed twin of an operation returns what the plain spelling returns. `plan_compaction` / `plan_compaction_with_progress`, and the same pairing for `compact`, `backup`, `plan_reindex`, `reindex`, `dump_lucene_indexes`, `plan_lucene_import`, `lucene_import`, `IndexInventory::collect`, and the readers. | `an_observed_plan_equals_an_unobserved_one`, `an_observed_compaction_equals_an_unobserved_one`, `an_observed_backup_equals_an_unobserved_one`, `an_observed_reindex_plan_equals_an_unobserved_one`, `an_observed_reindex_equals_an_unobserved_one`, `an_observed_dump_equals_an_unobserved_one`, `an_observed_import_plan_equals_an_unobserved_one`, `an_observed_import_equals_an_unobserved_one`, `an_observed_inventory_equals_an_unobserved_one` | `plan_compaction` stops delegating to `plan_compaction_with_progress` and appends a warning of its own. | `assertion left == right failed: observation must not change the plan an operator confirms`, with the drifted warning shown in the diff. |
| The reported sequence is well formed: advances inside a begin/end pair, counts never decreasing, never overshooting a declared total. Every observable operation. | `ObservationLog`, asserted on every call of all six `progress_api_tests` | (found a live defect rather than needing one injected) | `rewriting the journal: counts must not run backwards (0 after 8)` — two apply-path phases whose step wrapped inner steps. Fixed by rule 1 above. |
| An animated line is erased before another writer takes the stream. `Reporter::while_suspended`, used by `mutation::confirm`. | `suspending_erases_the_live_line_before_the_borrower_writes` | (covered by the prompt guard's neutralization) | — |
| Reporting never changes a command's outcome. `RenderState::write_line`, the reporter's only path onto the stream; reached by every command, exercised through a destructive `compact --yes` whose standard error is a pipe with no reader. | `a_closed_standard_error_cannot_kill_a_destructive_compaction` | `write_line` writes without `without_sigpipe`. | The child dies of signal 13 (`ExitStatus(unix_wait_status(13))`) with the journal rewrite undone and `journal.log.bak.000` absent. |
| A bounded run never labels a revision past its own bound. `check_consistency_with_progress`, reached by `froe check --revisions N` over a journal containing an unresolvable line. | `a_bounded_check_never_labels_a_revision_past_its_bound` | The label uses `checked_revisions` rather than `checked_revisions.min(examinable)`. | `a bounded run advertised "checking revision 3 of 2", past its own bound`. |
| A step whose work spans several calls keeps one running total. `NodeTreeVerifier::verify_with_progress`, used per root by the planner's projected node count. | `a_verifier_reporting_several_roots_keeps_one_running_total` | The verifier resumes from `0` instead of its carried total. | `verifying the current head: counts must not run backwards (2 after 10)`. |
| A run of short steps is neither silenced by a per-step deferral nor spammed into a log. `ReporterInner::render`. | `many_short_steps_are_neither_silenced_nor_spammed` | (bounded by the two assertions in the test itself, either side of the behaviour) | — |
| A long step with no counter of its own still announces itself and completes when standard error is a log. `Ticker`, in the plain style; reached by compaction's reclamation sweep and the checkpoint removal. | `a_plain_step_that_never_advances_still_announces_and_completes` | `Ticker::start` is spawned only for `Style::Animated`, as it originally was. | The captured stream is empty: a ten-minute phase leaves no announcement and no completion line. |
| `check` reports the nodes a revision resolves, not a revision counter that cannot move. `check_one_path` → `verify_subtree`. | `every_observable_reader_reports_through_the_same_trait` | `check_one_path` is passed a fresh `VerifiedNodeCount::new(&mut DiscardedProgress)` instead of the step's counter. | `the revision step counts the nodes it resolved, not a frozen revision count: None`. |

Each neutralization was applied on its own, to an otherwise clean tree,
built into a separate target directory, and reverted before the next.

What the inertness guards do **not** prove: both spellings of an
operation share one body, so no test at this level can show that the
shared body ignores its observer. That property is structural and is held
by rule 5 and by review of the hooks themselves — every one is an
inserted call on a value the operation had already computed.

## Verification

Executed on Linux x86-64 (`x86_64-unknown-linux-gnu`), each command run
on its own and its own exit status recorded, on both the stable and the
MSRV (1.89.0) toolchains:

| Command | stable | MSRV 1.89.0 |
| --- | --- | --- |
| `cargo fmt --all -- --check` | 0 | 0 |
| `cargo test --workspace --all-features --no-fail-fast` | 0 | 0 |
| `cargo test --workspace --all-features --release --no-fail-fast` | 0 | 0 |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | 0 | 0 |
| `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --all-features --no-deps` | 0 | 0 |

Integer width is the one axis this change adds: the reporter does
percentage, rate, estimate, and bar arithmetic on counts, and
`progress::count` converts collection lengths. Every one of those uses
explicit `u64`/`u128` operands and checked or saturating conversions
rather than `as`, and `percentages_and_bars_stay_within_their_bounds`
pins the extremes (`u64::MAX` against small and equal totals) so an
overshooting count is capped rather than wrapped.

* `RUSTFLAGS="-D warnings" cargo +stable check -p froe --all-targets
  --all-features --target i686-unknown-linux-gnu` — exit 0. This covers
  every library-side hook and `progress::count`.
* The same probe for `froe-cli` is **not available on this host**: its
  dependency graph bundles the zstd and SQLite C sources through
  `froe-export`, and neither a 32-bit C runtime (`gcc -m32` cannot link:
  no `Scrt1.o`) nor a Windows cross toolchain (`lib.exe`) is installed.
  Recorded as unexecuted rather than substituted with a host-only check.
  The renderer's own width-sensitive arithmetic is nevertheless
  target-independent by construction, as above, and is exercised by unit
  tests on the host.
* `terminal_width_from_ioctl` is `#[cfg(unix)]` FFI. It is written with
  an explicitly typed `libc::winsize` and `usize::from(u16)` — no `as` —
  and the `#[cfg(not(unix))]` arm of `supports_unicode_bar` is a
  constant. CI's `windows-build` job (`cargo check --workspace
  --all-targets` at 1.89) is the authority that the non-Unix arms
  compile, and its macOS gate the authority for the other Unix.

Not executed here: native macOS and Windows runs, and any Oak/AEM
interoperability run. The interoperability surface is unchanged — this
change writes no repository bytes and reorders no mutation — so no new
interoperability evidence is owed.
