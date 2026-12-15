//! Reading a journal without interpreting it: every line's raw bytes, its
//! classification, and the record and timestamp it does or does not
//! resolve to.

use super::{
    Metadata, Path, PathBuf, RecordIdentifier, Result, open_regular_journal,
    parse_record_identifier_text,
};

/// A byte-exact snapshot of an existing `journal.log`.
#[derive(Debug)]
pub(in crate::writer::maintenance) struct RawJournal {
    pub(in crate::writer::maintenance) path: PathBuf,
    pub(in crate::writer::maintenance) source_bytes: Vec<u8>,
    pub(in crate::writer::maintenance) metadata: Metadata,
    // Exclusive byte offsets fit in u32 under MAX_JOURNAL_BYTES.
    line_ends: Vec<u32>,
}

impl RawJournal {
    /// Borrows lines from one snapshot, without duplicating their fields.
    pub(in crate::writer::maintenance) fn lines(
        &self,
    ) -> impl DoubleEndedIterator<Item = RawJournalLine<'_>> + ExactSizeIterator {
        (0..self.line_ends.len()).map(|index| self.line(index))
    }

    pub(in crate::writer::maintenance) fn line(&self, index: usize) -> RawJournalLine<'_> {
        let start = if index == 0 {
            0
        } else {
            self.line_ends[index - 1] as usize
        };
        RawJournalLine(&self.source_bytes[start..self.line_ends[index] as usize])
    }

    pub(in crate::writer::maintenance) fn source_bytes(&self) -> &[u8] {
        &self.source_bytes
    }
}

/// One physical journal line, including its original line terminator.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::writer::maintenance) struct RawJournalLine<'a>(&'a [u8]);

impl<'a> RawJournalLine<'a> {
    pub(in crate::writer::maintenance) fn raw_bytes(self) -> &'a [u8] {
        self.0
    }

    pub(in crate::writer::maintenance) fn content_bytes(self) -> &'a [u8] {
        let bytes = self.0.strip_suffix(b"\n").unwrap_or(self.0);
        bytes.strip_suffix(b"\r").unwrap_or(bytes)
    }

    pub(in crate::writer::maintenance) fn classification(self) -> RawJournalLineClassification<'a> {
        classify_line(self.content_bytes())
    }
}

/// Why the ordinary journal reader would retain or ignore a physical line.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(in crate::writer::maintenance) enum RawJournalLineClassification<'a> {
    /// The line contains no ASCII space and is skipped before field parsing.
    ParserSkippedNoSpace,
    /// The line has fields, but its first field is not a record identifier.
    InvalidRecordIdentifier {
        /// The exact, possibly non-UTF-8 first field.
        revision_text: &'a [u8],
    },
    /// The line is a syntactic journal record, even if its timestamp is bad.
    Record(RawJournalRecord<'a>),
}

/// Parsed fields needed by cleanup while the enclosing line retains the bytes.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(in crate::writer::maintenance) struct RawJournalRecord<'a> {
    /// The validated record identifier from the first field.
    pub(in crate::writer::maintenance) record_identifier: RecordIdentifier,
    /// The exact bytes of the first field.
    pub(in crate::writer::maintenance) revision_text: &'a [u8],
    /// The exact bytes of the second (historical tag) field.
    pub(in crate::writer::maintenance) tag: &'a [u8],
    /// The third-field timestamp classification.
    pub(in crate::writer::maintenance) timestamp: RawJournalTimestamp<'a>,
}

/// Timestamp parsing that preserves the distinction between absent and bad.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(in crate::writer::maintenance) enum RawJournalTimestamp<'a> {
    /// The line has no third space-separated field.
    Missing,
    /// A third field exists but is not an `i64` timestamp.
    Malformed {
        /// The exact third-field bytes.
        raw: &'a [u8],
    },
    /// The third field is a valid millisecond timestamp.
    Milliseconds {
        /// The exact third-field bytes, before numeric parsing.
        raw: &'a [u8],
        /// The parsed signed millisecond value.
        value: i64,
    },
}

/// Scans `journal.log` without creating, changing, or following any file.
///
/// The returned line indexes are stable for the lifetime of the snapshot and
/// are the indexes accepted by [`rewrite_journal_atomically`].
pub(in crate::writer::maintenance) fn scan_raw_journal(directory: &Path) -> Result<RawJournal> {
    scan_raw_journal_file(&directory.join("journal.log"))
}

/// Scans an explicitly named journal-shaped staging file without following
/// links. Cleanup uses this to prove that every physical staging line is
/// already represented by the canonical journal before deleting it.
pub(in crate::writer::maintenance) fn scan_raw_journal_file(path: &Path) -> Result<RawJournal> {
    let path = path.to_owned();
    let (mut file, metadata) = open_regular_journal(&path)?;
    let source_bytes =
        crate::journal::read_bounded_journal_file(&mut file, &path, metadata.len())?;
    let line_ends = index_lines(&source_bytes)?;
    Ok(RawJournal {
        path,
        source_bytes,
        metadata,
        line_ends,
    })
}

fn index_lines(source: &[u8]) -> Result<Vec<u32>> {
    let mut budget = crate::journal::JournalLineBudget::default();
    let mut ends = Vec::new();
    let mut start = 0;
    while start < source.len() {
        let content_length = source[start..]
            .iter()
            .position(|byte| matches!(byte, b'\r' | b'\n'))
            .unwrap_or(source.len() - start);
        budget.charge(content_length)?;
        let mut end = start + content_length;
        if source[end..].starts_with(b"\r\n") {
            end += 2;
        } else if end < source.len() {
            end += 1;
        }
        ends.push(u32::try_from(end).expect("journal bounded to 64 MiB"));
        start = end;
    }
    Ok(ends)
}

fn classify_line(content: &[u8]) -> RawJournalLineClassification<'_> {
    if !content.contains(&b' ') {
        return RawJournalLineClassification::ParserSkippedNoSpace;
    }
    let mut fields = content.split(|byte| *byte == b' ');
    let revision_text = fields.next().unwrap_or_default();
    let tag = fields.next().unwrap_or_default();
    let record_identifier = std::str::from_utf8(revision_text)
        .ok()
        .and_then(parse_record_identifier_text);
    let Some(record_identifier) = record_identifier else {
        return RawJournalLineClassification::InvalidRecordIdentifier { revision_text };
    };
    let timestamp = match fields.next() {
        None => RawJournalTimestamp::Missing,
        Some(raw) => match std::str::from_utf8(raw)
            .ok()
            .and_then(|text| text.parse::<i64>().ok())
        {
            Some(value) => RawJournalTimestamp::Milliseconds { raw, value },
            None => RawJournalTimestamp::Malformed { raw },
        },
    };
    RawJournalLineClassification::Record(RawJournalRecord {
        record_identifier,
        revision_text,
        tag,
        timestamp,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        RawJournalLineClassification, RawJournalTimestamp, scan_raw_journal, scan_raw_journal_file,
    };
    use crate::writer::maintenance::journal::test_support::{FIRST, SECOND, TestDirectory};

    #[test]
    fn physical_lines_charge_once_per_terminator_and_include_the_unterminated_tail() {
        let limit = crate::journal::MAX_SHORT_JOURNAL_LINES;
        let mut bytes = b"\r\n".repeat(limit);
        let ends = super::index_lines(&bytes).expect("CRLF is one line");
        assert_eq!(ends.len(), limit);
        assert_eq!(ends.last().copied(), Some(bytes.len() as u32));
        bytes.push(b'x');
        assert!(super::index_lines(&bytes).is_err());
        assert!(super::index_lines(&vec![b'\n'; limit + 1]).is_err());
    }

    #[test]
    fn scanner_preserves_every_raw_byte_and_classifies_ignored_lines() {
        let directory = TestDirectory::new("raw");
        let bytes = format!("{FIRST} root 1\nno-space\rnot-a-record root 2\n{SECOND} custom 3");
        directory.write_journal(bytes.as_bytes());

        let journal = scan_raw_journal(&directory.path).expect("scan journal");
        assert_eq!(journal.source_bytes(), bytes.as_bytes());
        assert_eq!(
            journal
                .lines()
                .flat_map(crate::writer::maintenance::journal::RawJournalLine::raw_bytes)
                .copied()
                .collect::<Vec<_>>(),
            bytes.as_bytes()
        );
        assert!(matches!(
            journal.line(0).classification(),
            RawJournalLineClassification::Record(_)
        ));
        assert!(matches!(
            journal.line(1).classification(),
            RawJournalLineClassification::ParserSkippedNoSpace
        ));
        assert!(matches!(
            journal.line(2).classification(),
            RawJournalLineClassification::InvalidRecordIdentifier { .. }
        ));
        assert_eq!(
            journal.line(3).content_bytes(),
            format!("{SECOND} custom 3").as_bytes()
        );
    }

    #[test]
    fn malformed_or_missing_timestamp_does_not_invalidate_a_record() {
        let directory = TestDirectory::new("timestamp");
        let bytes = format!("{FIRST} tag not-a-number\n{SECOND} tag\n");
        directory.write_journal(bytes.as_bytes());

        let journal = scan_raw_journal(&directory.path).expect("scan journal");
        let RawJournalLineClassification::Record(first) = journal.line(0).classification() else {
            panic!("malformed timestamp must remain a record");
        };
        assert_eq!(first.tag, b"tag");
        assert_eq!(
            first.timestamp,
            RawJournalTimestamp::Malformed {
                raw: b"not-a-number"
            }
        );
        let RawJournalLineClassification::Record(second) = journal.line(1).classification() else {
            panic!("missing timestamp must remain a record");
        };
        assert_eq!(second.timestamp, RawJournalTimestamp::Missing);
    }

    #[test]
    fn invalid_identifiers_are_distinct_from_parser_skipped_lines() {
        let directory = TestDirectory::new("invalid-id");
        directory.write_journal(b"garbage\ngarbage root 12\n");

        let journal = scan_raw_journal(&directory.path).expect("scan journal");
        assert!(matches!(
            journal.line(0).classification(),
            RawJournalLineClassification::ParserSkippedNoSpace
        ));
        assert_eq!(
            journal.line(1).classification(),
            RawJournalLineClassification::InvalidRecordIdentifier {
                revision_text: b"garbage"
            }
        );
    }

    #[cfg(unix)]
    #[test]
    fn scanner_rejects_a_symlinked_journal() {
        use std::os::unix::fs::symlink;

        let directory = TestDirectory::new("symlink");
        std::fs::write(directory.path.join("target"), b"not the journal").expect("write target");
        symlink("target", directory.path.join("journal.log")).expect("create symlink");

        assert!(scan_raw_journal(&directory.path).is_err());
    }

    #[test]
    fn scan_raw_journal_file_rejects_oversized_sparse_file() {
        let directory = TestDirectory::new("oversized-scan");
        let path = directory.path.join("journal.log.cleaning.000");
        let file = std::fs::File::create(&path).expect("create sparse journal");
        file.set_len(crate::journal::MAX_JOURNAL_BYTES + 1)
            .expect("extend sparse journal");

        let error = scan_raw_journal_file(&path).expect_err("oversized journal must fail");
        assert!(
            matches!(error, crate::error::Error::InvalidFormat { .. }),
            "expected InvalidFormat, got {error:?}"
        );
    }
}
