//! `SegmentInfos.write` for a commit over segments of any deletion
//! generation, and the names `IndexFileNames` derives.

use std::io::Write;

use crate::checksum::crc32;
use crate::error::Result;
use crate::index::lucene::codec::data_output::CodecOutput;

/// `IndexFileNames.SEGMENTS`, and the commit file's codec name.
const SEGMENTS: &str = "segments";

/// `SegmentInfos.VERSION_46`.
const COMMIT_VERSION: i32 = 1;

/// `SegmentInfos.FORMAT_SEGMENTS_GEN_CURRENT`.
const FORMAT_SEGMENTS_GEN: i32 = -2;

/// One segment of a commit, as `segments_N` records it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitEntry {
    /// The segment's name.
    pub name: String,
    /// The codec that wrote it.
    pub codec_name: String,
    /// Its deletion generation, `-1` without deletions.
    pub deletion_generation: i64,
    /// How many of its documents are deleted.
    pub deletion_count: i32,
}

/// `Long.toString(value, Character.MAX_RADIX)`.
#[must_use]
pub fn radix_36(mut value: i64) -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if value == 0 {
        return "0".to_owned();
    }
    let negative = value < 0;
    let mut rendered = Vec::new();
    while value != 0 {
        let digit = (value % 36).unsigned_abs() as usize;
        rendered.push(DIGITS[digit]);
        value /= 36;
    }
    if negative {
        rendered.push(b'-');
    }
    rendered.reverse();
    String::from_utf8(rendered).unwrap_or_default()
}

/// `IndexWriter.newSegmentName` for counter value `counter`.
#[must_use]
pub fn segment_name(counter: i32) -> String {
    format!("_{}", radix_36(i64::from(counter)))
}

/// `segments_N`.
#[must_use]
pub fn commit_file_name(generation: i64) -> String {
    format!("{SEGMENTS}_{}", radix_36(generation))
}

/// The deletions file of `segment` at `generation`.
#[must_use]
pub fn deletions_file_name(segment: &str, generation: i64) -> String {
    format!("{segment}_{}.del", radix_36(generation))
}

/// Writes `segments_N`: header, version, counter, the segments with their
/// deletion generations and counts, the user data, and the CRC32 of all of
/// it.
///
/// # Errors
///
/// A failed write.
pub(super) fn write_commit<Sink: Write>(
    sink: Sink,
    version: i64,
    counter: i32,
    segments: &[CommitEntry],
    user_data: &[(String, String)],
) -> Result<Sink> {
    let mut body = Vec::new();
    {
        let mut output = CodecOutput::new(&mut body);
        output.write_header(SEGMENTS, COMMIT_VERSION)?;
        output.write_long(version)?;
        output.write_int(counter)?;
        output.write_int(i32::try_from(segments.len()).unwrap_or(i32::MAX))?;
        for segment in segments {
            output.write_string(&segment.name)?;
            output.write_string(&segment.codec_name)?;
            output.write_long(segment.deletion_generation)?;
            output.write_int(segment.deletion_count)?;
            // No field-infos generation and no doc-value updates.
            output.write_long(-1)?;
            output.write_int(0)?;
        }
        output.write_string_map(
            user_data
                .iter()
                .map(|(key, value)| (key.as_str(), value.as_str())),
        )?;
    }
    let checksum = i64::from(crc32(&body));
    let mut output = CodecOutput::new(sink);
    output.write_bytes(&body)?;
    output.write_long(checksum)?;
    Ok(output.into_inner())
}

/// Writes `segments.gen`.
///
/// # Errors
///
/// A failed write.
pub(super) fn write_generation<Sink: Write>(sink: Sink, generation: i64) -> Result<Sink> {
    let mut output = CodecOutput::new(sink);
    output.write_int(FORMAT_SEGMENTS_GEN)?;
    output.write_long(generation)?;
    output.write_long(generation)?;
    Ok(output.into_inner())
}

/// `IndexFileNames.CODEC_FILE_PATTERN` (`_[a-z0-9]+(_.*)?\..*`), or a
/// commit file: what `IndexFileDeleter` considers its own.
#[must_use]
pub(super) fn is_index_file(name: &str) -> bool {
    if name == "segments.gen" {
        return false;
    }
    if let Some(rest) = name.strip_prefix(SEGMENTS) {
        return rest.is_empty() || rest.starts_with('_');
    }
    let Some(rest) = name.strip_prefix('_') else {
        return false;
    };
    let base_end = rest
        .find(|character: char| !(character.is_ascii_lowercase() || character.is_ascii_digit()))
        .unwrap_or(rest.len());
    if base_end == 0 {
        return false;
    }
    let after = &rest[base_end..];
    (after.starts_with('_') && after.contains('.')) || after.starts_with('.')
}

#[cfg(test)]
mod tests {
    use super::{is_index_file, radix_36, segment_name};

    #[test]
    fn names_follow_lucene_s_radix() {
        assert_eq!(radix_36(0), "0");
        assert_eq!(radix_36(35), "z");
        assert_eq!(radix_36(36), "10");
        assert_eq!(segment_name(10), "_a");
        assert_eq!(segment_name(37), "_11");
    }

    #[test]
    fn the_deleter_owns_segment_and_commit_files_only() {
        assert!(is_index_file("_0.cfs"));
        assert!(is_index_file("_a_1.del"));
        assert!(is_index_file("_3_Lucene41_0.doc"));
        assert!(is_index_file("segments_2"));
        assert!(!is_index_file("segments.gen"));
        assert!(!is_index_file("write.lock"));
        assert!(!is_index_file("_.x"));
        assert!(!is_index_file("notes.txt"));
    }
}
