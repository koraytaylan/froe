//! Reverse journal scan. Pin one descriptor and its initial end so concurrent
//! appends cannot move the cursor or introduce revisions during traversal.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use super::{
    JournalLine, JournalLineBudget, check_journal_size, open_journal, open_regular_journal,
};
use crate::error::Result;

const BLOCK_BYTES: usize = 64 * 1024;

pub(crate) struct JournalReader {
    file: File,
    remaining: usize,
    block: Vec<u8>,
    end: usize,
    // Only lines spanning two or more blocks need a copy.
    fragment: Vec<u8>,
}

#[derive(Default)]
pub(crate) struct JournalSummary {
    pub(crate) count: usize,
    pub(crate) has_unparsed_tail: bool,
    has_incomplete_tip: bool,
}

impl JournalSummary {
    pub(crate) fn tip_selection(
        &self,
        selection: super::HeadSelection,
    ) -> super::JournalTipSelection {
        super::JournalTipSelection {
            selection,
            has_complete_tip: selection.record.is_some()
                && !selection.requires_confirmation()
                && !self.has_incomplete_tip,
        }
    }
}

impl JournalReader {
    pub(crate) fn open(path: &Path, regular: bool) -> Result<Self> {
        let file = if regular {
            open_regular_journal(path)?
        } else {
            open_journal(path)?
        };
        Self::from_file(file, path)
    }

    pub(crate) fn from_file(file: File, path: &Path) -> Result<Self> {
        let size = file.metadata()?.len();
        check_journal_size(path, size)?;
        let remaining = size as usize;
        Ok(Self {
            file,
            remaining,
            block: vec![0; remaining.min(BLOCK_BYTES)],
            end: 0,
            fragment: Vec::new(),
        })
    }

    pub(crate) fn byte_len(&self) -> usize {
        self.remaining
    }

    /// Resolve the head once, even when the caller retains no journal lines.
    /// Continue validating the tail of history after finding the head.
    pub(crate) fn select_head(
        self,
        mut available: impl FnMut(super::RecordIdentifier) -> bool,
        mut retain: impl FnMut(usize, &[u8]),
    ) -> Result<(
        JournalSummary,
        super::HeadSelection,
        Option<super::JournalEntry>,
    )> {
        let mut selection = super::HeadSelection::default();
        let mut entry = None;
        let summary = self.scan(|index, line| {
            retain(index, line.bytes);
            if selection.record.is_none() {
                selection.consider(line.record_identifier(), &mut available);
                if selection.record.is_some() {
                    entry = Some(line.entry());
                }
            }
            Ok(())
        })?;
        selection.has_unparsed_tail = summary.has_unparsed_tail;
        Ok((summary, selection, entry))
    }

    /// Validate all entries, even when the consumer only needs a prefix.
    /// Skip lines without spaces before charging the short-line budget.
    pub(crate) fn scan(
        mut self,
        visit: impl FnMut(usize, JournalLine<'_>) -> Result<()>,
    ) -> Result<JournalSummary> {
        self.scan_lines(visit)
    }

    /// Validate before the first externally visible operation, then replay
    /// only the needed prefix from the same descriptor and initial end.
    /// Under the append-only protocol neither an append nor an atomic
    /// replacement can change the revisions between these two passes.
    pub(crate) fn validated(mut self) -> Result<ValidatedJournal> {
        let size = self.byte_len();
        let summary = self.scan_lines(|_, _| Ok(()))?;
        self.remaining = size;
        self.end = 0;
        Ok(ValidatedJournal {
            reader: self,
            summary,
        })
    }

    fn scan_lines(
        &mut self,
        mut visit: impl FnMut(usize, JournalLine<'_>) -> Result<()>,
    ) -> Result<JournalSummary> {
        let mut budget = JournalLineBudget::default();
        let mut summary = JournalSummary::default();
        // The first reverse line is the suffix after the last separator,
        // possibly empty. Every subsequent line ended with CR or LF.
        let mut terminated = false;
        while let Some(bytes) = self.previous_line()? {
            if let Some(line) = JournalLine::parse(bytes) {
                if summary.count == 0 {
                    summary.has_incomplete_tip = !terminated || !line.has_complete_fields();
                }
                budget.charge(bytes.len())?;
                visit(summary.count, line)?;
                summary.count += 1;
            } else if summary.count == 0 && !bytes.is_empty() {
                summary.has_unparsed_tail = true;
            }
            terminated = true;
        }
        Ok(summary)
    }

    fn previous_line(&mut self) -> Result<Option<&[u8]>> {
        self.fragment.clear();
        loop {
            if self.end == 0 {
                if self.remaining == 0 {
                    return Ok(None);
                }
                self.end = self.remaining.min(self.block.len());
                self.remaining -= self.end;
                self.file.seek(SeekFrom::Start(self.remaining as u64))?;
                self.file.read_exact(&mut self.block[..self.end])?;
            }

            let end = self.end;
            let bytes = &self.block[..end];
            let separator = bytes.iter().rposition(|b| matches!(b, b'\r' | b'\n'));
            let start = separator.map_or(0, |i| i + 1);
            let complete = separator.is_some() || self.remaining == 0;
            self.end = separator.unwrap_or(0);
            if complete && self.fragment.is_empty() {
                return Ok(Some(&self.block[start..end]));
            }
            // Append in reverse so one very long line takes linear time.
            self.fragment.extend(bytes[start..].iter().rev());
            if complete {
                self.fragment.reverse();
                return Ok(Some(&self.fragment));
            }
        }
    }
}

/// A validated snapshot with a lazy, newest-first cursor.
pub(crate) struct ValidatedJournal {
    reader: JournalReader,
    pub(crate) summary: JournalSummary,
}

impl ValidatedJournal {
    pub(crate) fn next_entry(&mut self) -> Result<Option<super::JournalEntry>> {
        while let Some(bytes) = self.reader.previous_line()? {
            if let Some(line) = JournalLine::parse(bytes) {
                return Ok(Some(line.entry()));
            }
        }
        Ok(None)
    }

    /// A writer needs only the first record present in its initialized archives.
    pub(crate) fn first_record(
        mut self,
        mut present: impl FnMut(super::SegmentIdentifier) -> bool,
    ) -> Result<Option<super::RecordIdentifier>> {
        while let Some(bytes) = self.reader.previous_line()? {
            if let Some(record) =
                JournalLine::parse(bytes).and_then(|line| line.record_identifier())
                && present(record.segment)
            {
                return Ok(Some(record));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::JournalReader;
    use crate::journal::{collect_journal, parse_journal_bytes, tests::TestDirectory};
    use std::io::Write as _;

    #[test]
    fn mixed_terminators_and_split_fields_match_the_byte_parser_at_every_block_size() {
        let directory = TestDirectory::new("reverse");
        let path = directory.path.join("journal.log");
        let contents = b"old  12\r\n\rnospaces\n \r\xff root 34\r\nnew root 56";
        std::fs::write(&path, contents).unwrap();
        let expected = parse_journal_bytes(contents).unwrap();
        for size in 1..=contents.len() {
            let mut reader = JournalReader::open(&path, true).unwrap();
            reader.block.truncate(size);
            assert_eq!(collect_journal(reader).unwrap(), expected, "size {size}");
        }
    }

    #[test]
    fn strict_tip_completeness_survives_split_lines_and_separators() {
        let directory = TestDirectory::new("strict-tip");
        let path = directory.path.join("journal.log");
        for (suffix, incomplete, unparsed) in [
            ("new root 12\r\n\n", false, false),
            ("new root\r", false, false),
            ("new root 12", true, false),
            ("new root", true, false),
            ("new \n", true, false),
            ("new root \n", true, false),
            ("new root 12\ntorn", false, true),
        ] {
            let contents = format!("old \n{suffix}");
            std::fs::write(&path, &contents).unwrap();
            for size in 1..=contents.len() {
                let mut reader = JournalReader::open(&path, true).unwrap();
                reader.block.truncate(size);
                let summary = reader.scan(|_, _| Ok(())).unwrap();
                assert_eq!(
                    summary.has_incomplete_tip, incomplete,
                    "{suffix:?}, size {size}"
                );
                assert_eq!(
                    summary.has_unparsed_tail, unparsed,
                    "{suffix:?}, size {size}"
                );
            }
        }
    }

    #[test]
    fn replay_pins_the_descriptor_and_end_and_validates_beyond_the_prefix() {
        let directory = TestDirectory::new("validated");
        let path = directory.path.join("journal.log");
        std::fs::write(&path, b"old root 1\nignored\nnew root 2\ntorn").unwrap();
        let mut snapshot = JournalReader::open(&path, true)
            .unwrap()
            .validated()
            .unwrap();
        assert_eq!(snapshot.summary.count, 2);
        assert!(snapshot.summary.has_unparsed_tail);
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        writeln!(file, " root 3").unwrap();
        drop(file);
        std::fs::rename(&path, directory.path.join("old.log")).unwrap();
        std::fs::write(&path, b"replacement root 4").unwrap();
        assert_eq!(snapshot.next_entry().unwrap().unwrap().revision_text, "new");
        assert_eq!(snapshot.next_entry().unwrap().unwrap().revision_text, "old");
        assert!(snapshot.next_entry().unwrap().is_none());

        let mut bytes = b"a b\n".repeat(crate::journal::MAX_SHORT_JOURNAL_LINES + 1);
        bytes.extend_from_slice(b"12345678-1234-1234-a123-123456789012:1 root 5\n");
        std::fs::write(&path, bytes).unwrap();
        assert!(
            JournalReader::open(&path, true)
                .unwrap()
                .validated()
                .is_err()
        );
    }

    #[test]
    fn an_append_cannot_move_the_snapshot_end_and_a_truncation_fails() {
        let directory = TestDirectory::new("changes");
        let path = directory.path.join("journal.log");
        std::fs::write(&path, b"first root 1\n").unwrap();
        let reader = JournalReader::open(&path, true).unwrap();
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        writeln!(file, "second root 2").unwrap();
        let entries = collect_journal(reader).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].revision_text, "first");
        let reader = JournalReader::open(&path, true).unwrap();
        file.set_len(0).unwrap();
        assert!(collect_journal(reader).is_err());
    }
}
