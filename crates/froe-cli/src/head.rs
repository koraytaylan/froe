//! Warnings for commands that use the resolved journal head.

/// Open a read-only content view and report any rewind, even when silent.
pub(crate) fn open_content(
    directory: &std::path::Path,
    observer: &mut dyn froe::ProgressObserver,
) -> froe::Result<froe::store::RepositoryHead> {
    let repository = froe::store::RepositoryHead::open_with_progress(directory, observer)?;
    warn(
        &repository.head_journal_entry().revision_text,
        repository.skipped_journal_entries(),
        repository.has_unparsed_journal_tail(),
    );
    Ok(repository)
}

/// Publications also require a complete tip when the record itself resolves.
pub(crate) fn warn_if_incomplete(repository: &froe::Repository) {
    warn_if_older_head(repository);
    if !repository.has_complete_journal_tip() && !repository.head_requires_confirmation() {
        eprintln!(
            "froe: warning: incomplete journal tip. Using revision {}",
            repository.head_journal_entry().revision_text
        );
    }
}

/// Report a rewind even when progress is silent. Only the resolved
/// revision has passed record identifier validation.
pub(crate) fn warn_if_older_head(repository: &froe::Repository) {
    warn(
        &repository.head_journal_entry().revision_text,
        repository.skipped_journal_entries(),
        repository.has_unparsed_journal_tail(),
    );
}

pub(crate) fn warn(revision: &str, skipped: usize, torn: bool) {
    if torn {
        eprintln!(
            "froe: warning: unparsed journal tail after the last entry. The journal may be torn. Using revision {revision}",
        );
    }
    if skipped != 0 {
        let noun = if skipped == 1 { "entry" } else { "entries" };
        eprintln!(
            "froe: warning: using older head {revision} after skipping {} newer journal {noun} with invalid revisions or missing segments",
            froe::format_count(skipped as u64),
        );
    }
}
