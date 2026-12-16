//! Warnings for commands that use the resolved journal head.

/// Report a rewind even when progress is silent. Only the resolved
/// revision has passed record identifier validation.
pub(crate) fn warn_if_older_head(repository: &froe::Repository) {
    let skipped = repository.skipped_journal_entries();
    if skipped != 0 {
        let noun = if skipped == 1 { "entry" } else { "entries" };
        eprintln!(
            "froe: warning: using older head {} after skipping {} newer journal {noun} with invalid revisions or missing segments",
            repository.head_journal_entry().revision_text,
            froe::format_count(skipped as u64),
        );
    }
}
