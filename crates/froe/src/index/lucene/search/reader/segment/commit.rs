//! How a reader finds its commit: `SegmentInfos.FindSegmentsFile` over a
//! directory that does not change while it is read, and `SegmentInfos.read`
//! of the commit it settles on.
//!
//! Lucene 4.7.2's `SegmentInfos.java` specifies it; plan 0013's tasks 1339
//! and 1342 settled what is left of its retry loop offline (QI §5.13).

use std::io::{Cursor, Read};

use super::{SearchDirectory, from_lucene, index_error};
use crate::index::IndexError;
use crate::index::lucene::read::{LuceneReadError, Reader};
use crate::index::lucene::search::api::SearchError;
use crate::index::lucene::segments::{
    CommitFile, SEGMENTS_FILE_PREFIX, SEGMENTS_GEN_FILE_NAME, SEGMENTS_GEN_FORMAT,
    generation_from_commit_file_name, is_commit_file_name, read_commit_file,
};

/// `SegmentInfos.defaultGenLookaheadCount`: how many generations past the
/// chosen one `FindSegmentsFile` tries before giving up.
const GENERATION_LOOKAHEAD: i64 = 10;

/// `IndexFileNames.fileNameFromGeneration("segments", "", generation)`:
/// `segments` for generation 0, otherwise `segments_` and the generation
/// in base 36 (`Long.toString(gen, Character.MAX_RADIX)`, lower case).
pub(crate) fn commit_file_name(generation: i64) -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if generation == 0 {
        return SEGMENTS_FILE_PREFIX.to_owned();
    }
    let mut digits = Vec::new();
    let mut rest = generation.unsigned_abs();
    while rest > 0 {
        digits.push(char::from(DIGITS[(rest % 36) as usize]));
        rest /= 36;
    }
    if generation < 0 {
        digits.push('-');
    }
    let digits: String = digits.into_iter().rev().collect();
    format!("{SEGMENTS_FILE_PREFIX}_{digits}")
}

/// `FindSegmentsFile`'s `genB`: the generation a coherent `segments.gen`
/// names, `-1` when the file cannot be opened, is cut short or its two
/// copies disagree.
///
/// Lucene opens it with `directory.openInput`, which Oak's `OakDirectory`
/// answers by child node, listed or not, and ignores the `IOException`
/// of a file that is absent or does not open (`catch (IOException e)`).
///
/// # Errors
///
/// A format other than `FORMAT_SEGMENTS_GEN_CURRENT`: Lucene raises
/// `IndexFormatTooNewException`, a `CorruptIndexException` it rethrows
/// rather than ignores, so the reader does not open. froe's refusal of a
/// file it cannot read is kept.
fn segments_gen_generation(directory: &dyn SearchDirectory) -> Result<i64, SearchError> {
    let file = match directory.open_file(SEGMENTS_GEN_FILE_NAME) {
        Ok(file) => file,
        Err(error) if is_refusal(&error) => return Err(error),
        Err(_) => return Ok(-1),
    };
    let mut reader = Reader::new(file.reader(), SEGMENTS_GEN_FILE_NAME, file.length());
    // An `EOFException` (or any other plain `IOException`) is ignored.
    let Ok(format) = reader.read_int() else {
        return Ok(-1);
    };
    if format != SEGMENTS_GEN_FORMAT {
        return Err(SearchError::Corrupt(format!(
            "Format version is not supported (resource: {SEGMENTS_GEN_FILE_NAME}): {format} \
             (needs to be between {SEGMENTS_GEN_FORMAT} and {SEGMENTS_GEN_FORMAT})"
        )));
    }
    let (Ok(first), Ok(second)) = (reader.read_long(), reader.read_long()) else {
        return Ok(-1);
    };
    Ok(if first == second { first } else { -1 })
}

/// Whether `error` is froe's refusal rather than a Java `IOException`.
fn is_refusal(error: &SearchError) -> bool {
    matches!(
        error,
        SearchError::Refused { .. } | SearchError::NotBuilt(_)
    ) || matches!(index_error(error), Some(IndexError::Refused { .. }))
}

/// `SegmentInfos.FindSegmentsFile.run(null)` over a directory that does
/// not change while it is read, with `body` as `doBody`: `None` when no
/// generation is found (`IndexNotFoundException`).
///
/// The generation is the larger of the listing's highest `segments_N`
/// (`genA`) and a coherent `segments.gen` (`genB`). Lucene then retries
/// `doBody` on an `IOException`; offline every retry of a name answers as
/// the first did, so what is left of its loop is:
///
/// 1. `doBody(segments_G)`;
/// 2. on its second failure, when `G > 1` and the listing holds
///    `segments_(G-1)` (`fileExists`), `doBody(segments_(G-1))`;
/// 3. after the third, the look-ahead: `doBody` of the next
///    `defaultGenLookaheadCount` generations, which Oak's directory opens
///    by child node whether or not the listing names them;
/// 4. then the **first** failure is raised.
///
/// So a `segments.gen` naming a commit the directory lacks falls back to
/// the commit before it only when that one is listed; otherwise the open
/// fails, as it does in Oak, whose `IndexTracker` then marks the index bad
/// (`badIndexTracker.markBadPersistedIndex`).
///
/// Every [`SearchError`] counts as Lucene's `IOException` here. A
/// `RuntimeException` inside `doBody` would propagate at once; none of
/// the states froe reports as errors is one Oak's writer produces.
///
/// # Errors
///
/// The first `body` failure when no fallback succeeds, or a
/// `segments.gen` of another format.
pub(crate) fn find_segments_file<T>(
    directory: &dyn SearchDirectory,
    mut body: impl FnMut(&str) -> Result<T, SearchError>,
) -> Result<Option<T>, SearchError> {
    let listing = directory.file_names();
    let listed = listing
        .iter()
        .filter(|name| is_commit_file_name(name))
        .filter_map(|name| generation_from_commit_file_name(name))
        .max()
        .unwrap_or(-1);
    let generation = listed.max(segments_gen_generation(directory)?);
    if generation == -1 {
        return Ok(None);
    }
    let first = match body(&commit_file_name(generation)) {
        Ok(found) => return Ok(Some(found)),
        Err(error) => error,
    };
    if generation > 1 {
        let previous = commit_file_name(generation - 1);
        if listing.contains(&previous)
            && let Ok(found) = body(&previous)
        {
            return Ok(Some(found));
        }
    }
    for step in 1..=GENERATION_LOOKAHEAD {
        let Some(ahead) = generation.checked_add(step) else {
            break;
        };
        if let Ok(found) = body(&commit_file_name(ahead)) {
            return Ok(Some(found));
        }
    }
    Err(first)
}

/// `SegmentInfos.read(directory, commit_name)`: the commit file and every
/// `.si` it names, each opened by name (`openInput`), listed or not.
///
/// # Errors
///
/// A commit or `.si` that is absent or malformed.
pub(crate) fn read_commit(
    directory: &dyn SearchDirectory,
    commit_name: &str,
) -> Result<CommitFile, SearchError> {
    let file = directory.open_file(commit_name)?;
    let mut reader = Reader::new(file.reader(), commit_name, file.length());
    read_commit_file(&mut reader, commit_name, |info_name| {
        let file = directory
            .open_file(info_name)
            .map_err(|error| LuceneReadError::Source {
                file: info_name.to_owned(),
                details: error.to_string(),
            })?;
        let length = file.length();
        let mut bytes = Vec::new();
        file.reader()
            .take(length)
            .read_to_end(&mut bytes)
            .map_err(|error| LuceneReadError::Source {
                file: info_name.to_owned(),
                details: error.to_string(),
            })?;
        Ok(Reader::new(Cursor::new(bytes), info_name, length))
    })
    .map_err(from_lucene)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::lucene::search::reader::segment::tests::fixture;
    use crate::index::lucene::search::reader::segment::{
        CompositeSegments, IndexFile, MemoryDirectory,
    };

    /// A directory whose listing leaves out some of its files, which it still
    /// opens by name — as Oak's does for a child node `dirListing` omits.
    struct Unlisted<'a> {
        inner: &'a MemoryDirectory,
        hidden: &'a [&'a str],
    }

    impl SearchDirectory for Unlisted<'_> {
        fn file_names(&self) -> Vec<String> {
            self.inner
                .file_names()
                .into_iter()
                .filter(|name| !self.hidden.contains(&name.as_str()))
                .collect()
        }

        fn open_file(&self, name: &str) -> Result<Box<dyn IndexFile + '_>, SearchError> {
            self.inner.open_file(name)
        }
    }

    /// A directory whose listing names files it does not hold, which fail
    /// to open as Oak's `FileNotFoundException`.
    struct Overlisted<'a> {
        inner: &'a MemoryDirectory,
        extra: &'a [&'a str],
    }

    impl SearchDirectory for Overlisted<'_> {
        fn file_names(&self) -> Vec<String> {
            let mut names = self.inner.file_names();
            names.extend(self.extra.iter().map(|name| (*name).to_owned()));
            names
        }

        fn open_file(&self, name: &str) -> Result<Box<dyn IndexFile + '_>, SearchError> {
            self.inner.open_file(name)
        }
    }

    /// `segments.gen` is opened by name whether or not the listing names
    /// it, and a listed one that does not open is ignored (Lucene's
    /// `catch (IOException e)` around `openInput`).
    #[test]
    fn segments_gen_is_opened_by_name_and_its_open_failure_ignored() {
        // Unlisted and two ahead of the listing: it is still read, so the
        // commit it names is tried, nothing falls back, and the open fails.
        let directory = with_segments_gen(segments_gen(-2, 22, 22));
        let hidden = [SEGMENTS_GEN_FILE_NAME];
        let unlisted = Unlisted {
            inner: &directory,
            hidden: &hidden,
        };
        assert!(matches!(
            opened_generation(&unlisted),
            Err(SearchError::Io(_))
        ));
        // Listed but absent: ignored, and the listing's commit opens.
        let mut directory = fixture("lucene-incremental/merge/20");
        directory.files.remove(SEGMENTS_GEN_FILE_NAME);
        let extra = [SEGMENTS_GEN_FILE_NAME];
        let overlisted = Overlisted {
            inner: &directory,
            extra: &extra,
        };
        assert_eq!(opened_generation(&overlisted).expect("opens"), Some(20));
    }

    /// `merge/20` (generation 20, `segments_k`) with its `segments.gen`
    /// replaced.
    fn with_segments_gen(bytes: Vec<u8>) -> MemoryDirectory {
        let mut directory = fixture("lucene-incremental/merge/20");
        directory
            .files
            .insert(SEGMENTS_GEN_FILE_NAME.to_owned(), bytes);
        directory
    }

    /// The generation the composite opened, or the error.
    fn opened_generation(directory: &dyn SearchDirectory) -> Result<Option<i64>, SearchError> {
        CompositeSegments::open(directory)
            .map(|composite| composite.map(|composite| composite.commit().generation))
    }

    /// `segments.gen`'s bytes: the format, then the generation twice.
    fn segments_gen(format: i32, first: i64, second: i64) -> Vec<u8> {
        [
            format.to_be_bytes().as_slice(),
            &first.to_be_bytes(),
            &second.to_be_bytes(),
        ]
        .concat()
    }

    #[test]
    fn commit_file_names_are_lucene_s() {
        assert_eq!(commit_file_name(0), "segments");
        assert_eq!(commit_file_name(1), "segments_1");
        assert_eq!(commit_file_name(20), "segments_k");
        assert_eq!(commit_file_name(36), "segments_10");
        assert_eq!(commit_file_name(i64::MAX), "segments_1y2p0ij32e8e7");
    }

    /// `FindSegmentsFile.run` offline: the larger of the listing's and a
    /// coherent `segments.gen`'s generation; on failure the listed previous
    /// generation (only above generation 1), then the look-ahead by name;
    /// otherwise the first failure.
    #[test]
    fn the_commit_is_found_as_find_segments_file_finds_it() {
        // A `segments.gen` one ahead of the listing: its commit is absent, and
        // the listed one before it opens.
        assert_eq!(
            opened_generation(&with_segments_gen(segments_gen(-2, 21, 21))).expect("a fallback"),
            Some(20)
        );
        // Two ahead: the one before it is not listed either, and the
        // look-ahead finds nothing — the first failure is raised.
        assert!(matches!(
            opened_generation(&with_segments_gen(segments_gen(-2, 22, 22))),
            Err(SearchError::Io(_))
        ));
        // Behind the listing, disagreeing copies, or cut short: the listing's.
        for bytes in [
            segments_gen(-2, 3, 3),
            segments_gen(-2, 21, 22),
            segments_gen(-2, 21, 21)[..12].to_vec(),
            vec![0xff, 0xff],
        ] {
            assert_eq!(
                opened_generation(&with_segments_gen(bytes)).expect("the listing's"),
                Some(20)
            );
        }
        // Another format is `IndexFormatTooNewException`, which fails the open.
        match opened_generation(&with_segments_gen(segments_gen(-3, 20, 20))) {
            Err(SearchError::Corrupt(message)) => assert_eq!(
                message,
                "Format version is not supported (resource: segments.gen): -3 (needs to be between \
             -2 and -2)"
            ),
            other => panic!("{other:?}"),
        }

        // A corrupt latest commit falls back to the listed one before it.
        let mut directory = fixture("lucene-incremental/merge/20");
        directory
            .files
            .insert(commit_file_name(21), b"not a commit".to_vec());
        assert_eq!(opened_generation(&directory).expect("a fallback"), Some(20));
        // So does a commit whose segment cannot be opened: generation 20 needs
        // `_k`, which is gone, and generation 19 (`merge/19`) does not.
        let mut directory = fixture("lucene-incremental/merge/20");
        let earlier = fixture("lucene-incremental/merge/19");
        directory.files.insert(
            commit_file_name(19),
            earlier.files[&commit_file_name(19)].clone(),
        );
        directory.files.remove("_k.cfs");
        assert_eq!(opened_generation(&directory).expect("a fallback"), Some(19));
        // As does a `_k` whose compound file is cut short.
        let mut directory = fixture("lucene-incremental/merge/20");
        directory.files.insert(
            commit_file_name(19),
            earlier.files[&commit_file_name(19)].clone(),
        );
        let cfs = directory.files.get_mut("_k.cfs").expect("_k.cfs");
        let cut = cfs.len() / 2;
        cfs.truncate(cut);
        assert_eq!(opened_generation(&directory).expect("a fallback"), Some(19));

        // Generation 1 has no previous to fall back to, even with a bare
        // `segments` (generation 0) present.
        let mut directory = fixture("lucene-4-7-sample-index");
        let good = directory.files[&commit_file_name(1)].clone();
        directory
            .files
            .insert(commit_file_name(1), b"not a commit".to_vec());
        directory.files.insert(commit_file_name(0), good);
        assert!(opened_generation(&directory).is_err());

        // The look-ahead opens a commit by name that the listing leaves out.
        let directory = with_segments_gen(segments_gen(-2, 19, 19));
        let hidden = ["segments_k"];
        let unlisted = Unlisted {
            inner: &directory,
            hidden: &hidden,
        };
        assert_eq!(opened_generation(&unlisted).expect("ahead"), Some(20));

        // Nothing to find: no reader.
        assert_eq!(
            opened_generation(&MemoryDirectory::default()).expect("nothing"),
            None
        );
        // A `segments.gen` alone: incoherent, nothing is found; coherent, its
        // commit is missing and the open fails.
        let mut gen_only = MemoryDirectory::default();
        gen_only
            .files
            .insert(SEGMENTS_GEN_FILE_NAME.to_owned(), segments_gen(-2, 21, 22));
        assert_eq!(opened_generation(&gen_only).expect("nothing"), None);
        gen_only
            .files
            .insert(SEGMENTS_GEN_FILE_NAME.to_owned(), segments_gen(-2, 21, 21));
        assert!(matches!(
            opened_generation(&gen_only),
            Err(SearchError::Io(_))
        ));
    }
}
