//! Running an export: JSON lines, Parquet full or refreshed, and `SQLite`,
//! with the step reporting each one shares.

use super::*;
use froe::writer::backup::SourceHeadPolicy;

/// Begins a reported step and ends it when dropped, so a step closes on
/// every path out of an export — including the early returns that remove
/// a partial output file.
///
/// The step leaves no completion line: every command that opens one goes
/// on to report its own outcome, naming the destination the step cannot,
/// and two lines saying the same thing is worse than one.
pub(crate) struct ReportedStep {
    pub(crate) reporter: Reporter,
}

impl ReportedStep {
    fn begin(reporter: &Reporter, description: &'static str, unit: froe::WorkUnit) -> Self {
        let mut reporter = reporter.clone();
        reporter.step_began(&froe::Step::new(description, unit));
        Self { reporter }
    }

    /// The step an export's node stream advances.
    fn exporting(reporter: &Reporter) -> Self {
        Self::begin(reporter, "exporting nodes", froe::WorkUnit::Nodes)
    }

    /// The step a Parquet refresh's delta export advances.
    fn refreshing(reporter: &Reporter) -> Self {
        Self::begin(reporter, "refreshing export", froe::WorkUnit::Nodes)
    }
}

impl Drop for ReportedStep {
    fn drop(&mut self) {
        self.reporter.end_step_without_completion_line();
    }
}

fn refresh_counts(ranges: u64, nodes: u64, merged_rows: u64) -> String {
    let ranges = output::count_noun(ranges, "range", "changed ranges");
    let nodes = output::count_noun(nodes, "node", "nodes");
    let mut counts = format!("{ranges}, {nodes} re-exported");
    if merged_rows > 0 {
        counts.push_str(", ");
        counts.push_str(&output::count_noun(merged_rows, "row", "rows"));
        counts.push_str(" merged");
    }
    counts
}

/// What an export run did, for the summary the caller prints.
pub(crate) enum ExportRun {
    /// Rows streamed out; the caller prints the node-count summary.
    Exported {
        /// How many nodes were written.
        nodes: u64,
        /// How long the export took.
        elapsed: std::time::Duration,
    },
    /// The run reported itself (a Parquet refresh).
    Reported,
    /// The path does not exist.
    Missing,
}

/// `froe export`, which dispatches on the output format it was given.
pub(crate) fn run_export_command(command: Command, reporter: &Reporter) -> froe::Result<ExitCode> {
    match command {
        Command::Export {
            repository: repository_path,
            path,
            depth,
            format,
            output,
            full,
            verify_rows,
            allow_older_head,
        } => {
            if full && format != ExportFormat::Parquet {
                eprintln!("froe: --full applies only to the parquet format");
                return Ok(ExitCode::FAILURE);
            }
            if verify_rows && format != ExportFormat::Parquet {
                eprintln!("froe: --verify-rows applies only to the parquet format");
                return Ok(ExitCode::FAILURE);
            }
            if allow_older_head && format != ExportFormat::Parquet {
                eprintln!("froe: --allow-older-head applies only to the parquet format");
                return Ok(ExitCode::FAILURE);
            }
            let run = match format {
                ExportFormat::JsonLines => run_json_lines_export(
                    &repository_path,
                    &path,
                    depth,
                    output.as_deref(),
                    reporter,
                )?,
                ExportFormat::Parquet => {
                    let Some(output_directory) = output.as_deref() else {
                        eprintln!(
                            "froe: the parquet format writes nodes.parquet and \
                             properties.parquet; pass --output <directory>"
                        );
                        return Ok(ExitCode::FAILURE);
                    };
                    let mode = if full {
                        ParquetExportMode::Rebuild
                    } else {
                        ParquetExportMode::RefreshInPlace { verify_rows }
                    };
                    run_parquet_export(
                        &repository_path,
                        &path,
                        depth,
                        output_directory,
                        mode,
                        mutation::source_head_policy(allow_older_head),
                        reporter,
                    )?
                }
                ExportFormat::Sqlite => {
                    let Some(output_path) = output.as_deref() else {
                        eprintln!(
                            "froe: the sqlite format writes a single database file; \
                             pass --output <file>"
                        );
                        return Ok(ExitCode::FAILURE);
                    };
                    run_sqlite_export(&repository_path, &path, depth, output_path, reporter)?
                }
            };
            match run {
                ExportRun::Exported { nodes, elapsed } => {
                    let count = progress::format_count(nodes);
                    let took = progress::format_duration(elapsed);
                    let rate = progress::format_rate(nodes, elapsed);
                    reporter.status(&match &output {
                        Some(destination) => format!(
                            "exported {count} nodes to {} in {took}{rate}",
                            output::sanitize_terminal_path(destination),
                        ),
                        None => format!("exported {count} nodes in {took}{rate}"),
                    });
                }
                // A refresh reports itself.
                ExportRun::Reported => {}
                ExportRun::Missing => {
                    eprintln!("froe: no node at {}", output::sanitize_terminal_text(&path));
                    return Ok(ExitCode::FAILURE);
                }
            }
        }
        other => return run_diagnostic_command(other, reporter),
    }
    Ok(ExitCode::SUCCESS)
}

/// Unlinks an unfinished JSON lines output file only if `output_path` still
/// names the file handle created by this export, closing `guard` before the
/// unlink so an open handle never blocks removal on Windows.
fn cleanup_uncompleted_output(output_path: &Path, guard: std::fs::File) {
    let still_ours = froe_export::path_still_names(output_path, &guard);
    drop(guard);
    if still_ours {
        let _ = std::fs::remove_file(output_path);
    }
}

/// Streams a JSON lines export to `output`, or to standard output when
/// `output` is `None`; a freshly created output file never lingers
/// after either failure shape.
pub(crate) fn run_json_lines_export(
    repository_path: &Path,
    path: &str,
    depth: Option<usize>,
    output: Option<&Path>,
    reporter: &Reporter,
) -> froe::Result<ExportRun> {
    let repository = open_repository(repository_path, reporter)?;
    if let Some(output_path) = output {
        let file = froe_export::create_export_output(repository_path, output_path)?;
        let guard = file.try_clone()?;
        let _step = ReportedStep::exporting(reporter);
        let mut sink = progress::ProgressSink::new(
            froe_export::JsonLinesSink::new(std::io::BufWriter::with_capacity(1 << 20, file)),
            reporter.clone(),
        );
        match froe_export::export_subtree(&repository, path, depth, &mut sink) {
            Ok(written) => {
                let elapsed = sink.elapsed();
                if written.is_none() {
                    // Nothing was exported: the freshly created, empty
                    // output file must not linger either.
                    drop(sink);
                    cleanup_uncompleted_output(output_path, guard);
                }
                Ok(match written {
                    Some(nodes) => ExportRun::Exported { nodes, elapsed },
                    None => ExportRun::Missing,
                })
            }
            Err(error) => {
                // The file was freshly created above; a partial export
                // must not linger as if complete.
                drop(sink);
                cleanup_uncompleted_output(output_path, guard);
                Err(error)
            }
        }
    } else {
        let standard_output = std::io::stdout();
        // An export streaming to a terminal shares the screen with the
        // report, and a live line drawn across it would corrupt both. A
        // redirected export keeps its progress.
        let reporter = if standard_output.is_terminal() {
            Reporter::silent()
        } else {
            reporter.clone()
        };
        let _step = ReportedStep::exporting(&reporter);
        let mut sink = progress::ProgressSink::new(
            froe_export::JsonLinesSink::new(std::io::BufWriter::with_capacity(
                1 << 20,
                standard_output.lock(),
            )),
            reporter.clone(),
        );
        let written = froe_export::export_subtree(&repository, path, depth, &mut sink)?;
        Ok(match written {
            Some(nodes) => ExportRun::Exported {
                nodes,
                elapsed: sink.elapsed(),
            },
            None => ExportRun::Missing,
        })
    }
}

/// Whether a Parquet export refreshes the existing tables or rebuilds them.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParquetExportMode {
    /// Refresh in place, replacing either individual ranges or the full scope.
    RefreshInPlace {
        /// Decode every row before reporting an existing export current.
        verify_rows: bool,
    },
    /// Rebuild every table from scratch, as `--full` requests.
    Rebuild,
}

/// Why a from-scratch Parquet export is running, which decides whether an
/// existing usable export may be replaced without further authorization.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RebuildReason {
    /// A fallback head can create tables without permission only while
    /// neither destination table exists under the export lock.
    FreshOnly,
    /// The operator passed `--full`, which authorizes the replacement.
    OperatorRequested,
    /// A refresh could not proceed, so replacement needs the directory's
    /// own state to authorize it.
    RefreshUnavailable,
}

/// Brings the Parquet export in `output_directory` up to date: an
/// existing, usable export is refreshed in place. Anything else (a first export, an
/// unusable base, `--full`) falls to a from-scratch export that
/// replaces the previous tables, one atomic swap per file.
pub(crate) fn run_parquet_export(
    repository_path: &Path,
    path: &str,
    depth: Option<usize>,
    output_directory: &Path,
    mode: ParquetExportMode,
    policy: SourceHeadPolicy,
    reporter: &Reporter,
) -> froe::Result<ExportRun> {
    let repository =
        Repository::open_regular_with_journal_limit(repository_path, 0, &mut reporter.clone())?;
    head::warn_if_older_head(&repository);
    froe_export::create_export_directory(repository_path, output_directory)?;
    let reason =
        if repository.head_requires_confirmation() && policy == SourceHeadPolicy::RequireNewest {
            RebuildReason::FreshOnly
        } else {
            match mode {
                ParquetExportMode::RefreshInPlace { verify_rows } => {
                    return refresh_or_rebuild_parquet(
                        &repository,
                        path,
                        depth,
                        output_directory,
                        froe_export::ParquetRefreshChecks {
                            source_head: policy,
                            verify_rows,
                        },
                        reporter,
                    );
                }
                ParquetExportMode::Rebuild => RebuildReason::OperatorRequested,
            }
        };
    let FullExport::Completed(run) = run_full_parquet_export(
        &repository,
        path,
        depth,
        output_directory,
        reason,
        None,
        reporter,
    )?
    else {
        unreachable!("only an automatic rebuild after refresh can defer");
    };
    Ok(run)
}

fn refresh_or_rebuild_parquet(
    repository: &Repository,
    path: &str,
    depth: Option<usize>,
    output_directory: &Path,
    checks: froe_export::ParquetRefreshChecks,
    reporter: &Reporter,
) -> froe::Result<ExportRun> {
    let mut refresh_reporter = reporter.clone();
    // A rival writer can turn the directory back into a valid export
    // between the refresh attempt and the fallback's lock; a few
    // rounds settle it either way.
    for _attempt in 0..4 {
        let base_snapshot = BaseFilesSnapshot::capture(output_directory);
        let started = std::time::Instant::now();
        let (refresh, merged_rows) = {
            let _step = ReportedStep::refreshing(reporter);
            froe_export::refresh_parquet_export_with_checks(
                repository,
                path,
                depth,
                output_directory,
                &froe_export::ParquetExportOptions::default(),
                checks,
                &mut |nodes| refresh_reporter.step_advanced(nodes),
            )?
        };
        match refresh {
            froe_export::ParquetRefresh::Missing => {
                // The full export's own missing-path verdict, reached
                // through the refresh — the existing export is intact.
                return Ok(ExportRun::Missing);
            }
            froe_export::ParquetRefresh::Current { revision } => {
                let checked = if checks.verify_rows {
                    "schemas and revision stamps checked, all rows decoded"
                } else {
                    "schemas and revision stamps checked, rows not decoded"
                };
                reporter.status(&format!(
                    "the export in {} is already current ({revision}, {checked})",
                    output::sanitize_terminal_path(output_directory)
                ));
                return Ok(ExportRun::Reported);
            }
            froe_export::ParquetRefresh::Refreshed {
                revision,
                ranges,
                nodes,
            } => {
                let counts = refresh_counts(ranges, nodes, merged_rows);
                reporter.status(&format!(
                    "refreshed the export in {} to {revision}: \
                     {counts} in {:.1}s",
                    output::sanitize_terminal_path(output_directory),
                    started.elapsed().as_secs_f64()
                ));
                return Ok(ExportRun::Reported);
            }
            froe_export::ParquetRefresh::NotReusable {
                reason,
                replaceable,
            } => {
                if !replaceable {
                    // Foreign data and other scopes are never replaced
                    // uninvited — the same hard refusal the streaming
                    // formats give an existing output file.
                    return Err(froe::Error::InvalidFormat {
                        details: format!(
                            "{reason}; refusing to replace it — pass --full to rebuild anyway"
                        ),
                    });
                }
                // A first export is the quiet case; anything present
                // but unusable deserves the reason before it is
                // replaced.
                let leftovers = [
                    froe_export::NODES_FILE_NAME,
                    froe_export::PROPERTIES_FILE_NAME,
                ]
                .iter()
                .any(|name| output_directory.join(name).exists());
                if leftovers {
                    reporter.status(&format!("{reason}; exporting from scratch"));
                }
                match run_full_parquet_export(
                    repository,
                    path,
                    depth,
                    output_directory,
                    RebuildReason::RefreshUnavailable,
                    Some(&base_snapshot),
                    reporter,
                )? {
                    FullExport::Completed(run) => return Ok(run),
                    // A valid export appeared under the lock; the next
                    // round refreshes it.
                    FullExport::RefreshInstead => {}
                }
            }
        }
    }
    Err(froe::Error::InvalidFormat {
        details: format!(
            "the export at {} keeps changing underneath; re-run",
            output_directory.display()
        ),
    })
}

/// Authorizes an automatic (unforced) replacement under the held
/// export lock, against the files as they are now: `false` defers to a
/// refresh round, a guarded directory is the hard refusal — decided
/// under the lock, not inherited from the earlier refresh attempt.
pub(crate) fn authorize_replacement(
    repository: &Repository,
    output_directory: &Path,
    path: &str,
    depth: Option<usize>,
) -> froe::Result<bool> {
    match froe_export::assess_export(repository, output_directory, path, depth) {
        froe_export::ExportAssessment::Reusable => Ok(false),
        froe_export::ExportAssessment::Replaceable(_) => Ok(true),
        froe_export::ExportAssessment::Guarded(reason) => Err(froe::Error::InvalidFormat {
            details: format!("{reason}; refusing to replace it — pass --full to rebuild anyway"),
        }),
    }
}

/// The outcome of a full Parquet export.
pub(crate) enum FullExport {
    /// The export ran; the usual run outcome.
    Completed(ExportRun),
    /// Under the replacement lock, the directory turned out to hold a
    /// valid, refreshable export again — a rival writer published one
    /// between the refresh attempt and this fallback — so the caller
    /// defers to a refresh round instead of replacing it.
    RefreshInstead,
}

#[derive(Clone, PartialEq, Eq)]
struct FileFingerprint {
    len: u64,
    modified: Option<std::time::SystemTime>,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
}

impl FileFingerprint {
    fn of(path: &Path) -> Option<Self> {
        let metadata = std::fs::symlink_metadata(path).ok()?;
        if !metadata.file_type().is_file() {
            return None;
        }
        Some(Self {
            len: metadata.len(),
            modified: metadata.modified().ok(),
            #[cfg(unix)]
            device: std::os::unix::fs::MetadataExt::dev(&metadata),
            #[cfg(unix)]
            inode: std::os::unix::fs::MetadataExt::ino(&metadata),
        })
    }
}

/// Identity snapshot of the two Parquet tables, used to distinguish a
/// rival writer's replacement from the exact same footer-valid,
/// row-corrupt base that `refresh_parquet_export` just rejected.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct BaseFilesSnapshot {
    nodes: Option<FileFingerprint>,
    properties: Option<FileFingerprint>,
}

impl BaseFilesSnapshot {
    fn capture(output_directory: &Path) -> Self {
        Self {
            nodes: FileFingerprint::of(&output_directory.join(froe_export::NODES_FILE_NAME)),
            properties: FileFingerprint::of(
                &output_directory.join(froe_export::PROPERTIES_FILE_NAME),
            ),
        }
    }
}

/// Exports the Parquet tables from scratch into `output_directory`.
/// The new files are written under temporary names and atomically
/// moved over any existing export only once complete: a failure before
/// the swap leaves the previous export untouched, and a failure between
/// the two swaps leaves disagreeing stamps, which the next refresh
/// rebuilds from. The directory's export lock is held throughout,
/// serializing concurrent writers.
///
/// Unless `forced`, the replacement is authorized afresh under the
/// lock — a verdict the earlier refresh attempt reached before its own
/// lock was released cannot be trusted by the time this lock is held.
/// Finding a valid, refreshable export there defers to a refresh round
/// rather than bulldozing it with a staler full export, unless
/// `rejected_base` proves the files under the lock are the exact base
/// that the preceding refresh just rejected.
pub(crate) fn run_full_parquet_export(
    repository: &Repository,
    path: &str,
    depth: Option<usize>,
    output_directory: &Path,
    reason: RebuildReason,
    rejected_base: Option<&BaseFilesSnapshot>,
    reporter: &Reporter,
) -> froe::Result<FullExport> {
    let _lock = froe_export::lock_export_directory(output_directory)?;
    if reason == RebuildReason::FreshOnly {
        require_absent_parquet_tables(output_directory)?;
    }
    if reason == RebuildReason::RefreshUnavailable
        && !authorize_replacement(repository, output_directory, path, depth)?
    {
        let current_base = BaseFilesSnapshot::capture(output_directory);
        if rejected_base != Some(&current_base) {
            return Ok(FullExport::RefreshInstead);
        }
    }
    for file_name in [
        froe_export::NODES_FILE_NAME,
        froe_export::PROPERTIES_FILE_NAME,
    ] {
        froe_export::sweep_temporary_outputs(output_directory, file_name)?;
    }
    let nodes_temporary = output_directory.join(froe_export::temporary_output_name(
        froe_export::NODES_FILE_NAME,
    ));
    let properties_temporary = output_directory.join(froe_export::temporary_output_name(
        froe_export::PROPERTIES_FILE_NAME,
    ));
    let remove_temporaries = || {
        let _ = std::fs::remove_file(&nodes_temporary);
        let _ = std::fs::remove_file(&properties_temporary);
    };

    let nodes_file =
        match froe_export::create_export_output(repository.directory(), &nodes_temporary) {
            Ok(file) => file,
            Err(error) => {
                remove_temporaries();
                return Err(error);
            }
        };
    let properties_file =
        match froe_export::create_export_output(repository.directory(), &properties_temporary) {
            Ok(file) => file,
            Err(error) => {
                drop(nodes_file);
                remove_temporaries();
                return Err(error);
            }
        };
    let provenance = froe_export::ExportProvenance::new(
        repository.head_record_identifier().to_string(),
        path,
        depth,
    );
    let parquet_sink = match froe_export::ParquetSink::new_with_provenance(
        std::io::BufWriter::with_capacity(1 << 20, nodes_file),
        std::io::BufWriter::with_capacity(1 << 20, properties_file),
        &froe_export::ParquetExportOptions::default(),
        &provenance,
    ) {
        Ok(sink) => sink,
        Err(error) => {
            remove_temporaries();
            return Err(error);
        }
    };
    let _step = ReportedStep::exporting(reporter);
    let mut sink = progress::ProgressSink::new(parquet_sink, reporter.clone());
    match froe_export::export_subtree(repository, path, depth, &mut sink) {
        Ok(written) => {
            let elapsed = sink.elapsed();
            // Close the files before the rename: the sink's finish has
            // flushed them, and an open handle would block the move on
            // Windows.
            drop(sink);
            let Some(nodes) = written else {
                remove_temporaries();
                return Ok(FullExport::Completed(ExportRun::Missing));
            };
            let renamed = froe_export::replace_export_output(
                &nodes_temporary,
                &output_directory.join(froe_export::NODES_FILE_NAME),
            )
            .and_then(|()| {
                froe_export::replace_export_output(
                    &properties_temporary,
                    &output_directory.join(froe_export::PROPERTIES_FILE_NAME),
                )
            });
            match renamed {
                Ok(()) => Ok(FullExport::Completed(ExportRun::Exported {
                    nodes,
                    elapsed,
                })),
                Err(error) => {
                    remove_temporaries();
                    Err(error)
                }
            }
        }
        Err(error) => {
            // The temporary files hold a partial export; the existing
            // export, if any, stays untouched.
            drop(sink);
            remove_temporaries();
            Err(error)
        }
    }
}

/// Called under the same lock as publication. A dangling link is still an
/// existing directory entry that a rename could replace.
fn require_absent_parquet_tables(directory: &Path) -> froe::Result<()> {
    for name in [
        froe_export::NODES_FILE_NAME,
        froe_export::PROPERTIES_FILE_NAME,
    ] {
        match std::fs::symlink_metadata(directory.join(name)) {
            Ok(_) => {
                return Err(froe::Error::InvalidFormat {
                    details: format!(
                        "refusing to replace {name} from an older head; pass --allow-older-head to accept this revision"
                    ),
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

/// Exports the `SQLite` database into the single file `output_path`.
/// A freshly created file never lingers after either failure shape —
/// the sink's drop implementation owns that cleanup.
pub(crate) fn run_sqlite_export(
    repository_path: &Path,
    path: &str,
    depth: Option<usize>,
    output_path: &Path,
    reporter: &Reporter,
) -> froe::Result<ExportRun> {
    let repository = open_repository(repository_path, reporter)?;
    let _step = ReportedStep::exporting(reporter);
    let mut sink = progress::ProgressSink::new(
        froe_export::SqliteSink::create(
            repository_path,
            output_path,
            froe_export::SqliteExportOptions::default(),
        )?,
        reporter.clone(),
    );
    let written = froe_export::export_subtree(&repository, path, depth, &mut sink)?;
    Ok(match written {
        Some(nodes) => ExportRun::Exported {
            nodes,
            elapsed: sink.elapsed(),
        },
        None => ExportRun::Missing,
    })
}

#[cfg(test)]
mod tests {
    use super::{ExportRun, cleanup_uncompleted_output, run_json_lines_export};
    use crate::progress::Reporter;
    use froe::writer::store_writer::WritableRepository;

    #[test]
    fn json_lines_export_removes_its_own_missing_path_file_but_preserves_swapped_replacement() {
        let directory =
            std::env::temp_dir().join(format!("froe-cli-jsonl-identity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        let repo_dir = directory.join("repo");
        std::fs::create_dir_all(&repo_dir).expect("create repo dir");
        WritableRepository::open(&repo_dir)
            .expect("open repo")
            .close()
            .expect("close repo");

        let missing_output = directory.join("missing.jsonl");
        let run = run_json_lines_export(
            &repo_dir,
            "/does-not-exist",
            None,
            Some(&missing_output),
            &Reporter::silent(),
        )
        .expect("missing path returns ExportRun::Missing");
        assert!(matches!(run, ExportRun::Missing));
        assert!(
            !missing_output.exists(),
            "missing-path export must remove the empty output file it created"
        );

        let swapped_output = directory.join("swapped.jsonl");
        let file =
            froe_export::create_export_output(&repo_dir, &swapped_output).expect("create output");
        let guard = file.try_clone().expect("clone guard");
        drop(file);

        // Simulate another process replacing the pathname before cleanup runs.
        let aside = directory.join("aside.jsonl");
        std::fs::rename(&swapped_output, &aside).expect("move aside");
        std::fs::write(&swapped_output, b"victim content").expect("write victim");

        cleanup_uncompleted_output(&swapped_output, guard);
        assert_eq!(
            std::fs::read(&swapped_output).expect("victim survives"),
            b"victim content",
            "cleanup must not unlink a file replaced at the output path"
        );

        let _ = std::fs::remove_dir_all(&directory);
    }
}
