//! `froe index reindex`: rebuilding flagged indexes offline.
//!
//! The flow is `froe compact`'s, step for step. `--dry-run` plans read-only
//! without the lock and prints what a run would do. Otherwise the command
//! prepares under the lock, prints the plan, asks while still holding the
//! lock, applies, and prints a summary built from the outcome rather than
//! from the plan — so what the operator reads afterwards is what happened,
//! not what was intended.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use froe::index::lucene::documents::binaries::{
    BinaryTextFallback, BinaryTextPolicy, OakExtraction, StoreBlobs,
};
use froe::writer::index::selection::IndexingState;
use froe::writer::index::{
    DefinitionReport, PreparedReindex, ReindexAction, ReindexOptions, ReindexOutcome, ReindexPlan,
    WorkDirectory, plan_reindex_with_progress,
};

use crate::mutation::{Confirmation, PromptAnswer, confirm, report_cancelled};
use crate::output::{count_noun, sanitize_terminal_path, sanitize_terminal_text};
use crate::progress::Reporter;

/// One mebibyte, for the `--sort-budget-mebibytes` conversion.
const BYTES_PER_MEBIBYTE: usize = 1024 * 1024;

/// The parsed command line, one field per flag.
pub(crate) struct ReindexCommandLine {
    pub(crate) indexes: Vec<String>,
    pub(crate) dry_run: bool,
    pub(crate) assume_yes: bool,
    pub(crate) work_directory: Option<PathBuf>,
    pub(crate) from_head: bool,
    pub(crate) sort_budget_mebibytes: Option<usize>,
    /// `--binary-text`, without which no Lucene definition is rebuilt.
    pub(crate) binary_text: Option<crate::command_line::index::BinaryTextChoice>,
    /// `--pre-extracted-text-directory`, consulted before the fallback.
    pub(crate) pre_extracted_text_directory: Option<PathBuf>,
    /// `--data-store` and its two settings.
    pub(crate) data_store: Option<froe::writer::content_edit::DataStoreOptions>,
}

impl ReindexCommandLine {
    /// The library options this command line asks for.
    fn options(&self) -> ReindexOptions {
        let mut options = ReindexOptions::new()
            .with_indexes(self.indexes.clone())
            .with_from_head(self.from_head);
        if let Some(directory) = &self.work_directory {
            options = options.with_work_directory(WorkDirectory::OperatorNamed(directory.clone()));
        }
        if let Some(mebibytes) = self.sort_budget_mebibytes {
            options =
                options.with_sort_budget_bytes(mebibytes.saturating_mul(BYTES_PER_MEBIBYTE).max(1));
        }
        if let Some(choice) = self.binary_text {
            let fallback = match choice {
                crate::command_line::index::BinaryTextChoice::Marker => BinaryTextFallback::Marker,
                crate::command_line::index::BinaryTextChoice::Skip
                | crate::command_line::index::BinaryTextChoice::Oak => BinaryTextFallback::Skip,
            };
            let mut policy = BinaryTextPolicy::new(fallback);
            if choice == crate::command_line::index::BinaryTextChoice::Oak {
                policy = policy.with_extraction(OakExtraction {
                    image: None,
                    runtime: std::sync::Arc::default(),
                    reader: std::sync::Arc::new(StoreBlobs::default()),
                    reindex: true,
                });
            }
            if let Some(directory) = &self.pre_extracted_text_directory {
                policy = policy.with_pre_extracted_text_directory(directory.clone());
            }
            options = options.with_binary_text_policy(policy);
        }
        if let Some(data_store) = &self.data_store {
            options = options.with_data_store(data_store.clone());
        }
        options
    }
}

/// Runs the command. Returns whether it succeeded.
pub(crate) fn run_reindex(
    repository: &Path,
    command: &ReindexCommandLine,
    reporter: &Reporter,
) -> froe::Result<bool> {
    reporter.status(
        "note: the repository must be offline — no Oak instance may be running against it, and \
         the run holds the repository lock from planning through publication",
    );
    let confirmation = Confirmation::from_assume_yes_flag(command.assume_yes);
    if let Some(directory) = &command.pre_extracted_text_directory
        && !directory.is_dir()
    {
        // The store is read with `read_to_string(...).ok()`, so a
        // directory that is not there covers no blob and every binary
        // falls back to `--binary-text` — an index identical to the one
        // the run would have built without the flag, reported with a plan
        // line naming a directory that was never read. A mistyped path
        // has to be a refusal, because nothing downstream can tell it
        // from a store that was consulted and held nothing.
        eprintln!(
            "froe: --pre-extracted-text-directory {} is not a directory; a store that \
             cannot be read covers no binary, and nothing in the run would say so",
            crate::output::sanitize_terminal_path(directory)
        );
        return Ok(false);
    }
    let options = command.options();

    if command.dry_run {
        let preview = plan_reindex_with_progress(repository, &options, &mut reporter.clone())?;
        // The plan is the operator's evidence: end every report before a
        // single line of it is written.
        reporter.finish();
        print_plan(&preview);
        println!("dry-run: repository was not modified");
        return Ok(true);
    }

    let prepared =
        PreparedReindex::prepare_with_progress(repository, options, &mut reporter.clone())?;
    reporter.finish();
    print_plan(prepared.plan());
    if prepared.plan().is_empty() {
        println!("nothing to do");
        return Ok(true);
    }

    let answer = confirm(
        &format!(
            "about to {} in {}",
            describe_the_work(prepared.plan()),
            crate::output::sanitize_terminal_path(&prepared.plan().directory)
        ),
        confirmation,
        reporter,
    );
    if answer != PromptAnswer::Yes {
        report_cancelled("reindex", answer);
        return Ok(false);
    }

    let directory = prepared.plan().directory.clone();
    let outcome = prepared.apply_with_progress(&mut reporter.clone())?;
    reporter.finish();
    print_summary(
        &outcome,
        command.binary_text == Some(crate::command_line::index::BinaryTextChoice::Oak),
    );
    if outcome.moved_the_head() {
        report_pinning_checkpoints(&directory);
    }
    Ok(true)
}

/// Names the checkpoints that keep the replaced index records live.
///
/// The help text promises this, and it is the one thing about a reindex an
/// operator cannot work out afterwards: the old records are unreachable
/// from the head but not yet garbage, and these are the reason. Read from
/// the reopened store, so a failure to read them is reported rather than
/// failing a run that has already succeeded.
fn report_pinning_checkpoints(directory: &Path) {
    let names = match froe::Repository::open(directory).and_then(|repository| {
        repository.checkpoints().map(|checkpoints| {
            checkpoints
                .into_iter()
                .map(|(name, _)| name)
                .collect::<Vec<_>>()
        })
    }) {
        Ok(names) => names,
        Err(error) => {
            eprintln!(
                "froe: could not list the checkpoints that pin the replaced records: {}",
                sanitize_terminal_text(&error.to_string())
            );
            return;
        }
    };
    if names.is_empty() {
        println!(
            "no checkpoint pins the replaced index records; the next `froe compact` reclaims them"
        );
        return;
    }
    let formatted_names = names
        .iter()
        .map(|name| sanitize_terminal_text(name))
        .collect::<Vec<_>>()
        .join(", ");
    println!(
        "the replaced index records stay live through {}: {}. They are reclaimed only by a \
         `froe compact` run after those are released.",
        count_noun(names.len() as u64, "checkpoint", "checkpoints"),
        formatted_names,
    );
}

/// What the run is about to do, for the prompt that authorizes taking the
/// lock and moving the head.
///
/// A reset is named separately from a rebuild because it *removes* an
/// index's data and leaves the rebuild to Oak's own next cycle: an
/// operator answering this prompt is authorizing a deletion, and the two
/// read differently. Counting rebuilds alone would tell a Lucene-only or
/// reset-only run that it is about to rebuild `0 indexes`.
fn describe_the_work(plan: &ReindexPlan) -> String {
    let rebuilt = plan.rebuild_count() + plan.lucene_rebuild_count();
    let discarded = plan.reset_count();
    let rebuilding = format!("rebuild {}", count_noun(rebuilt as u64, "index", "indexes"));
    let resetting = format!("reset {}", count_noun(discarded as u64, "index", "indexes"));
    match (rebuilt, discarded) {
        (0, 0) => "run".to_owned(),
        (_, 0) => rebuilding,
        (0, _) => resetting,
        _ => format!("{rebuilding} and {resetting}"),
    }
}

/// Prints the plan: one line per definition, then the warnings and the work
/// directory the run will spill into.
fn print_plan(plan: &ReindexPlan) {
    println!(
        "reindex plan for {}",
        sanitize_terminal_path(&plan.directory)
    );
    for action in &plan.actions {
        println!("  {}", render_action(action));
    }
    if plan.actions.is_empty() {
        println!("  (no definition is flagged for reindex)");
    }
    for warning in &plan.warnings {
        println!(
            "  warning: {}",
            sanitize_terminal_text(&warning.to_string())
        );
    }
    // A **proxy**, and the word is deliberate: for a Lucene definition it
    // rests on two byte totals a counting walk can produce without
    // analyzing anything, and `docs/index.md` §5.3 records the basis.
    println!(
        "  work directory {} ({} as a proxy for one definition's spill)",
        sanitize_terminal_path(&plan.work_directory),
        froe::format_byte_size(plan.work_directory_estimate_bytes),
    );
    if !plan.is_empty() {
        println!(
            "  the index records this run replaces stay live through every checkpoint that \
             references them, and are reclaimed only by a later `froe compact`"
        );
    }
}

/// One plan line.
fn render_action(action: &ReindexAction) -> String {
    match action {
        ReindexAction::Rebuild {
            path,
            state,
            entries,
            entry_bytes,
        } => {
            let mut line = format!(
                "rebuild {} from {}",
                sanitize_terminal_text(path),
                render_state(state)
            );
            let _ = write!(
                line,
                ": {}, {} to sort",
                count_noun(*entries, "entry", "entries"),
                froe::format_byte_size(*entry_bytes),
            );
            line
        }
        ReindexAction::RebuildLucene {
            path,
            state,
            rules,
            documents,
            stored_bytes,
            indexed_bytes,
            binary_text_policy,
        } => {
            let mut line = format!(
                "rebuild {} from {}",
                sanitize_terminal_text(path),
                render_state(state)
            );
            let _ = write!(
                line,
                ": {}, {}, {} stored and {} indexed, binary text {binary_text_policy}",
                count_noun(*rules as u64, "indexing rule", "indexing rules"),
                count_noun(*documents, "document", "documents"),
                froe::format_byte_size(*stored_bytes),
                froe::format_byte_size(*indexed_bytes),
            );
            line
        }
        ReindexAction::Reset {
            path,
            lane,
            hidden_children,
        } => {
            let children = if hidden_children.is_empty() {
                "nothing".to_owned()
            } else {
                hidden_children
                    .iter()
                    .map(|child| sanitize_terminal_text(child))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            format!(
                "reset {}: lane {} cannot be resolved, so {children} removed for Oak's own \
                 replay to rebuild",
                sanitize_terminal_text(path),
                sanitize_terminal_text(lane),
            )
        }
        ReindexAction::NothingToDo { path, reason } => {
            format!(
                "nothing to do for {}: {}",
                sanitize_terminal_text(path),
                sanitize_terminal_text(&reason.to_string())
            )
        }
        // `ReindexAction` is `#[non_exhaustive]`: a later froe writes
        // variants this one cannot name, and saying so beats saying nothing.
        other => format!(
            "{}: an action this froe version cannot describe",
            sanitize_terminal_text(other.path())
        ),
    }
}

/// Which state a rebuild reads.
fn render_state(state: &IndexingState) -> String {
    match state {
        IndexingState::Head => "the head".to_owned(),
        IndexingState::LaneCheckpoint { lane, checkpoint } => {
            format!(
                "lane {}'s checkpoint {}",
                sanitize_terminal_text(lane),
                sanitize_terminal_text(checkpoint)
            )
        }
        IndexingState::ResetForReplay { lane } => {
            format!(
                "lane {}, which cannot be resolved",
                sanitize_terminal_text(lane)
            )
        }
    }
}

/// Prints what the run actually did.
fn print_summary(outcome: &ReindexOutcome, extracted: bool) {
    let mut rebuilt = 0u64;
    let mut reset = 0u64;
    let mut nothing = 0u64;
    let mut rebuilt_a_lucene_index = false;
    for (path, report) in &outcome.definitions {
        let sanitized_path = sanitize_terminal_text(path);
        match report {
            DefinitionReport::Rebuilt {
                entries,
                distinct_keys,
                nodes_written,
            } => {
                rebuilt += 1;
                println!(
                    "  {sanitized_path}: {}, {}, {}",
                    count_noun(*entries, "entry", "entries"),
                    count_noun(*distinct_keys, "distinct key", "distinct keys"),
                    count_noun(*nodes_written, "index node", "index nodes"),
                );
            }
            DefinitionReport::RebuiltIndex {
                documents,
                nodes_visited,
                files,
                segment_bytes,
            } => {
                rebuilt += 1;
                rebuilt_a_lucene_index = true;
                println!(
                    "  {sanitized_path}: {}, {} visited, {} in {}",
                    count_noun(*documents, "document", "documents"),
                    count_noun(*nodes_visited, "node", "nodes"),
                    froe::format_byte_size(*segment_bytes),
                    count_noun(files.len() as u64, "index file", "index files"),
                );
            }
            DefinitionReport::Reset {
                removed_hidden_children,
                retained_hidden_children,
            } => {
                reset += 1;
                let removed = removed_hidden_children
                    .iter()
                    .map(|child| sanitize_terminal_text(child))
                    .collect::<Vec<_>>()
                    .join(", ");
                let mut line = format!("  {sanitized_path}: reset, removed {removed}");
                if !retained_hidden_children.is_empty() {
                    let retained = retained_hidden_children
                        .iter()
                        .map(|child| sanitize_terminal_text(child))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let _ = write!(line, ", kept {retained}");
                }
                println!("{line}");
            }
            DefinitionReport::NothingToDo { reason } => {
                nothing += 1;
                println!(
                    "  {sanitized_path}: nothing to do: {}",
                    sanitize_terminal_text(&reason.to_string())
                );
            }
            other => println!(
                "  {sanitized_path}: {}",
                sanitize_terminal_text(&format!("{other:?}"))
            ),
        }
    }

    if rebuilt_a_lucene_index && !extracted {
        // Under `--binary-text oak` the text is Oak's own. The plan line before the prompt names the policy, and under
        // `--yes` in a script nobody reads it. This is the line that
        // survives in a run log, so it states the consequence rather than
        // the mechanism.
        println!(
            "  binary text was not extracted: fulltext queries over the binaries in these \
             indexes do not match what Oak's own index matches"
        );
    }
    let mut line = format!("reindexed {}", count_noun(rebuilt, "index", "indexes"));
    if reset > 0 {
        let _ = write!(line, ", reset {reset}");
    }
    if nothing > 0 {
        let _ = write!(line, ", {nothing} with nothing to do");
    }
    if outcome.moved_the_head() {
        let _ = write!(
            line,
            "; head {} -> {}",
            outcome.head_before, outcome.head_after
        );
    } else {
        line.push_str("; the head did not move");
    }
    println!("{line}");
}
