//! The command line froe accepts: every command, its flags, and the
//! value predicate a search takes.

use super::{Parser, PathBuf, ProgressWhen, Subcommand};

fn non_empty_export_path(path: &str) -> Result<String, String> {
    if path.is_empty() {
        Err("export path must not be empty".to_owned())
    } else {
        Ok(path.to_owned())
    }
}

#[derive(Parser)]
#[command(
    name = "froe",
    version,
    about = "Tooling for Apache Jackrabbit Oak segment-tar (TarMK) repositories",
    long_about = "Tooling for Apache Jackrabbit Oak segment-tar (TarMK) repositories, the storage \
                  format of Apache Jackrabbit Oak and Adobe Experience Manager.\n\n\
                  Inspection and export can read a live repository. Export, digest and index dump \
                  can write separate output files. Backup and restore read the source and modify \
                  the target.\n\n\
                  Stop the repository before modifying it with apply, set, remove, move, copy, \
                  compact, recover-journal, checkpoint mutations, index reindex or index import. \
                  Stop the target before backup or restore. Where available, --dry-run previews \
                  the operation without publishing changes. Confirmation prompts read one line each from \
                  standard input, including pipes. Answers y, Y, yes and YES authorize the requested \
                  action. EOF declines it. Use --yes to answer every prompt in advance.\n\n\
                  If repo.lock is absent, every mutating command requires same-directory hard-link \
                  and durable directory-fsync support to publish \
                  that lock safely."
)]
pub(crate) struct CommandLine {
    #[command(subcommand)]
    pub(crate) command: Command,
    /// Suppress progress and status reports on standard error. Errors,
    /// warnings, confirmation prompts, and every command's own output are
    /// unaffected: --silent hides what froe is doing, never what it found
    /// or what it is about to change.
    #[arg(long, short = 's', global = true, alias = "quiet")]
    pub(crate) silent: bool,
    /// When to report progress on standard error. "auto" animates a live
    /// line on a terminal, writes plain throttled lines elsewhere, and
    /// stays quiet about anything that finishes promptly; "always" reports
    /// every step from the moment it begins, for logs and scripts.
    #[arg(
        long,
        value_enum,
        global = true,
        default_value = "auto",
        conflicts_with = "silent"
    )]
    pub(crate) progress: ProgressWhen,
}

#[derive(Debug, clap::Args)]
pub(crate) struct DigestHeadFlags {
    /// Refuse a skipped journal entry or an unparsed journal tail before rendering.
    #[arg(long)]
    pub(crate) strict: bool,
    /// Require the selected revision to equal this record identifier.
    #[arg(long, value_name = "RECORD", value_parser = parse_digest_head)]
    pub(crate) expect_head: Option<froe::RecordIdentifier>,
    /// Permit replacing an existing output file from an older head or incomplete journal tip.
    #[arg(long, requires = "output", conflicts_with = "strict")]
    pub(crate) allow_older_head: bool,
}

fn parse_digest_head(text: &str) -> Result<froe::RecordIdentifier, &'static str> {
    froe::journal::parse_record_identifier_text(text).ok_or("expected a record identifier")
}

#[derive(Debug, clap::Args)]
pub(crate) struct ContentTarget {
    /// The node's path, optionally followed by /@NAME to select a property.
    path: String,
    /// Treat PATH as a node path, including a final segment starting with @.
    #[arg(long, conflicts_with = "property")]
    node: bool,
    /// Select this property on the node at PATH.
    #[arg(long, value_name = "NAME")]
    property: Option<String>,
}

impl ContentTarget {
    /// Splits a terminal property selector, or uses the explicit target.
    pub(crate) fn parts(&self) -> (&str, Option<&str>) {
        self.parts_for(&self.path)
    }

    pub(crate) fn parts_for<'a>(&'a self, path: &'a str) -> (&'a str, Option<&'a str>) {
        if !self.node
            && self.property.is_none()
            && let Some((parent, leaf)) = path.rsplit_once('/')
            && let Some(name) = leaf.strip_prefix('@')
        {
            return (if parent.is_empty() { "/" } else { parent }, Some(name));
        }
        (path, self.property.as_deref())
    }
}

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// Show a repository overview: archives, segments, journal, and head.
    Summary {
        /// The segment store directory (contains journal.log and data*.tar).
        repository: PathBuf,
    },
    /// List the journal revisions, newest first.
    Journal {
        /// The segment store directory.
        repository: PathBuf,
        /// Print at most this many revisions.
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// List the archives with their sizes and segment counts.
    Archives {
        /// The segment store directory.
        repository: PathBuf,
    },
    /// List every segment across all archives.
    Segments {
        /// The segment store directory.
        repository: PathBuf,
    },
    /// Show one segment's structure, or its Oak-compatible raw hex dump.
    Segment {
        /// The segment store directory.
        repository: PathBuf,
        /// The segment UUID, for example f81378fb-92b1-4b52-a5c8-e0a67152ed2c.
        identifier: String,
        /// Print the full SegmentDump-style header, record table, and bytes.
        #[arg(long)]
        hex: bool,
    },
    /// Attribute current-head paths to records in one or more TAR archives.
    Debug {
        /// The segment store directory.
        repository: PathBuf,
        /// Canonical archive names, for example data00000a.tar; missing or
        /// inactive archives are reported and skipped.
        #[arg(required = true)]
        archives: Vec<String>,
    },
    /// Show one node: record identifiers, properties, and children.
    Node {
        /// The segment store directory.
        repository: PathBuf,
        /// The content path, for example /content/dam.
        path: String,
        /// Show at most this many children. Zero shows properties only.
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Read nodes or properties from one snapshot, one typed JSON line per path.
    ///
    /// Paths are read in argument order. The first failure stops the batch
    /// and leaves earlier complete lines on stdout. All flags apply to every path.
    ///
    /// `PATH/@NAME` prints the property NAME of a node. Use `--node` for a
    /// literal node path or `--property NAME` to read a property on that path.
    /// Hidden (`:`-prefixed) items are Oak's bookkeeping and are left out;
    /// `froe node` shows them. The path is resolved through the child maps one
    /// segment at a time, so reads cost in proportion to path depth.
    Get {
        /// The segment store directory.
        repository: PathBuf,
        #[command(flatten)]
        target: ContentTarget,
        /// Additional nodes or properties from the same revision.
        #[arg(value_name = "PATH")]
        additional_paths: Vec<String>,
        /// Include children this many levels deep.
        #[arg(long, default_value_t = 0)]
        depth: usize,
        /// Read the content a checkpoint holds instead of the head.
        #[arg(long, conflicts_with = "revision")]
        checkpoint: Option<String>,
        /// Read the content at a super-root record (a journal revision, as
        /// `froe journal` prints it) instead of the head.
        #[arg(long)]
        revision: Option<String>,
    },
    /// Apply a batch of content edits (JSON lines, see
    /// docs/content-edits.md) to a stopped repository in one commit.
    ///
    /// Every operation applies or none does, written as an admin session's
    /// calls and saves would write it: synchronous indexes, versions, the
    /// permission store and user management are maintained as Oak's commit
    /// maintains them, and asynchronous indexes catch up on their lane.
    /// What Oak would reject is refused with Oak's failure. Takes the
    /// repository lock: the repository must be offline.
    Apply {
        /// The segment store directory.
        repository: PathBuf,
        /// The batch file, or - for standard input (use --yes to confirm when
        /// reading the batch from standard input). Relative binary file paths
        /// are resolved against the batch file's directory.
        edits: PathBuf,
        #[command(flatten)]
        flags: crate::content_edit::EditFlags,
    },
    /// Set one property on a stopped repository (a one-line `apply`).
    Set {
        /// The segment store directory.
        repository: PathBuf,
        /// The node's path.
        path: String,
        /// The property name.
        name: String,
        /// The value; repeat it with --multiple for a multi-valued
        /// property. For Binary, a file to read.
        #[arg(required = true, num_args = 1..)]
        values: Vec<String>,
        /// The JCR type: String, Long, Double, Boolean, Date, Decimal,
        /// Name, Path, Reference, `WeakReference`, URI or Binary.
        #[arg(long = "type", default_value = "String")]
        property_type: String,
        /// Write a multi-valued property, even of one value.
        #[arg(long)]
        multiple: bool,
        #[command(flatten)]
        flags: crate::content_edit::EditFlags,
    },
    /// Remove a subtree or PATH/@NAME property from a stopped repository.
    Remove {
        /// The segment store directory.
        repository: PathBuf,
        #[command(flatten)]
        target: ContentTarget,
        #[command(flatten)]
        flags: crate::content_edit::EditFlags,
    },
    /// Move or rename a node on a stopped repository, keeping its identifiers.
    Move {
        /// The segment store directory.
        repository: PathBuf,
        /// The node to move.
        from: String,
        /// Its new path, which must not exist.
        to: String,
        #[command(flatten)]
        flags: crate::content_edit::EditFlags,
    },
    /// Copy a subtree on a stopped repository with fresh identifiers and
    /// references inside the copy remapped.
    Copy {
        /// The segment store directory.
        repository: PathBuf,
        /// The node to copy.
        from: String,
        /// The copy's path, which must not exist.
        to: String,
        #[command(flatten)]
        flags: crate::content_edit::EditFlags,
    },
    /// Show the content tree under a path.
    Tree {
        /// The segment store directory.
        repository: PathBuf,
        /// The content path to start from.
        #[arg(default_value = "/")]
        path: String,
        /// How many levels below the starting node to show.
        #[arg(long, default_value_t = 2)]
        depth: usize,
        /// Stop after this many nodes in depth-first order, including the root.
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Answer a JCR-SQL2, SQL or XPath query as Oak 1.90.0 answers an admin
    /// session (read-only).
    ///
    /// Standard output carries the column names, then one line per row.
    /// An exception goes to standard error as the JCR caller prints it,
    /// `<class>: <message>`, after any rows already printed, with exit code
    /// 3; a refusal exits 4. No lock is taken and no file is created.
    #[allow(
        clippy::doc_markdown,
        reason = "JCR-SQL2, XPath, WeakReference and FileDataStore are names; this doc comment doubles as the --help text"
    )]
    Query {
        /// The query language.
        #[arg(long, value_enum, default_value = "sql2")]
        language: QueryLanguage,
        /// Refuse number and text literals (the language's -noLiterals
        /// variant).
        #[arg(long)]
        no_literals: bool,
        /// Query.setLimit: return at most this many rows.
        #[arg(long, allow_negative_numbers = true)]
        limit: Option<i64>,
        /// Query.setOffset: skip this many rows.
        #[arg(long, allow_negative_numbers = true)]
        offset: Option<i64>,
        /// Bind a variable: NAME=VALUE binds a String, NAME=TYPE:VALUE a
        /// value of the JCR type TYPE (String, Binary, Long, Double, Date,
        /// Boolean, Name, Path, Reference, WeakReference, URI, Decimal).
        /// Repeatable; `String:` keeps a value with a colon a String.
        #[arg(long = "bind", value_name = "NAME=[TYPE:]VALUE")]
        bindings: Vec<String>,
        /// The output format.
        #[arg(long, value_enum, default_value = "text")]
        format: QueryFormat,
        /// Stop before printing a row larger than N encoded bytes (excluding the newline).
        #[arg(long, value_name = "N")]
        max_row_bytes: Option<u64>,
        /// The FileDataStore directory holding binaries the store
        /// references by identifier.
        #[arg(long)]
        data_store: Option<PathBuf>,
        /// The segment store directory.
        repository: PathBuf,
        /// The statement.
        statement: String,
    },
    /// List the repository's checkpoints.
    Checkpoints {
        /// The segment store directory.
        repository: PathBuf,
    },
    /// Export node data as JSON lines, Parquet tables, or a SQLite
    /// database.
    // `extract` shipped in v0.1.0 as the JSON lines exporter and maps
    // exactly onto `export --format json-lines`, so it lives on as a
    // hidden compatibility alias; `export` is the documented spelling.
    #[command(alias = "extract")]
    #[allow(
        clippy::doc_markdown,
        reason = "SQLite is a proper noun; this doc comment doubles as the --help text"
    )]
    Export {
        /// The segment store directory.
        repository: PathBuf,
        /// The content path to export from.
        #[arg(long, default_value = "/", value_parser = non_empty_export_path)]
        path: String,
        /// Bound the export depth; omit to export the whole subtree.
        #[arg(long)]
        depth: Option<usize>,
        /// The output format.
        #[arg(long, value_enum, default_value = "json-lines")]
        format: ExportFormat,
        /// Where the export goes. For json-lines a file (standard output
        /// when omitted); for parquet the directory holding
        /// nodes.parquet and properties.parquet — an existing export
        /// there is refreshed in place. For sqlite, the database file
        /// is required. The json-lines and
        /// sqlite formats never overwrite an existing file.
        #[arg(long)]
        output: Option<PathBuf>,
        /// Rebuild a Parquet export from scratch instead of refreshing
        /// the existing one in place.
        #[arg(long)]
        full: bool,
        /// Decode every row in both Parquet tables before reporting an
        /// existing export current. Unreadable rows trigger a rebuild.
        #[arg(long, conflicts_with = "full")]
        verify_rows: bool,
        /// Permit replacing existing Parquet tables when the source journal
        /// tip is incomplete or falls back to an older revision. Required even with --full.
        #[arg(long)]
        allow_older_head: bool,
    },
    /// Find each path's newest consistent revision (read-only). Exits 0
    /// when ANY checked path found a good revision — oak-run's contract
    /// with fail-fast off. Use --strict to require every path at the tip.
    Check {
        /// The segment store directory.
        repository: PathBuf,
        /// Content paths to verify; defaults to the whole content tree.
        #[arg(long = "path")]
        paths: Vec<String>,
        /// Verify external binaries in this `FileDataStore`, including SHA-256
        /// record contents. Combine with --strict to require the current tip.
        #[arg(long, value_name = "DIR")]
        data_store: Option<PathBuf>,
        /// Read all inline binary blocks.
        #[arg(long)]
        binaries: bool,
        /// Examine at most this many journal entries, including missing or
        /// invalid heads. Omit or pass 0 to examine all.
        #[arg(long)]
        revisions: Option<usize>,
        /// Require a complete journal tip and every requested head and
        /// checkpoint path to verify at the newest entry. Checks one entry.
        #[arg(long)]
        strict: bool,
    },
    /// Render the repository's content canonically, for comparison
    /// before and after an operation (read-only).
    ///
    /// Maintenance is supposed to move bytes without changing content.
    /// `check` proves every record still parses, which a store whose
    /// properties decoded at the wrong arity also does. This renders what
    /// the content actually is — every node, property, type, arity, value
    /// and binary, in the head and in every checkpoint — so the two can be
    /// compared directly.
    Digest {
        /// The segment store directory.
        repository: PathBuf,
        /// Write the digest here instead of to standard output. A digest
        /// with lookup failures or dangling async checkpoint references
        /// can only be saved to a fresh path. A baseline difference alone
        /// still allows replacement.
        #[arg(long)]
        output: Option<PathBuf>,
        /// Compare against a digest written earlier and report the paths
        /// that differ. Exits non-zero when anything differs.
        #[arg(long)]
        baseline: Option<PathBuf>,
        #[command(flatten)]
        head: DigestHeadFlags,
        /// Omit a content subtree from the rendering; repeatable. The
        /// digest then opens with a header naming every exclusion, so it
        /// can never be compared blind against a full one. This is how a
        /// digest taken before a version-history purge is compared against
        /// one taken after it, with the purge and nothing else excused.
        #[arg(long = "exclude-subtree", value_parser = clap::builder::NonEmptyStringValueParser::new())]
        exclude_subtrees: Vec<String>,
        /// Omit every property whose name starts with PREFIX, at every
        /// node; repeatable. The digest then opens with a header naming
        /// every exclusion, so it can never be compared blind against a
        /// digest taken without one. This is how two indexes built from
        /// identical content are compared despite Oak's approximate
        /// counters, whose `:count_<uuid>` property names are drawn from a
        /// random generator and differ by design.
        #[arg(long = "exclude-property-prefix", value_name = "PREFIX", value_parser = clap::builder::NonEmptyStringValueParser::new())]
        exclude_property_prefixes: Vec<String>,
    },
    /// Show the differences between two revisions (read-only).
    Difference {
        /// The segment store directory.
        repository: PathBuf,
        /// The older revision (a super-root record identifier from history's second column, or "head").
        before: String,
        /// The newer revision (a super-root record identifier from history's second column, or "head").
        after: String,
        /// Refuse a fallback for either symbolic head before printing changes.
        #[arg(long)]
        strict: bool,
        /// Restrict the diff to this content path.
        #[arg(long, default_value = "/")]
        path: String,
    },
    /// Show how a node changed across revisions (read-only).
    ///
    /// Each row contains the timestamp, revision (super-root record identifier),
    /// and node record identifier (or "absent"), in that order. Use the second
    /// column as a revision argument to difference.
    History {
        /// The segment store directory.
        repository: PathBuf,
        /// The content path to trace, including ordinary content at /checkpoints.
        path: String,
        /// Interpret PATH relative to the internal tree containing /root and /checkpoints.
        #[arg(long)]
        super_root: bool,
    },
    /// Search every node for property, child, or value matches (read-only).
    SearchNodes {
        /// The segment store directory.
        repository: PathBuf,
        /// Require a property with this name (repeatable).
        #[arg(long = "has-property")]
        has_properties: Vec<String>,
        /// Require a child with this name (repeatable).
        #[arg(long = "has-child")]
        has_children: Vec<String>,
        /// Require a property NAME=VALUE (repeatable).
        #[arg(long = "value")]
        values: Vec<String>,
        /// Stop after this many matches. Use 0 to stream every match in archive order.
        #[arg(long, default_value_t = 10_000)]
        limit: usize,
    },
    /// Compact the repository and reclaim everything the compacted head does
    /// not reach (modifies the store).
    ///
    /// This is froe's one maintenance command. It deep-copies the head and
    /// every retained checkpoint into a fresh garbage-collection generation,
    /// retires the journal to that single revision, and removes every archive
    /// the new head does not need — reclaiming orphan storage, stale archive
    /// leftovers, expired checkpoints and proven-redundant staging files in the
    /// same run. Exactly one generation is retained, which is what Apache Oak's
    /// own offline compact tool does (SegmentGCOptions.setOffline sets
    /// retainedGenerations = 1).
    ///
    /// A full run is the default. Three further cleanups are part of it, each
    /// gated by its own yes/no question and all answered at once by --yes:
    /// purging orphaned version histories, rebuilding a missing archive index
    /// (what a killed writer leaves behind), and removing recovery backups left
    /// by earlier runs. Each has a --skip-* flag that removes it from the run
    /// entirely.
    ///
    /// --dry-run is strictly read-only: it writes no bytes, creates no files,
    /// and does not create or acquire repo.lock; it previews the full default
    /// run, honoring the --skip-* flags. Applying is Unix-only offline
    /// maintenance: stop Oak/AEM, run as the operating-system owner of
    /// journal.log (normally the service account, not sudo), and keep a
    /// recoverable copy of important stores. The repository argument is
    /// resolved once to its canonical absolute target before planning or
    /// locking, and that target is shown in the plan.
    ///
    /// Journal history is retired, not preserved: after a successful run
    /// journal.log holds exactly one line, naming the compacted head. The
    /// removed history is not recoverable from the store afterwards;
    /// journal.log is copied to a numbered .bak first. Recovery backups are
    /// retained by a run that also repairs an archive index, by
    /// --skip-removing-recovery-backups, and by the
    /// --backup-minimum-age-days / --backup-keep-latest retention window.
    ///
    /// Reclamation publishes validated successor TARs with absent-only,
    /// same-directory hard links. A filesystem without hard-link or durable
    /// directory-fsync support can fail safely after the compacted head is
    /// committed, leaving the source archives for a later retry. When repo.lock
    /// is absent, publication independently requires same-directory hard-link
    /// and durable directory-fsync support.
    Compact {
        /// The segment store directory.
        repository: PathBuf,
        /// Run a tail compaction instead of a full one. A tail run keeps the
        /// shared full generation, so it never purges orphaned version
        /// histories; that waits for a full compaction.
        #[arg(long)]
        tail: bool,
        /// Copy the head into a fresh generation even when the store is
        /// already fully compacted and the swap would net nothing.
        ///
        /// Never needed for space: the convergence gate only ever drops a
        /// copy whose output would replace an identical generation. This is
        /// for the operator who wants a rewrite anyway, for example after
        /// suspected mapping-level damage.
        #[arg(long)]
        always_copy: bool,
        /// Keep every orphaned version history instead of purging them: the
        /// nt:versionHistory subtrees whose jcr:versionableUuid matches no
        /// live jcr:uuid, which pin the version payloads and binaries of
        /// everything ever deleted.
        ///
        /// The purge is otherwise part of every full compaction, after its
        /// own confirmation (--yes confirms it), and the plan lists it with
        /// exact counts before anything is applied. Detection runs and is
        /// reported on every plan regardless. Removal is permanent, and
        /// forfeits the re-attachment a versionable recreated with its old
        /// identifier — a content package reinstall — would otherwise get.
        /// Histories that freeze nt:configuration versionables, and
        /// histories that REFERENCE or WEAKREFERENCE values outside version
        /// storage still point into, are always kept with a warning.
        #[arg(long)]
        skip_purging_orphaned_version_histories: bool,
        /// Purge only histories whose newest version was created at least
        /// this many days ago, guarding the window where content deleted
        /// moments ago is about to be restored from a package. A history
        /// without a parsable version creation date is kept. Passing this
        /// selects the purge without asking.
        #[arg(long, conflicts_with_all = ["skip_purging_orphaned_version_histories", "tail"])]
        purged_history_minimum_age_days: Option<u64>,
        /// Print the complete plan and exit without taking repo.lock or
        /// writing a byte.
        #[arg(long)]
        dry_run: bool,
        /// Answer yes to every question: the plan confirmation, and the
        /// per-cleanup questions asked first on standard input.
        #[arg(long)]
        yes: bool,
        /// Never rebuild the index of an active archive that has none — the
        /// state a killed Oak writer leaves behind. Nothing index-dependent
        /// can be planned in that state, so a damaged store is then refused
        /// with nothing changed.
        ///
        /// The rebuild is otherwise part of every run that needs one, after
        /// its own confirmation (--yes confirms it): it runs under the lock
        /// before the one plan is built, keeps the original bytes under a
        /// .bak name, and the plan you confirm already reflects the rebuilt
        /// indexes. A store damaged in the middle rather than at the tail is
        /// still worth looking at before authorizing — the question and the
        /// refusal both say which case this store is.
        #[arg(long)]
        skip_repairing_archive_indexes: bool,
        /// Copy checkpoints whose valid timestamp has passed into the fresh
        /// generation instead of dropping them.
        ///
        /// Expiry always preserves checkpoints referenced by /:async.
        /// --remove-unreferenced-checkpoints still applies if selected.
        #[arg(long)]
        keep_expired_checkpoints: bool,
        /// Also drop checkpoints that no string value under /:async
        /// references. Not a default: an operator-created checkpoint held for
        /// a backup is unreferenced by that rule.
        #[arg(long)]
        remove_unreferenced_checkpoints: bool,
        /// Keep every recovery backup — journal.log.bak.NNN and the archive
        /// .bak spellings — instead of removing them.
        ///
        /// Removal is otherwise part of every run, after its own
        /// confirmation (--yes confirms it), and always as the run's last
        /// mutation, once the store has verified. A run that repairs an
        /// archive index keeps them regardless: the repair writes the .bak
        /// files a removal could otherwise delete in the same run, so their
        /// removal waits for the next one.
        #[arg(long, conflicts_with_all = ["backup_minimum_age_days", "backup_keep_latest"])]
        skip_removing_recovery_backups: bool,
        /// Remove only recovery backups at least this many days old.
        /// Without it age protects nothing; future-dated backups are never
        /// old enough.
        #[arg(long)]
        backup_minimum_age_days: Option<u64>,
        /// Retain at least this many newest backups per original target
        /// (all modification-time ties at the boundary are kept). Without it
        /// no backup is retained by count.
        #[arg(long)]
        backup_keep_latest: Option<usize>,
        /// The spelling from when the purge was opt-in rather than default:
        /// passing it selects the purge without asking, exactly as it
        /// always did. Hidden compatibility flag.
        #[arg(long, hide = true, conflicts_with_all = ["skip_purging_orphaned_version_histories", "tail"])]
        purge_orphaned_version_histories: bool,
        /// The spelling from when the repair was opt-in rather than
        /// default: passing it authorizes the rebuild without asking,
        /// exactly as it always did. Hidden compatibility flag.
        #[arg(long, hide = true, conflicts_with = "skip_repairing_archive_indexes")]
        repair_archive_indexes: bool,
        /// Which archives holding reclaimable segments may be rewritten.
        ///
        /// every-reclaimable-archive, the default, rewrites any archive that
        /// holds identified garbage. oak-savings-gate reproduces Apache Oak's
        /// heuristic, which leaves an archive untouched unless the rewrite
        /// would shrink it by at least a quarter — so an archive holding live
        /// binary content beside dead node segments keeps that garbage for the
        /// life of the store, whatever it is asked. The policy applies to the
        /// one sweep this command performs.
        #[arg(long, value_enum, default_value_t = ArchiveRewritePolicyArgument::EveryReclaimableArchive)]
        archive_rewrite_policy: ArchiveRewritePolicyArgument,
    },
    /// Copy a repository's head into a target store (modifies the target).
    ///
    /// Reports the source revision and warns if the journal tip is unreadable.
    ///
    /// If repo.lock is absent in a locked store, safe lock publication requires
    /// same-directory hard-link and durable directory-fsync support.
    Backup {
        /// The source segment store directory.
        source: PathBuf,
        /// The target segment store directory (created if absent).
        target: PathBuf,
        /// Permit copying the resolved revision when the source journal tip is
        /// incomplete or unreadable. Required even with --yes. Does not confirm the backup.
        #[arg(long)]
        allow_older_head: bool,
        /// Confirm without reading an answer from standard input.
        #[arg(long)]
        yes: bool,
    },
    /// Restore a backup, creating the target store or replacing its head.
    ///
    /// If repo.lock is absent in a locked store, safe lock publication requires
    /// same-directory hard-link and durable directory-fsync support.
    Restore {
        /// The backup segment store directory.
        backup: PathBuf,
        /// The target segment store directory.
        target: PathBuf,
        /// Permit restoring the resolved revision when the backup journal tip is
        /// incomplete or unreadable. Required even with --yes. Does not confirm the restore.
        #[arg(long)]
        allow_older_head: bool,
        /// Confirm without reading an answer from standard input.
        #[arg(long)]
        yes: bool,
    },
    /// Rebuild journal.log from the segments (modifies the store).
    ///
    /// If repo.lock is absent, safe lock publication requires same-directory
    /// hard-link and durable directory-fsync support.
    RecoverJournal {
        /// The segment store directory.
        repository: PathBuf,
        /// Confirm without reading an answer from standard input.
        #[arg(long)]
        yes: bool,
    },
    /// Manage checkpoints (list is read-only; the rest modify the store).
    Checkpoint {
        #[command(subcommand)]
        action: CheckpointAction,
    },
    /// Inspect or dump indexes. Reindex and import modify a stopped repository.
    Index {
        #[command(subcommand)]
        action: index::IndexAction,
    },
}

/// The formats `froe export` writes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, clap::ValueEnum)]
pub(crate) enum ExportFormat {
    /// One JSON object per node.
    JsonLines,
    /// Two Parquet tables for analytical SQL: nodes.parquet and
    /// properties.parquet.
    Parquet,
    /// One SQLite database file: interned nodes and properties tables
    /// with node_paths and properties_expanded views on top.
    #[allow(
        clippy::doc_markdown,
        reason = "SQLite is a proper noun; this doc comment doubles as the --help text"
    )]
    Sqlite,
}

#[derive(Clone, Copy, Debug, clap::Args)]
pub(crate) struct CheckpointWrite {
    /// Accept the selected revision if newer entries cannot be resolved
    /// or the journal tip is incomplete. This does not confirm the mutation.
    #[arg(long)]
    pub(crate) allow_older_head: bool,
    /// Confirm without reading an answer from standard input.
    #[arg(long)]
    pub(crate) yes: bool,
}

#[derive(Debug, Subcommand)]
pub(crate) enum CheckpointAction {
    /// List the checkpoints.
    List {
        /// The segment store directory.
        repository: PathBuf,
    },
    /// Create a checkpoint.
    ///
    /// Also remove checkpoints with expired, missing or malformed timestamps
    /// unless /:async references them. Cleanup is listed before confirmation.
    ///
    /// If repo.lock is absent, safe lock publication requires same-directory
    /// hard-link and durable directory-fsync support.
    Create {
        /// The segment store directory.
        repository: PathBuf,
        /// The checkpoint lifetime in milliseconds.
        #[arg(long, default_value_t = 1_000 * 60 * 60 * 24 * 30)]
        lifetime_milliseconds: i64,
        #[command(flatten)]
        write: CheckpointWrite,
    },
    /// Remove one checkpoint by name.
    ///
    /// If repo.lock is absent, safe lock publication requires same-directory
    /// hard-link and durable directory-fsync support.
    Remove {
        /// The segment store directory.
        repository: PathBuf,
        /// The checkpoint name.
        name: String,
        #[command(flatten)]
        write: CheckpointWrite,
    },
    /// Remove every checkpoint.
    ///
    /// If repo.lock is absent, safe lock publication requires same-directory
    /// hard-link and durable directory-fsync support.
    RemoveAll {
        /// The segment store directory.
        repository: PathBuf,
        #[command(flatten)]
        write: CheckpointWrite,
    },
    /// Remove checkpoints not referenced by the asynchronous indexer.
    ///
    /// If repo.lock is absent, safe lock publication requires same-directory
    /// hard-link and durable directory-fsync support.
    RemoveUnreferenced {
        /// The segment store directory.
        repository: PathBuf,
        #[command(flatten)]
        write: CheckpointWrite,
    },
}

/// The languages `froe query` accepts.
#[derive(Clone, Copy, PartialEq, Eq, Debug, clap::ValueEnum)]
#[allow(
    clippy::doc_markdown,
    reason = "XPath is a name; these doc comments double as the --help text"
)]
pub(crate) enum QueryLanguage {
    /// JCR-SQL2.
    Sql2,
    /// SQL, the JCR 1.0 dialect.
    Sql,
    /// XPath.
    Xpath,
}

impl QueryLanguage {
    /// The library's language.
    pub(crate) fn language(self) -> froe::query::Language {
        match self {
            Self::Sql2 => froe::query::Language::Sql2,
            Self::Sql => froe::query::Language::Sql,
            Self::Xpath => froe::query::Language::XPath,
        }
    }
}

/// The formats `froe query` prints.
#[derive(Clone, Copy, PartialEq, Eq, Debug, clap::ValueEnum)]
pub(crate) enum QueryFormat {
    /// Tab-separated text, `\N` for a null.
    Text,
    /// One JSON object per line, values typed.
    Json,
}

impl QueryFormat {
    /// The sink's format.
    pub(crate) fn output_format(self) -> crate::query_output::OutputFormat {
        match self {
            Self::Text => crate::query_output::OutputFormat::Text,
            Self::Json => crate::query_output::OutputFormat::Json,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, clap::ValueEnum)]
pub(crate) enum ArchiveRewritePolicyArgument {
    /// Rewrite every archive holding reclaimable segments.
    EveryReclaimableArchive,
    /// Apply Oak's 25% savings heuristic.
    OakSavingsGate,
}

/// Parses a `NAME=VALUE` search predicate.
pub(crate) fn parse_value_predicate(
    argument: &str,
) -> std::result::Result<(String, String), String> {
    argument
        .split_once('=')
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .ok_or_else(|| format!("expected NAME=VALUE, got {argument:?}"))
}

pub(crate) mod index;

#[cfg(test)]
mod tests;
