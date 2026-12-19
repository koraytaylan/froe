//! The journal: the repository's sequence of head states.
//!
//! `journal.log` is an append-only text file. Each line records one
//! persisted head state:
//!
//! ```text
//! f81ad1ac-e73e-4db0-a4b6-b1c8aa5cf303:270976 root 1754556000123
//! ```
//!
//! The first field is the record identifier of the head node record (the
//! *super-root*), the literal `root` is a historical tag, and the third
//! field is the timestamp in milliseconds since the Unix epoch. The last
//! line is the most recent head; readers scan backwards and skip over
//! malformed lines, which lets a reader recover from a torn write by
//! falling back to an older revision.

use std::path::Path;

mod reader;
pub(crate) use reader::JournalReader;

use crate::error::{Error, Result};
use crate::segment::identifier::SegmentIdentifier;
use crate::segment::record::RecordIdentifier;

/// Resolution of the newest available revision in a journal window.
/// Counts cover only the entries preceding that revision, or the whole
/// window if no revision was available.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeadSelection {
    /// The first usable super-root, if any.
    pub record: Option<RecordIdentifier>,
    /// Newer entries whose revision identifier did not parse.
    pub invalid_revisions: usize,
    /// Newer revisions whose segment was unavailable.
    pub missing_revisions: usize,
    /// A trailing nonempty line without a field separator.
    pub has_unparsed_tail: bool,
}

impl HeadSelection {
    /// Whether the ordinary reader encountered unresolved revisions or an unparsed tail.
    #[must_use]
    pub fn requires_confirmation(&self) -> bool {
        self.has_unparsed_tail || self.invalid_revisions != 0 || self.missing_revisions != 0
    }

    /// Accept candidates in newest-first order until one resolves.
    pub(crate) fn consider(
        &mut self,
        candidate: Option<RecordIdentifier>,
        available: impl FnOnce(RecordIdentifier) -> bool,
    ) {
        match candidate {
            None => self.invalid_revisions += 1,
            Some(record) if available(record) => self.record = Some(record),
            Some(_) => self.missing_revisions += 1,
        }
    }
}

/// The ordinary head selection and the additional completeness check used
/// by strict diagnostics, both from the same journal snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JournalTipSelection {
    /// The ordinary head resolution and fallback information.
    pub selection: HeadSelection,
    /// The newest journal line is complete and its revision resolves.
    pub has_complete_tip: bool,
}

/// One line of the journal.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct JournalEntry {
    /// The revision field exactly as stored (not yet validated).
    pub revision_text: String,
    /// The timestamp in milliseconds since the Unix epoch, or -1 when the
    /// line carries none.
    pub timestamp_milliseconds: i64,
}

impl JournalEntry {
    /// Parses the revision field into a record identifier, when valid.
    #[must_use]
    pub fn record_identifier(&self) -> Option<RecordIdentifier> {
        parse_record_identifier_text(&self.revision_text)
    }
}

/// Maximum size in bytes accepted when reading a `journal.log` or staging journal file (64 MiB).
pub(crate) const MAX_JOURNAL_BYTES: u64 = 64 * 1024 * 1024;

/// Reads a journal file into memory up to [`MAX_JOURNAL_BYTES`], rejecting oversized files
/// before allocating or reading past the limit.
pub(crate) fn read_bounded_journal_file(
    file: &mut std::fs::File,
    path: &Path,
    metadata_len: u64,
) -> Result<Vec<u8>> {
    use std::io::Read as _;

    check_journal_size(path, metadata_len)?;
    let mut bytes = Vec::with_capacity(metadata_len as usize);
    file.take(MAX_JOURNAL_BYTES + 1).read_to_end(&mut bytes)?;
    check_journal_size(path, bytes.len() as u64)?;
    Ok(bytes)
}

fn check_journal_size(path: &Path, bytes: u64) -> Result<()> {
    if bytes > MAX_JOURNAL_BYTES {
        return Err(Error::InvalidFormat {
            details: format!(
                "journal {} exceeds maximum size of {MAX_JOURNAL_BYTES} bytes",
                path.display()
            ),
        });
    }
    Ok(())
}

/// Reads the journal file, returning entries **newest first** (the reverse
/// of file order). Lines without a space are skipped; missing or
/// malformed timestamps become -1. A missing journal file is an error:
/// a repository without a journal has no readable state.
pub fn read_journal(journal_path: &Path) -> Result<Vec<JournalEntry>> {
    collect_journal(JournalReader::open(journal_path, false)?)
}

fn open_journal(journal_path: &Path) -> Result<std::fs::File> {
    std::fs::File::open(journal_path).map_err(|source| {
        if source.kind() == std::io::ErrorKind::NotFound {
            Error::InvalidFormat {
                details: format!("journal file {} does not exist", journal_path.display()),
            }
        } else {
            Error::InputOutput(source)
        }
    })
}

/// Counts without allocating a revision string for every line.
pub(crate) fn count_regular_entries(path: &Path) -> Result<usize> {
    Ok(JournalReader::open(path, true)?.scan(|_, _| Ok(()))?.count)
}

#[cfg(test)]
/// Reads a regular, non-symlink journal file via `O_NOFOLLOW`, returning
/// entries **newest first** like [`read_journal`].
pub(crate) fn read_journal_regular_file(journal_path: &Path) -> Result<Vec<JournalEntry>> {
    collect_journal(JournalReader::open(journal_path, true)?)
}

fn collect_journal(reader: JournalReader) -> Result<Vec<JournalEntry>> {
    let mut entries = Vec::new();
    reader.scan(|_, line| {
        entries.push(line.entry());
        Ok(())
    })?;
    Ok(entries)
}

fn open_regular_journal(journal_path: &Path) -> Result<std::fs::File> {
    let link_metadata = std::fs::symlink_metadata(journal_path)?;
    if !link_metadata.file_type().is_file() {
        return Err(Error::InvalidFormat {
            details: format!("{} is not a regular file", journal_path.display()),
        });
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(journal_path)?;
    let file_metadata = file.metadata()?;
    if !file_metadata.file_type().is_file() {
        return Err(Error::InvalidFormat {
            details: format!("{} is not a regular file", journal_path.display()),
        });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if link_metadata.dev() != file_metadata.dev() || link_metadata.ino() != file_metadata.ino()
        {
            return Err(Error::InvalidFormat {
                details: format!(
                    "journal {} changed file identity while opening",
                    journal_path.display()
                ),
            });
        }
    }
    Ok(file)
}

/// The byte limit already bounds full-sized revisions. A syntactically
/// valid record needs at least a UUID, colon, digit and space. Limit the
/// additional metadata for shorter lines, which can otherwise outnumber
/// valid revisions by a factor of forty. An appended revision never
/// consumes this allowance.
pub(crate) const MAX_SHORT_JOURNAL_LINES: usize = 65_536;

#[derive(Default)]
pub(crate) struct JournalLineBudget {
    short_lines: usize,
}

impl JournalLineBudget {
    /// Charge only lines for which this reader retains metadata.
    pub(crate) fn charge(&mut self, content_length: usize) -> Result<()> {
        if content_length < 39 {
            self.short_lines += 1;
            if self.short_lines > MAX_SHORT_JOURNAL_LINES {
                return Err(Error::InvalidFormat {
                    details: format!(
                        "journal exceeds the limit of {MAX_SHORT_JOURNAL_LINES} lines shorter than 39 bytes"
                    ),
                });
            }
        }
        Ok(())
    }
}

/// Parses raw `journal.log` bytes into entries **newest first** (the reverse
/// of file order). Lines without a space are skipped; missing or malformed
/// timestamps become -1.
#[cfg(test)]
pub(crate) fn parse_journal_bytes(content: &[u8]) -> Result<Vec<JournalEntry>> {
    let mut entries = Vec::new();
    let mut budget = JournalLineBudget::default();
    for line in content.rsplit(|byte| matches!(byte, b'\n' | b'\r')) {
        if let Some(parsed) = JournalLine::parse(line) {
            budget.charge(line.len())?;
            entries.push(parsed.entry());
        }
    }
    Ok(entries)
}

/// A borrowed journal line. Counting or skipping it requires neither UTF-8
/// decoding nor timestamp parsing.
pub(crate) struct JournalLine<'a> {
    pub(crate) bytes: &'a [u8],
    space: usize,
}

impl<'a> JournalLine<'a> {
    pub(crate) fn parse(bytes: &'a [u8]) -> Option<Self> {
        let space = bytes.iter().position(|b| *b == b' ')?;
        Some(Self { bytes, space })
    }

    pub(crate) fn record_identifier(&self) -> Option<RecordIdentifier> {
        parse_record_identifier_text(std::str::from_utf8(&self.bytes[..self.space]).ok()?)
    }

    /// Strict diagnostics recognize current and historical journal fields
    /// (filestore-layer.md §5.1). Oak's ordinary reader deliberately ignores
    /// the tag and tolerates missing or malformed timestamps (§5.3).
    pub(crate) fn has_complete_fields(&self) -> bool {
        let fields = &self.bytes[self.space + 1..];
        fields == b"root"
            || fields.strip_prefix(b"root ").is_some_and(|timestamp| {
                std::str::from_utf8(timestamp).is_ok_and(|text| text.parse::<i64>().is_ok())
            })
    }

    pub(crate) fn entry(&self) -> JournalEntry {
        let timestamp_milliseconds = self.bytes[self.space + 1..]
            .split(|byte| *byte == b' ')
            .nth(1)
            .and_then(|field| std::str::from_utf8(field).ok())
            .and_then(|text| text.parse().ok())
            .unwrap_or(-1);
        JournalEntry {
            revision_text: String::from_utf8_lossy(&self.bytes[..self.space]).into_owned(),
            timestamp_milliseconds,
        }
    }
}

/// Parses a record identifier string in either of the two forms Oak
/// writes: `<uuid>:<record number in decimal>` (the journal form) or
/// `<uuid>.<record number as exactly eight lowercase hex digits>` (the
/// diagnostic form). The UUID must be lowercase.
#[must_use]
pub fn parse_record_identifier_text(text: &str) -> Option<RecordIdentifier> {
    // Guard the split against multi-byte characters: a corrupt journal
    // line may contain arbitrary UTF-8 and must be skipped, not panic on.
    if text.len() < 38 || !text.is_char_boundary(36) {
        return None;
    }
    let (uuid_text, rest) = text.split_at(36);
    let segment: SegmentIdentifier = uuid_text.parse().ok()?;
    let record_number = if let Some(decimal) = rest.strip_prefix(':') {
        // Decimal without leading zeros (a bare `0` is allowed).
        if decimal.is_empty()
            || !decimal.bytes().all(|byte| byte.is_ascii_digit())
            || (decimal.len() > 1 && decimal.starts_with('0'))
        {
            return None;
        }
        decimal.parse::<u32>().ok()?
    } else {
        let hexadecimal = rest.strip_prefix('.')?;
        if hexadecimal.len() != 8
            || !hexadecimal
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return None;
        }
        u32::from_str_radix(hexadecimal, 16).ok()?
    };
    // Record numbers are signed 32-bit in the format; Java parses them
    // with Integer.parseInt and rejects anything above i32::MAX, causing
    // the journal scan to rewind. Match that.
    if record_number > i32::MAX as u32 {
        return None;
    }
    Some(RecordIdentifier::new(segment, record_number))
}

#[cfg(test)]
mod tests {
    use super::{parse_record_identifier_text, read_journal, read_journal_regular_file};
    use crate::segment::identifier::SegmentIdentifier;

    #[test]
    fn parses_record_identifier_forms() {
        let expected_segment = SegmentIdentifier::new(0xF81A_D1AC_E73E_4DB0, 0xA4B6_B1C8_AA5C_F303);

        let decimal = parse_record_identifier_text("f81ad1ac-e73e-4db0-a4b6-b1c8aa5cf303:270976")
            .expect("decimal form");
        assert_eq!(decimal.segment, expected_segment);
        assert_eq!(decimal.record_number, 270_976);

        let hexadecimal =
            parse_record_identifier_text("f81ad1ac-e73e-4db0-a4b6-b1c8aa5cf303.00042280")
                .expect("hexadecimal form");
        assert_eq!(hexadecimal.record_number, 0x0004_2280);

        assert_eq!(
            parse_record_identifier_text("f81ad1ac-e73e-4db0-a4b6-b1c8aa5cf303:0")
                .expect("zero record number")
                .record_number,
            0
        );
    }

    #[test]
    fn rejects_malformed_record_identifiers() {
        for text in [
            "",
            "not-an-identifier",
            "f81ad1ac-e73e-4db0-a4b6-b1c8aa5cf303", // no record number
            "f81ad1ac-e73e-4db0-a4b6-b1c8aa5cf303:", // empty record number
            "f81ad1ac-e73e-4db0-a4b6-b1c8aa5cf303:007", // leading zeros
            "f81ad1ac-e73e-4db0-a4b6-b1c8aa5cf303:1x", // trailing garbage
            "f81ad1ac-e73e-4db0-a4b6-b1c8aa5cf303.42280", // hex form too short
            "f81ad1ac-e73e-4db0-a4b6-b1c8aa5cf303.0004228G", // invalid hex digit
            "F81AD1AC-E73E-4DB0-A4B6-B1C8AA5CF303:1", // uppercase UUID
            "f81ad1ac-e73e-4db0-a4b6-b1c8aa5cf303:3000000000", // above i32::MAX
            "f81ad1ac-e73e-4db0-a4b6-b1c8aa5cf303.ffffffff", // above i32::MAX
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\u{e9}xx:1", // multi-byte at index 36
        ] {
            assert!(
                parse_record_identifier_text(text).is_none(),
                "{text:?} must be rejected"
            );
        }
    }

    /// Removes the test directory even when an assertion panics.
    pub(super) struct TestDirectory {
        pub(super) path: std::path::PathBuf,
    }

    impl TestDirectory {
        pub(super) fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("froe-journal-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create test directory");
            Self { path }
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn reads_journal_newest_first_with_tolerant_parsing() {
        let directory = TestDirectory::new("test");
        let journal_path = directory.path.join("journal.log");
        std::fs::write(
            &journal_path,
            "11111111-1111-4111-a111-111111111111:100 root 1000\n\
             garbage-line-without-spaces\n\
             22222222-2222-4222-a222-222222222222:200 root\n\
             33333333-3333-4333-a333-333333333333:300 root not-a-number\n\
             44444444-4444-4444-a444-444444444444:400 root 4000\n",
        )
        .expect("write journal");

        let entries = read_journal(&journal_path).expect("read journal");
        assert_eq!(entries.len(), 4, "the garbage line is skipped");
        assert_eq!(
            entries[0].revision_text, "44444444-4444-4444-a444-444444444444:400",
            "entries come newest first"
        );
        assert_eq!(entries[0].timestamp_milliseconds, 4000);
        assert_eq!(
            entries[1].timestamp_milliseconds, -1,
            "malformed timestamp becomes -1"
        );
        assert_eq!(
            entries[2].timestamp_milliseconds, -1,
            "missing timestamp becomes -1"
        );
        assert_eq!(entries[3].timestamp_milliseconds, 1000);
        assert!(entries[0].record_identifier().is_some());
    }

    #[test]
    fn only_the_first_three_fields_matter_even_with_dense_separators() {
        let mut bytes = b"first  123 ".to_vec();
        bytes.extend(std::iter::repeat_n(b' ', 1024 * 1024));
        bytes.extend_from_slice(b"\r\nsecond root  456\n");
        let entries = super::parse_journal_bytes(&bytes).expect("parse");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].timestamp_milliseconds, -1);
        assert_eq!(entries[1].timestamp_milliseconds, 123);
    }

    #[test]
    fn short_fields_have_a_budget_but_revisions_and_skipped_lines_do_not_spend_it() {
        let mut bytes = b" \n".repeat(super::MAX_SHORT_JOURNAL_LINES);
        bytes.extend_from_slice(b"\n00000000-0000-0000-0000-000000000000:0 \n");
        assert_eq!(
            super::parse_journal_bytes(&bytes).unwrap().len(),
            super::MAX_SHORT_JOURNAL_LINES + 1
        );
        bytes.extend_from_slice(b" \n");
        assert!(super::parse_journal_bytes(&bytes).is_err());
    }

    #[test]
    fn missing_journal_is_an_error() {
        let missing = std::path::Path::new("/nonexistent-froe-test/journal.log");
        assert!(read_journal(missing).is_err());
    }

    #[test]
    fn oversized_sparse_journal_is_rejected_without_oom() {
        let directory = TestDirectory::new("oversized");
        let journal_path = directory.path.join("journal.log");
        let file = std::fs::File::create(&journal_path).expect("create sparse journal");
        file.set_len(super::MAX_JOURNAL_BYTES + 1)
            .expect("extend sparse journal");

        let read_error = read_journal(&journal_path).expect_err("oversized journal must fail");
        assert!(
            matches!(read_error, crate::error::Error::InvalidFormat { .. }),
            "expected InvalidFormat, got {read_error:?}"
        );

        let regular_error = read_journal_regular_file(&journal_path)
            .expect_err("oversized regular journal must fail");
        assert!(
            matches!(regular_error, crate::error::Error::InvalidFormat { .. }),
            "expected InvalidFormat, got {regular_error:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn read_journal_regular_file_rejects_symlinks() {
        let directory = TestDirectory::new("symlink");

        let target = directory.path.join("outside-journal.log");
        std::fs::write(
            &target,
            "11111111-1111-4111-a111-111111111111:100 root 1000\n",
        )
        .expect("write target");
        let symlink = directory.path.join("journal.log");
        std::os::unix::fs::symlink(&target, &symlink).expect("create symlink");

        let error = read_journal_regular_file(&symlink)
            .expect_err("symlinked journal.log must be rejected");
        assert!(
            matches!(error, crate::error::Error::InvalidFormat { .. }),
            "expected InvalidFormat, got {error:?}"
        );

        let dangling = directory.path.join("dangling.log");
        std::os::unix::fs::symlink(directory.path.join("missing"), &dangling)
            .expect("create dangling symlink");
        let dangling_error = read_journal_regular_file(&dangling)
            .expect_err("dangling symlinked journal.log must be rejected");
        assert!(
            matches!(dangling_error, crate::error::Error::InvalidFormat { .. }),
            "expected InvalidFormat, got {dangling_error:?}"
        );
    }
}
