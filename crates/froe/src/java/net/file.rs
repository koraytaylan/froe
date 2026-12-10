//! `java.io.File`'s pathname normalisation on the image's Unix file
//! system, as `new File(path).getPath()` shows it.
//!
//! Spec: `docs/clean-room/spec-java-net-uri-url.md` §6; reference: the
//! `java.io.File` Javadoc (class description, "Pathname normalization").
//! Probe corpus: `tests/fixtures/clean-room/wp12-java-net/file.tsv.gz`.
//! Written clean-room; no JDK or prior-port source consulted.

const SLASH: u16 = b'/' as u16;

/// The normalised pathname: every run of `/` becomes one, and a trailing
/// `/` goes unless the whole path is `/`. Nothing else changes: `.` and
/// `..` stay, NUL and unpaired surrogates included.
pub(crate) fn normalize_file_path(path: &[u16]) -> Vec<u16> {
    let mut out: Vec<u16> = Vec::with_capacity(path.len());
    for &unit in path {
        if unit == SLASH && out.last() == Some(&SLASH) {
            continue;
        }
        out.push(unit);
    }
    if out.len() > 1 && out.last() == Some(&SLASH) {
        out.pop();
    }
    out
}
