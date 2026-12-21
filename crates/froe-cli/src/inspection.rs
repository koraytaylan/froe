//! Inspection commands: repository summary, journal, archives, segments,
//! and checkpoints.

use std::io::Write as _;

use froe::content::PropertyValues;
use froe::content::property::PropertyValue;
use froe::segment::identifier::SegmentIdentifier;
use froe::store::{Repository, RepositoryHead};

use crate::output::{format_timestamp, sanitize_terminal_path};

/// `froe summary`: one screen of repository facts.
pub(crate) fn print_summary(repository: &Repository) -> froe::Result<()> {
    let mut output = std::io::stdout().lock();
    writeln!(
        output,
        "repository        {}",
        sanitize_terminal_path(repository.directory())
    )?;
    writeln!(output, "archives          {}", repository.archives().len())?;
    let total_size: u64 = repository
        .archives()
        .iter()
        .map(froe::tar_archive::TarArchiveReader::file_size)
        .sum();
    writeln!(
        output,
        "archive bytes     {} ({total_size})",
        froe::format_byte_size(total_size)
    )?;
    let mut data_segments = 0usize;
    let mut bulk_segments = 0usize;
    for identifier in repository.segment_identifiers() {
        if identifier.is_bulk_segment() {
            bulk_segments += 1;
        } else {
            data_segments += 1;
        }
    }
    writeln!(
        output,
        "segments          {data_segments} data, {bulk_segments} bulk"
    )?;
    writeln!(
        output,
        "journal entries   {}",
        repository.journal_entry_count()
    )?;
    let head = repository.head_record_identifier();
    writeln!(
        output,
        "head              {}:{}",
        head.segment, head.record_number
    )?;
    writeln!(
        output,
        "head written      {}",
        format_timestamp(repository.head_journal_entry().timestamp_milliseconds)
    )?;
    writeln!(
        output,
        "checkpoints       {}",
        repository.checkpoints()?.len()
    )?;
    output.flush()?;
    Ok(())
}

/// `froe journal`: the revisions, newest first.
pub(crate) fn print_journal(repository: &Repository) -> froe::Result<()> {
    let mut output = crate::output::listing_stdout();
    for entry in repository.iter_journal_entries() {
        let validity = match entry.record_identifier() {
            Some(identifier) if repository.contains_segment(identifier.segment) => "",
            Some(_) => "  (segment missing)",
            None => "  (unparseable)",
        };
        writeln!(
            output,
            "{}  {}{validity}",
            format_timestamp(entry.timestamp_milliseconds),
            crate::output::sanitize_terminal_text(&entry.revision_text),
        )?;
    }
    output.flush()?;
    Ok(())
}

/// `froe archives`: per-archive statistics.
pub(crate) fn print_archives(repository: &Repository) -> froe::Result<()> {
    let mut output = std::io::stdout().lock();
    for archive in repository.archives() {
        // The rejection reason is the whole diagnostic value of this line for
        // a damaged store: it separates a trailer that was never written from
        // one that no longer validates. It is repository-controlled only in
        // the sense that its numbers come from the file, so it is sanitized
        // like every other borrowed string.
        let index_state = if let Some(reason) = archive.recovery_reason() {
            format!(
                "recovered (no valid index: {})",
                crate::output::sanitize_terminal_text(reason)
            )
        } else {
            format!(
                "index version {}",
                archive.index().map_or(0, |index| index.version)
            )
        };
        writeln!(
            output,
            "{}  {} bytes  {} segments  {index_state}",
            archive.file_name(),
            archive.file_size(),
            archive.segment_count(),
        )?;
    }
    output.flush()?;
    Ok(())
}

/// `froe segments`: every segment, in archive probe order.
pub(crate) fn print_segments(repository: &Repository) -> froe::Result<()> {
    let mut output = crate::output::listing_stdout();
    for archive in repository.archives() {
        for identifier in archive.segment_identifiers() {
            let kind = if identifier.is_bulk_segment() {
                "bulk"
            } else {
                "data"
            };
            match archive.index_entry(identifier) {
                Some(entry) => writeln!(
                    output,
                    "{identifier}  {kind}  {} bytes  generation {}  full {}  {}  {}",
                    entry.size,
                    entry.generation,
                    entry.full_generation,
                    if entry.is_compacted {
                        "compacted"
                    } else {
                        "not compacted"
                    },
                    archive.file_name(),
                )?,
                None => writeln!(
                    output,
                    "{identifier}  {kind}  (recovered)  {}",
                    archive.file_name()
                )?,
            }
        }
    }
    output.flush()?;
    Ok(())
}

/// `froe segment`: one segment's structure.
pub(crate) fn print_segment(
    repository: &Repository,
    identifier: SegmentIdentifier,
) -> froe::Result<()> {
    use froe::content::provider::SegmentProvider;
    let mut output = std::io::stdout().lock();
    let view = repository.segment(identifier)?;
    let structure = &view.structure;
    writeln!(output, "segment           {identifier}")?;
    writeln!(output, "kind              {:?}", structure.kind)?;
    writeln!(
        output,
        "size              {} ({} bytes)",
        froe::format_byte_size(structure.size as u64),
        structure.size
    )?;
    match structure.version {
        Some(version) => writeln!(output, "format version    {version}")?,
        None => writeln!(
            output,
            "format version    none (bulk segments have no header)"
        )?,
    }
    writeln!(output, "generation        {}", structure.generation)?;
    writeln!(output, "full generation   {}", structure.full_generation)?;
    writeln!(output, "compacted         {}", structure.is_compacted)?;
    writeln!(
        output,
        "references        {}",
        structure.referenced_segments.len()
    )?;
    for referenced in &structure.referenced_segments {
        writeln!(output, "                  {referenced}")?;
    }
    writeln!(
        output,
        "records           {}",
        structure.record_table().len()
    )?;
    let mut counts_by_type: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::new();
    for entry in structure.record_table() {
        let type_name = entry.record_type().map_or_else(
            || format!("UnknownType({})", entry.type_byte),
            |record_type| format!("{record_type:?}"),
        );
        *counts_by_type.entry(type_name).or_default() += 1;
    }
    for (record_type, count) in counts_by_type {
        writeln!(output, "                  {count} x {record_type}")?;
    }
    output.flush()?;
    Ok(())
}

/// `froe checkpoints`: name and metadata of every checkpoint.
pub(crate) fn print_checkpoints(repository: &RepositoryHead) -> froe::Result<()> {
    let mut output = std::io::stdout().lock();
    let checkpoints = repository.checkpoints()?;
    if checkpoints.is_empty() {
        writeln!(output, "no checkpoints")?;
        output.flush()?;
        return Ok(());
    }
    for (name, checkpoint) in checkpoints {
        let read_long = |property_name: &str| -> froe::Result<Option<i64>> {
            Ok(checkpoint
                .property(property_name)?
                .and_then(|property| match property.values {
                    PropertyValues::Single(PropertyValue::Long(value)) => Some(value),
                    _ => None,
                }))
        };
        let created = read_long("created")?.map_or_else(|| "unknown".to_owned(), format_timestamp);
        let expires =
            read_long("timestamp")?.map_or_else(|| "unknown".to_owned(), format_timestamp);
        writeln!(
            output,
            "{}  created {created}  expires {expires}",
            crate::output::quote_terminal_text(&name)
        )?;
    }
    output.flush()?;
    Ok(())
}
