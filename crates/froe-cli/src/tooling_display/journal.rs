//! Journal diagnostics for read-only comparisons, checks and history.

/// Keep diagnostic warnings tied to the same descriptor as the operation.
pub(super) fn warn_selection(selection: froe::journal::HeadSelection) {
    if let Some(head) = selection.record {
        let revision = format!("{}:{}", head.segment, head.record_number);
        crate::head::warn(
            &revision,
            selection.invalid_revisions + selection.missing_revisions,
            selection.has_unparsed_tail,
        );
    } else if selection.has_unparsed_tail {
        eprintln!(
            "froe: warning: unparsed journal tail after the last entry. The journal may be torn."
        );
    }
}

pub(super) fn warn_difference_head(selection: froe::journal::HeadSelection) {
    // Preserve the established missing-segment-only diagnostic.
    if let Some(head) = selection.record
        && selection.missing_revisions != 0
        && selection.invalid_revisions == 0
        && !selection.has_unparsed_tail
    {
        eprintln!(
            "froe: warning: head resolved to {}:{} after skipping {}",
            head.segment,
            head.record_number,
            missing_revision_description(selection.missing_revisions)
        );
    } else {
        warn_selection(selection);
    }
}

pub(super) fn warn_history(diagnostics: froe::tooling::history::HistoryDiagnostics) {
    if diagnostics.has_unparsed_tail {
        eprintln!(
            "froe: warning: unparsed journal tail after the last entry. The journal may be torn."
        );
    }
    if diagnostics.invalid_revisions != 0 {
        eprintln!(
            "froe: warning: history skipped {}",
            crate::output::count_noun(
                diagnostics.invalid_revisions as u64,
                "invalid journal revision",
                "invalid journal revisions"
            )
        );
    }
    if diagnostics.missing_revisions != 0 {
        eprintln!(
            "froe: warning: history skipped {}",
            missing_revision_description(diagnostics.missing_revisions)
        );
    }
}

fn missing_revision_description(count: usize) -> String {
    if count == 1 {
        "1 journal revision with a missing head segment".to_owned()
    } else {
        format!("{count} journal revisions with missing head segments")
    }
}
