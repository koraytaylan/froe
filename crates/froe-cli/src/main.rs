//! Command-line interface for inspecting, exporting from, and maintaining
//! Apache Jackrabbit Oak `segment-tar` (`TarMK`) repositories.
//!
//! Inspection and export commands are read-only: the repository lock
//! is never taken, so they are safe against a live repository (archives
//! are memory-mapped under the store's never-modify-in-place file
//! protocol, the same reliance a running Oak instance has). The
//! mutating maintenance commands — `compact`, `backup`, `restore`,
//! `recover-journal`, and checkpoint mutation — take the exclusive repository
//! lock, so they must only be run against a *stopped* repository and ask for
//! confirmation first. `compact --dry-run` is strictly read-only.

mod compaction;
mod compaction_report;
mod compaction_summary;
mod content_display;
mod content_edit;
mod head;
mod index_display;
mod index_import;
mod index_reindex;
mod inspection;
mod mutation;
mod output;
mod progress;
mod query;
mod query_output;
mod tooling_display;

use std::io::{IsTerminal, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use froe::progress::ProgressObserver as _;
use froe::store::Repository;

use crate::mutation::{CheckpointRemoval, Confirmation};
use crate::progress::{ProgressWhen, Reporter};

mod command_line;
mod export;

use command_line::{
    ArchiveRewritePolicyArgument, CheckpointAction, Command, CommandLine, ExportFormat,
    index::IndexAction, parse_value_predicate,
};
use export::run_export_command;

pub(crate) fn main() -> ExitCode {
    // Rust ignores SIGPIPE by default, turning a closed pipe (for example
    // `froe node … | head`) into a write panic. Restore the conventional
    // terminate-quietly behavior before doing anything else.
    #[cfg(unix)]
    // SAFETY: resetting a signal disposition before any other work and
    // without a custom handler is the documented safe use of `signal`.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let command_line = match CommandLine::try_parse() {
        Ok(command_line) => command_line,
        Err(error) => {
            let exit_code =
                u8::try_from(error.exit_code()).map_or(ExitCode::FAILURE, ExitCode::from);
            let diagnostic = output::sanitize_terminal_diagnostic(&error.to_string());
            if error.use_stderr() {
                eprint!("{diagnostic}");
            } else {
                let mut stdout = std::io::stdout().lock();
                if let Err(error) = write!(stdout, "{diagnostic}").and_then(|()| stdout.flush()) {
                    eprintln!(
                        "froe: {}",
                        output::sanitize_terminal_text(&froe::Error::from(error).to_string())
                    );
                    return ExitCode::FAILURE;
                }
            }
            return exit_code;
        }
    };
    let reporter = Reporter::new(command_line.progress, command_line.silent);
    let outcome = run(command_line.command, &reporter);
    // Close any step the command left open and clear the live line, so an
    // error message never lands on top of a progress bar.
    reporter.finish();
    match outcome {
        Ok(exit_code) => exit_code,
        Err(error) => {
            eprintln!(
                "froe: {}",
                output::sanitize_terminal_text(&error.to_string())
            );
            ExitCode::FAILURE
        }
    }
}

/// Opens a repository read-only, reporting the archive scan.
pub(crate) fn open_repository(directory: &Path, reporter: &Reporter) -> froe::Result<Repository> {
    open_repository_with_limit(directory, 0, reporter)
}

fn open_repository_with_limit(
    directory: &Path,
    limit: usize,
    reporter: &Reporter,
) -> froe::Result<Repository> {
    let repository = Repository::open_with_journal_limit(directory, limit, &mut reporter.clone())?;
    head::warn_if_older_head(&repository);
    Ok(repository)
}

pub(crate) fn run(command: Command, reporter: &Reporter) -> froe::Result<ExitCode> {
    match command {
        Command::Apply {
            repository,
            edits,
            flags,
        } => Ok(content_edit::run_edit(
            &repository,
            content_edit::read_batch(&edits),
            &flags,
            reporter,
        )),
        Command::Set {
            repository,
            path,
            name,
            values,
            property_type,
            multiple,
            flags,
        } => {
            if !multiple && values.len() > 1 {
                eprintln!("froe: more than one value needs --multiple");
                return Ok(ExitCode::FAILURE);
            }
            let line = content_edit::set_line(&path, &name, &property_type, &values, multiple);
            Ok(content_edit::run_edit(
                &repository,
                content_edit::one_shot(&line),
                &flags,
                reporter,
            ))
        }
        Command::Remove {
            repository,
            target,
            flags,
        } => {
            let (path, property) = target.parts();
            Ok(content_edit::run_edit(
                &repository,
                content_edit::one_shot(&content_edit::remove_line(path, property)),
                &flags,
                reporter,
            ))
        }
        Command::Move {
            repository,
            from,
            to,
            flags,
        } => Ok(content_edit::run_edit(
            &repository,
            content_edit::one_shot(&content_edit::relocation_line("move", &from, &to)),
            &flags,
            reporter,
        )),
        Command::Copy {
            repository,
            from,
            to,
            flags,
        } => Ok(content_edit::run_edit(
            &repository,
            content_edit::one_shot(&content_edit::relocation_line("copy", &from, &to)),
            &flags,
            reporter,
        )),
        other => run_content_command(other, reporter),
    }
}

fn run_content_command(command: Command, reporter: &Reporter) -> froe::Result<ExitCode> {
    match command {
        Command::Node {
            repository,
            path,
            limit,
        } => {
            if !content_display::print_node(
                &head::open_content(&repository, &mut reporter.clone())?,
                &path,
                limit,
            )? {
                eprintln!("froe: no node at {}", output::sanitize_terminal_text(&path));
                return Ok(ExitCode::FAILURE);
            }
        }
        Command::Get {
            repository,
            target,
            additional_paths,
            depth,
            checkpoint,
            revision,
        } => {
            let source = match (checkpoint, revision) {
                (Some(name), _) => content_display::ReadSource::Checkpoint(name),
                (None, Some(revision)) => content_display::ReadSource::Revision(revision),
                (None, None) => content_display::ReadSource::Head,
            };
            return content_display::print_get(
                &head::open_content(&repository, &mut reporter.clone())?,
                std::iter::once(target.parts())
                    .chain(additional_paths.iter().map(|path| target.parts_for(path))),
                depth,
                &source,
            );
        }
        Command::Tree {
            repository,
            path,
            depth,
            limit,
        } => {
            if !content_display::print_tree(
                &head::open_content(&repository, &mut reporter.clone())?,
                &path,
                depth,
                limit,
            )? {
                eprintln!("froe: no node at {}", output::sanitize_terminal_text(&path));
                return Ok(ExitCode::FAILURE);
            }
        }
        other => return run_inspection_command(other, reporter),
    }
    Ok(ExitCode::SUCCESS)
}

/// The read-only commands that print what the store already holds.
pub(crate) fn run_inspection_command(
    command: Command,
    reporter: &Reporter,
) -> froe::Result<ExitCode> {
    match command {
        Command::Summary { repository } => {
            inspection::print_summary(&open_repository(&repository, reporter)?)?;
        }
        Command::Journal { repository, limit } => {
            inspection::print_journal(&open_repository_with_limit(&repository, limit, reporter)?)?;
        }
        Command::Archives { repository } => {
            inspection::print_archives(&open_repository(&repository, reporter)?)?;
        }
        Command::Segments { repository } => {
            inspection::print_segments(&open_repository(&repository, reporter)?)?;
        }
        Command::Segment {
            repository,
            identifier,
            hex,
        } => {
            let segment_identifier = identifier.to_lowercase().parse()?;
            let repository = open_repository(&repository, reporter)?;
            if hex {
                tooling_display::print_segment_dump(&repository, segment_identifier)?;
            } else {
                inspection::print_segment(&repository, segment_identifier)?;
            }
        }
        Command::Debug {
            repository,
            archives,
        } => {
            tooling_display::print_archive_debug(
                &open_repository(&repository, reporter)?,
                &archives,
            )?;
        }
        Command::Checkpoints { repository } => {
            inspection::print_checkpoints(&head::open_content(
                &repository,
                &mut reporter.clone(),
            )?)?;
        }
        Command::Query {
            language,
            no_literals,
            limit,
            offset,
            bindings,
            format,
            max_row_bytes,
            data_store,
            repository,
            statement,
        } => {
            return query::run_query(query::QueryCommandLine {
                repository,
                statement,
                language: language.language(),
                no_literals,
                limit,
                offset,
                bindings,
                format: format.output_format(),
                max_row_bytes,
                data_store,
            });
        }
        other => return run_export_command(other, reporter),
    }
    Ok(ExitCode::SUCCESS)
}

/// The read-only commands that verify, digest, or compare revisions.
pub(crate) fn run_diagnostic_command(
    command: Command,
    reporter: &Reporter,
) -> froe::Result<ExitCode> {
    match command {
        Command::Check {
            repository,
            paths,
            binaries,
            data_store,
            revisions,
            strict,
        } => {
            if !tooling_display::print_check(
                &repository,
                &paths,
                binaries,
                data_store.as_deref(),
                revisions,
                strict,
                reporter,
            )? {
                return Ok(ExitCode::FAILURE);
            }
        }
        Command::Index { action } => return run_index(action, reporter),
        Command::Digest {
            repository,
            output,
            baseline,
            head,
            exclude_subtrees,
            exclude_property_prefixes,
        } => {
            if !tooling_display::print_digest(
                &repository,
                output.as_deref(),
                baseline.as_deref(),
                &head,
                &exclude_subtrees,
                &exclude_property_prefixes,
            )? {
                return Ok(ExitCode::FAILURE);
            }
        }
        Command::Difference {
            repository,
            before,
            after,
            path,
            strict,
        } => {
            tooling_display::print_difference(
                &repository,
                &before,
                &after,
                &path,
                strict,
                reporter,
            )?;
        }
        Command::History {
            repository,
            path,
            super_root,
        } => {
            use froe::tooling::history::HistoryRoot;
            let root = if super_root {
                HistoryRoot::SuperRoot
            } else {
                HistoryRoot::Content
            };
            tooling_display::print_history(&repository, &path, root, reporter)?;
        }
        Command::SearchNodes {
            repository,
            has_properties,
            has_children,
            values,
            limit,
        } => {
            let mut property_values = Vec::with_capacity(values.len());
            for value in &values {
                match parse_value_predicate(value) {
                    Ok(pair) => property_values.push(pair),
                    Err(message) => {
                        eprintln!("froe: {message}");
                        return Ok(ExitCode::FAILURE);
                    }
                }
            }
            tooling_display::print_search(
                &repository,
                &has_properties,
                &has_children,
                &property_values,
                limit,
                reporter,
            )?;
        }
        other => return run_compaction_command(other, reporter),
    }
    Ok(ExitCode::SUCCESS)
}

/// `froe compact`, the one maintenance command.
pub(crate) fn run_compaction_command(
    command: Command,
    reporter: &Reporter,
) -> froe::Result<ExitCode> {
    match command {
        Command::Compact {
            repository,
            tail,
            always_copy,
            skip_purging_orphaned_version_histories,
            purged_history_minimum_age_days,
            dry_run,
            yes,
            skip_repairing_archive_indexes,
            keep_expired_checkpoints,
            remove_unreferenced_checkpoints,
            skip_removing_recovery_backups,
            backup_minimum_age_days,
            backup_keep_latest,
            purge_orphaned_version_histories,
            repair_archive_indexes,
            archive_rewrite_policy,
        } => {
            let command_line = compaction::CompactionCommandLine {
                tail,
                always_copy,
                dry_run,
                assume_yes: yes,
                skip_purging_orphaned_version_histories,
                purge_preauthorized: purge_orphaned_version_histories,
                purged_history_minimum_age_days,
                skip_repairing_archive_indexes,
                repair_preauthorized: repair_archive_indexes,
                skip_removing_recovery_backups,
                backup_minimum_age_days,
                backup_keep_latest,
                keep_expired_checkpoints,
                remove_unreferenced_checkpoints,
                oak_savings_gate: archive_rewrite_policy
                    == ArchiveRewritePolicyArgument::OakSavingsGate,
            };
            if !compaction::run_compact(&repository, &command_line, reporter)? {
                return Ok(ExitCode::FAILURE);
            }
        }
        other => return run_mutating_command(other, reporter),
    }
    Ok(ExitCode::SUCCESS)
}

/// The remaining commands that take the lock and change the store.
pub(crate) fn run_mutating_command(
    command: Command,
    reporter: &Reporter,
) -> froe::Result<ExitCode> {
    match command {
        Command::Backup {
            source,
            target,
            allow_older_head,
            yes,
        } => {
            if !mutation::run_backup(
                &source,
                &target,
                mutation::source_head_policy(allow_older_head),
                Confirmation::from_assume_yes_flag(yes),
                reporter,
            )? {
                return Ok(ExitCode::FAILURE);
            }
        }
        Command::Restore {
            backup,
            target,
            allow_older_head,
            yes,
        } => {
            if !mutation::run_restore(
                &backup,
                &target,
                mutation::source_head_policy(allow_older_head),
                Confirmation::from_assume_yes_flag(yes),
                reporter,
            )? {
                return Ok(ExitCode::FAILURE);
            }
        }
        Command::RecoverJournal { repository, yes } => {
            if !mutation::run_recover_journal(
                &repository,
                Confirmation::from_assume_yes_flag(yes),
                reporter,
            )? {
                return Ok(ExitCode::FAILURE);
            }
        }
        Command::Checkpoint { action } => {
            if !run_checkpoint(action, reporter)? {
                return Ok(ExitCode::FAILURE);
            }
        }
        // Unreachable: every dispatcher above delegates here only after
        // excluding the commands it handles itself.
        other => unreachable!("{other:?} is not a mutating command"),
    }
    Ok(ExitCode::SUCCESS)
}

/// Dispatches an index subcommand.
///
/// Read-only throughout, exactly like `froe summary`: the repository lock is
/// never taken, no manifest is written, and no file is created — except the
/// one `definitions --output` names, which is created outside the store or
/// refused.
fn run_index(action: IndexAction, reporter: &Reporter) -> froe::Result<ExitCode> {
    let repository_path = action.repository().to_path_buf();
    // The reindex takes the lock and writes, so it must not go through the
    // read-only open every other `index` subcommand shares.
    if let IndexAction::Reindex {
        indexes,
        dry_run,
        yes,
        work_directory,
        from_head,
        sort_budget_mebibytes,
        binary_text,
        pre_extracted_text_directory,
        data_store,
        ..
    } = action
    {
        let command_line = index_reindex::ReindexCommandLine {
            indexes,
            dry_run,
            assume_yes: yes,
            work_directory,
            from_head,
            sort_budget_mebibytes,
            binary_text,
            pre_extracted_text_directory,
            data_store: data_store.options(),
        };
        return if index_reindex::run_reindex(&repository_path, &command_line, reporter)? {
            Ok(ExitCode::SUCCESS)
        } else {
            Ok(ExitCode::FAILURE)
        };
    }
    // The import takes the lock and writes, so it must not go through the
    // read-only open either.
    if let IndexAction::Import {
        input,
        indexes,
        dry_run,
        yes,
        data_store,
        ..
    } = action
    {
        let command_line = index_import::ImportCommandLine {
            input,
            indexes,
            dry_run,
            assume_yes: yes,
            data_store: data_store.options(),
        };
        return if index_import::run_import(&repository_path, &command_line, reporter)? {
            Ok(ExitCode::SUCCESS)
        } else {
            Ok(ExitCode::FAILURE)
        };
    }
    let repository = open_repository(&repository_path, reporter)?;
    match action {
        IndexAction::List { indexes, .. } => {
            index_display::print_index_list(&repository, &indexes, reporter)?;
        }
        IndexAction::Definitions {
            output, indexes, ..
        } => {
            index_display::print_index_definitions(
                &repository,
                &repository_path,
                output.as_deref(),
                &indexes,
                reporter,
            )?;
        }
        IndexAction::Check { indexes, .. } => {
            let outcome = index_display::check_indexes(&repository, &indexes, reporter)?;
            return Ok(ExitCode::from(outcome.exit_code()));
        }
        IndexAction::Dump {
            output, indexes, ..
        } => {
            index_display::print_index_dump(
                &repository,
                &repository_path,
                &output,
                &indexes,
                reporter,
            )?;
        }
        IndexAction::Reindex { .. } | IndexAction::Import { .. } => {
            unreachable!("handled above, before the read-only open")
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Dispatches a checkpoint subcommand. Returns whether it succeeded.
pub(crate) fn run_checkpoint(action: CheckpointAction, reporter: &Reporter) -> froe::Result<bool> {
    match action {
        CheckpointAction::List { repository } => {
            // Read-only, exactly like `froe checkpoints`: listing must
            // never take the lock or touch the manifest.
            inspection::print_checkpoints(&head::open_content(
                &repository,
                &mut reporter.clone(),
            )?)?;
            Ok(true)
        }
        CheckpointAction::Create {
            repository,
            lifetime_milliseconds,
            write,
        } => mutation::run_checkpoint_create(&repository, lifetime_milliseconds, write, reporter),
        CheckpointAction::Remove {
            repository,
            name,
            write,
        } => mutation::run_checkpoint_remove(
            &repository,
            &CheckpointRemoval::Named(name),
            write,
            reporter,
        ),
        CheckpointAction::RemoveAll { repository, write } => {
            mutation::run_checkpoint_remove(&repository, &CheckpointRemoval::All, write, reporter)
        }
        CheckpointAction::RemoveUnreferenced { repository, write } => {
            mutation::run_checkpoint_remove(
                &repository,
                &CheckpointRemoval::Unreferenced,
                write,
                reporter,
            )
        }
    }
}
