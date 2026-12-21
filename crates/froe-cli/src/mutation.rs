//! The mutating commands other than compaction — backup, restore, journal
//! recovery, and checkpoint management — and the question-asking
//! primitives every mutating command shares.
//!
//! Every one of these takes the exclusive repository lock, so it can never
//! run against a live AEM instance. Because they change the store on disk,
//! each requires explicit confirmation — an affirmative line from standard
//! input (including a pipe) or the `--yes` flag — before proceeding.

mod report;
pub(crate) use report::{Report, diagnostic};

use std::io::Write;
use std::path::Path;

use froe::content::node::NodeState;
use froe::recover_journal_with_progress;
use froe::writer::backup::{BackupOutcome, CopySource, SourceHeadPolicy};
use froe::writer::commit::{
    CheckpointCreationPlan, async_checkpoint_references, create_checkpoint_from_plan,
    release_checkpoint, remove_all_checkpoints, remove_unreferenced_checkpoints,
};
use froe::writer::store_writer::WritableRepository;

use crate::head::warn_if_incomplete;
use crate::progress::Reporter;

/// Whether a mutating command asks the operator before it writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Confirmation {
    /// Prompt on standard error and abort unless standard input answers yes.
    Ask,
    /// Proceed without prompting, as `--yes` requests.
    AssumeYes,
}

impl Confirmation {
    /// Maps the parsed `--yes` flag, the one place a bare flag becomes a
    /// confirmation, so no command below this boundary takes one.
    pub(crate) fn from_assume_yes_flag(assume_yes: bool) -> Self {
        if assume_yes {
            Self::AssumeYes
        } else {
            Self::Ask
        }
    }
}

/// What the operator answered at a yes/no question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PromptAnswer {
    /// An affirmative answer.
    Yes,
    /// Any other answer — the conventional default.
    No,
    /// No answer was available at all: standard input is closed or
    /// unreadable. Callers distinguish this from an explicit no so they can
    /// point at `--yes` instead of implying the operator declined.
    NoAnswer,
}

/// Asks a yes/no question on standard error and reads the answer from
/// standard input, whether it is a terminal or a pipe. Only `y`, `Y`,
/// `yes`, or `YES` (after trimming whitespace) authorizes the action.
///
/// The question is written with the reporter suspended, so a live progress
/// line is erased first and nothing is drawn over it while the operator is
/// answering. `--silent` never hides a question: it is about a change to
/// the repository, not a progress report.
pub(crate) fn ask(question: &str, reporter: &Reporter) -> PromptAnswer {
    reporter.while_suspended(|| {
        let _ = std::io::stdout().flush();
        eprint!("froe: {question} [y/N] ");
        let _ = std::io::stderr().flush();
        let mut answer = String::new();
        match std::io::stdin().read_line(&mut answer) {
            Err(_) | Ok(0) => PromptAnswer::NoAnswer,
            Ok(_) => {
                if matches!(answer.trim(), "y" | "Y" | "yes" | "YES") {
                    PromptAnswer::Yes
                } else {
                    PromptAnswer::No
                }
            }
        }
    })
}

/// Asks for confirmation before a mutating operation, unless `--yes`
/// already answered it.
pub(crate) fn confirm(
    action: &str,
    confirmation: Confirmation,
    reporter: &Reporter,
) -> PromptAnswer {
    if confirmation == Confirmation::AssumeYes {
        return PromptAnswer::Yes;
    }
    ask(
        &format!("{action} — this modifies the repository. Continue?"),
        reporter,
    )
}

/// Reports a declined or unanswerable confirmation. An explicit no is
/// simply stated; an absent answer names the flag that supplies one, so a
/// scripted run learns what it was missing rather than what it never did.
pub(crate) fn report_cancelled(operation: &str, answer: PromptAnswer) {
    eprintln!("froe: {operation} cancelled");
    if answer == PromptAnswer::NoAnswer {
        eprintln!(
            "froe: no confirmation was available on standard input; rerun with --yes to proceed \
             without one"
        );
    }
}

/// Translate the CLI opt-in once, before opening a copy or export source.
pub(crate) fn source_head_policy(allow_older_head: bool) -> SourceHeadPolicy {
    if allow_older_head {
        SourceHeadPolicy::AllowOlder
    } else {
        SourceHeadPolicy::RequireNewest
    }
}

fn permit_copy(snapshot: &CopySource, policy: SourceHeadPolicy, operation: &str) -> bool {
    let repository = snapshot.repository();
    if repository.has_complete_journal_tip() {
        return true;
    }
    warn_if_incomplete(repository);
    if policy == SourceHeadPolicy::RequireNewest {
        eprintln!(
            "froe: {operation} refused. Use --allow-older-head to accept the selected revision."
        );
        return false;
    }
    true
}

/// `froe backup`: copy the source repository's head into a target.
pub(crate) fn run_backup(
    source: &Path,
    target: &Path,
    policy: SourceHeadPolicy,
    confirmation: Confirmation,
    reporter: &Reporter,
) -> froe::Result<bool> {
    let mut snapshot = CopySource::open_with_journal_limit(source, 0, &mut reporter.clone())?;
    if !permit_copy(&snapshot, policy, "backup") {
        return Ok(false);
    }
    if confirmation == Confirmation::Ask {
        snapshot.guard_target(target, &mut reporter.clone())?;
    }
    let revision = &snapshot.repository().head_journal_entry().revision_text;
    let answer = confirm(
        &format!(
            "about to back up {} (revision {revision}) into {}",
            crate::output::sanitize_terminal_path(source),
            crate::output::sanitize_terminal_path(target)
        ),
        confirmation,
        reporter,
    );
    if answer != PromptAnswer::Yes {
        report_cancelled("backup", answer);
        return Ok(false);
    }
    let status = match snapshot.backup_to_with_outcome(target, policy, &mut reporter.clone())? {
        BackupOutcome::Copied => "backup complete",
        BackupOutcome::Unchanged => "backup verified, already current",
    };
    reporter.finish();
    let mut report = Report::Completed(format!("{status} (source revision {revision})"));
    report.line(format_args!(
        "{status}: {} -> {} (source revision {revision})",
        crate::output::sanitize_terminal_path(source),
        crate::output::sanitize_terminal_path(target)
    ));
    Ok(true)
}

/// `froe restore`: copy a backup's head into a new or existing store.
pub(crate) fn run_restore(
    backup_directory: &Path,
    target: &Path,
    policy: SourceHeadPolicy,
    confirmation: Confirmation,
    reporter: &Reporter,
) -> froe::Result<bool> {
    let mut snapshot =
        CopySource::open_with_journal_limit(backup_directory, 0, &mut reporter.clone())?;
    if !permit_copy(&snapshot, policy, "restore") {
        return Ok(false);
    }
    if confirmation == Confirmation::Ask {
        snapshot.guard_target(target, &mut reporter.clone())?;
    }
    let revision = &snapshot.repository().head_journal_entry().revision_text;
    let answer = confirm(
        &format!(
            "about to restore {} (revision {revision}) into {} (overwriting its head)",
            crate::output::sanitize_terminal_path(backup_directory),
            crate::output::sanitize_terminal_path(target)
        ),
        confirmation,
        reporter,
    );
    if answer != PromptAnswer::Yes {
        report_cancelled("restore", answer);
        return Ok(false);
    }
    snapshot.restore_to_with_progress(target, policy, &mut reporter.clone())?;
    reporter.finish();
    let mut report = Report::Completed(format!("restore complete (source revision {revision})"));
    report.line(format_args!(
        "restore complete: {} -> {} (source revision {revision})",
        crate::output::sanitize_terminal_path(backup_directory),
        crate::output::sanitize_terminal_path(target)
    ));
    Ok(true)
}

/// `froe recover-journal`: rebuild journal.log from the segments.
pub(crate) fn run_recover_journal(
    repository: &Path,
    confirmation: Confirmation,
    reporter: &Reporter,
) -> froe::Result<bool> {
    let answer = confirm(
        &format!(
            "about to rebuild the journal of {}",
            crate::output::sanitize_terminal_path(repository)
        ),
        confirmation,
        reporter,
    );
    if answer != PromptAnswer::Yes {
        report_cancelled("recovery", answer);
        return Ok(false);
    }
    let outcome = recover_journal_with_progress(repository, &mut reporter.clone())?;
    reporter.finish();
    let mut report = Report::Completed(format!("journal recovered at {}", outcome.recovered_head));
    report.line(format_args!(
        "recovered head {} from {} candidates",
        outcome.recovered_head, outcome.candidates_examined
    ));
    if let Some(backup_path) = outcome.previous_journal_backup {
        report.line(format_args!(
            "previous journal backed up at {}",
            crate::output::sanitize_terminal_path(&backup_path)
        ));
    }
    Ok(true)
}

/// Bind interactive approval to the displayed revision without holding a
/// write lock during the prompt. Only explicit `--allow-older-head` may bypass
/// the independent journal-tip check under the lock.
fn checkpoint_writer<Preview>(
    repository: &Path,
    removal: Option<&CheckpointRemoval>,
    write: crate::command_line::CheckpointWrite,
    reporter: &Reporter,
    preview: impl FnOnce(&NodeState<'_>) -> froe::Result<Preview>,
) -> froe::Result<Option<(WritableRepository, Preview)>> {
    let mut observer = reporter.clone();
    if write.yes && !write.allow_older_head {
        let store = WritableRepository::open_existing_with_progress(repository, &mut observer)?;
        let plan = reporter.while_suspended(|| preview(&store.head_node()))?;
        return Ok(Some((store, plan)));
    }
    let snapshot = froe::Repository::open_regular_with_journal_limit(repository, 0, &mut observer)?;
    warn_if_incomplete(&snapshot);
    if !snapshot.has_complete_journal_tip() && !write.allow_older_head {
        return Err(froe::Error::InvalidFormat {
            details: format!(
                "refusing checkpoint changes from head {} because the journal tip is unresolved or incomplete. Inspect the journal before using --allow-older-head",
                snapshot.head_journal_entry().revision_text
            ),
        });
    }
    let head = snapshot.head_record_identifier();
    let plan = reporter.while_suspended(|| preview(&snapshot.head()))?;
    let question = if write.yes {
        None
    } else {
        let action = match removal {
            None => "create a checkpoint in".to_owned(),
            Some(CheckpointRemoval::Named(name)) => {
                format!(
                    "remove checkpoint {} from",
                    crate::output::quote_terminal_text(name)
                )
            }
            Some(CheckpointRemoval::All) => {
                let count = match snapshot.head().child_node("checkpoints")? {
                    Some(container) => container.child_node_count()?,
                    None => 0,
                };
                format!(
                    "remove every checkpoint ({} total) from",
                    froe::format_count(count)
                )
            }
            Some(CheckpointRemoval::Unreferenced) => {
                let count =
                    froe::writer::commit::unreferenced_checkpoint_names(&snapshot.head())?.len();
                format!(
                    "remove {} from",
                    crate::output::count_noun(
                        count as u64,
                        "unreferenced checkpoint",
                        "unreferenced checkpoints"
                    )
                )
            }
        };
        Some(format!(
            "about to {action} {} (revision {})",
            crate::output::sanitize_terminal_path(repository),
            snapshot.head_journal_entry().revision_text
        ))
    };
    drop(snapshot);
    if let Some(question) = question {
        let answer = confirm(&question, Confirmation::Ask, reporter);
        if answer != PromptAnswer::Yes {
            report_cancelled(
                if removal.is_some() {
                    "checkpoint removal"
                } else {
                    "checkpoint creation"
                },
                answer,
            );
            return Ok(None);
        }
    }
    if write.allow_older_head {
        WritableRepository::open_existing_at_with_progress(repository, head, &mut observer)
    } else {
        WritableRepository::open_current_at_with_progress(repository, head, &mut observer)
    }
    .map(|store| Some((store, plan)))
}

fn preview_creation(head: &NodeState<'_>) -> froe::Result<CheckpointCreationPlan> {
    let plan = CheckpointCreationPlan::new(head)?;
    for candidate in plan.cleanup() {
        let name = crate::output::quote_terminal_text(&candidate.name);
        let reason = if candidate.expires_milliseconds.is_some() {
            "expired"
        } else {
            "missing or malformed timestamp"
        };
        if candidate.references.is_empty() {
            diagnostic(format_args!(
                "froe: checkpoint creation will remove checkpoint {name} ({reason})"
            ));
        }
        for property in &candidate.references {
            diagnostic(format_args!(
                "froe: keeping checkpoint {name} ({reason}) because {} references it",
                crate::output::quote_terminal_text(&format!("/:async/{property}"))
            ));
        }
    }
    Ok(plan)
}

fn warn_about_referenced_removals(
    head: &NodeState<'_>,
    target: &CheckpointRemoval,
) -> froe::Result<()> {
    if matches!(target, CheckpointRemoval::Unreferenced) {
        return Ok(());
    }
    let Some(container) = head.child_node("checkpoints")? else {
        return Ok(());
    };
    for (name, properties) in async_checkpoint_references(head)? {
        if matches!(target, CheckpointRemoval::Named(requested) if requested != &name)
            || container.child_node(&name)?.is_none()
        {
            continue;
        }
        for property in properties {
            diagnostic(format_args!(
                "froe: warning: removing checkpoint {} will leave a dangling reference at {}",
                crate::output::quote_terminal_text(&name),
                crate::output::quote_terminal_text(&format!("/:async/{property}"))
            ));
        }
    }
    Ok(())
}

/// `froe checkpoint create`: create a checkpoint.
pub(crate) fn run_checkpoint_create(
    repository: &Path,
    lifetime_milliseconds: i64,
    write: crate::command_line::CheckpointWrite,
    reporter: &Reporter,
) -> froe::Result<bool> {
    if lifetime_milliseconds <= 0 {
        return Err(froe::Error::InvalidFormat {
            details: "checkpoint lifetime must be positive".to_owned(),
        });
    }
    let Some((store, plan)) =
        checkpoint_writer(repository, None, write, reporter, preview_creation)?
    else {
        return Ok(false);
    };
    let head_before = store.head();
    let name = create_checkpoint_from_plan(&store, lifetime_milliseconds, &[], plan)?;
    let name = crate::output::sanitize_terminal_text(&name);
    finish_checkpoint(store, head_before, format!("created checkpoint {name}"))
}

/// `froe checkpoint remove`: remove a checkpoint by name, all, or
/// unreferenced ones.
pub(crate) fn run_checkpoint_remove(
    repository: &Path,
    target: &CheckpointRemoval,
    write: crate::command_line::CheckpointWrite,
    reporter: &Reporter,
) -> froe::Result<bool> {
    let Some((store, ())) = checkpoint_writer(repository, Some(target), write, reporter, |head| {
        warn_about_referenced_removals(head, target)
    })?
    else {
        return Ok(false);
    };
    let head_before = store.head();
    let result = match target {
        CheckpointRemoval::Named(name) => {
            let removed = release_checkpoint(&store, name)?;
            let name = crate::output::quote_terminal_text(name);
            if removed {
                format!("removed checkpoint {name}")
            } else {
                format!("no checkpoint named {name}")
            }
        }
        CheckpointRemoval::All => {
            let removed = remove_all_checkpoints(&store)?;
            format!("removed {removed} checkpoints")
        }
        CheckpointRemoval::Unreferenced => {
            let removed = remove_unreferenced_checkpoints(&store)?;
            format!("removed {removed} unreferenced checkpoints")
        }
    };
    finish_checkpoint(store, head_before, result)
}

/// A checkpoint change has already synced the journal. A no-op removal
/// leaves the head unchanged and must not claim a commit on a close error.
fn finish_checkpoint(
    store: WritableRepository,
    head_before: froe::RecordIdentifier,
    result: String,
) -> froe::Result<bool> {
    let head_after = store.head();
    if let Err(source) = store.close() {
        if head_before == head_after {
            return Err(source);
        }
        return Err(froe::Error::CommittedButCloseFailed {
            change: Box::new(froe::error::CommittedChange {
                head_before: Some(head_before),
                head_after,
                receipt: result,
            }),
            source: Box::new(source),
        });
    }
    let mut report = Report::Completed(format!("{result} at {head_after}"));
    report.line(format_args!("{result}"));
    Ok(true)
}

/// Which checkpoints a removal targets.
pub(crate) enum CheckpointRemoval {
    /// One checkpoint by name.
    Named(String),
    /// Every checkpoint.
    All,
    /// Checkpoints not referenced by the asynchronous indexer.
    Unreferenced,
}
