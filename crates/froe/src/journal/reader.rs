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
}

impl JournalReader {
    pub(crate) fn open(path: &Path, regular: bool) -> Result<Self> {
        let file = if regular {
            open_regular_journal(path)?
        } else {
            open_journal(path)?
        };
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

    /// Validate all entries, even when the consumer only needs a prefix.
    /// Skip lines without spaces before charging the short-line budget.
    pub(crate) fn scan(
        mut self,
        mut visit: impl FnMut(usize, JournalLine<'_>) -> Result<()>,
    ) -> Result<JournalSummary> {
        let mut budget = JournalLineBudget::default();
        let mut summary = JournalSummary::default();
        while let Some(bytes) = self.previous_line()? {
            if let Some(line) = JournalLine::parse(bytes) {
                budget.charge(bytes.len())?;
                visit(summary.count, line)?;
                summary.count += 1;
            } else if summary.count == 0 && !bytes.is_empty() {
                summary.has_unparsed_tail = true;
            }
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
