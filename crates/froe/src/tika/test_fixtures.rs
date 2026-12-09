//! The unit tests' access to the vector directories under
//! `tests/fixtures/tika/`.
//!
//! A directory's files live in `<directory>.pack.zip`
//! (`tests/fixtures/tika/generator/pack_fixtures.py`): a deflated zip whose
//! one entry is a stored zip of the files by relative path, both read with
//! froe's own `ZipInputStream` port. Without a pack (after
//! `pack_fixtures.py expand` and deleting it), the loose files are read.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// `tests/fixtures/tika`.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tika")
}

/// Every file of `tests/fixtures/tika/<directory>` but its `README.md`,
/// by path relative to it (`/`-separated).
pub(crate) fn files(directory: &str) -> BTreeMap<String, Vec<u8>> {
    let pack = root().join(format!("{directory}.pack.zip"));
    let files = if pack.exists() {
        let outer = crate::tika::zip::read_archive(&std::fs::read(&pack).expect("the pack"))
            .expect("a pack archive");
        let [(_, inner)] = <[_; 1]>::try_from(outer).expect("one inner archive");
        crate::tika::zip::read_archive(&inner)
            .expect("an inner archive")
            .into_iter()
            .collect()
    } else {
        let mut files = BTreeMap::new();
        read_loose(&root().join(directory), "", &mut files);
        files
    };
    assert!(!files.is_empty(), "no files for {directory}");
    files
}

/// One file of `tests/fixtures/tika/<directory>`.
pub(crate) fn file(directory: &str, name: &str) -> Vec<u8> {
    files(directory)
        .remove(name)
        .unwrap_or_else(|| panic!("{directory}/{name}"))
}

/// One text file of `tests/fixtures/tika/<directory>`.
pub(crate) fn text(directory: &str, name: &str) -> String {
    String::from_utf8(file(directory, name)).expect("a UTF-8 fixture")
}

/// Every file under `directory` but `README.md`, recursively, keyed by
/// `prefix` and its path relative to `directory`.
fn read_loose(directory: &Path, prefix: &str, files: &mut BTreeMap<String, Vec<u8>>) {
    for entry in std::fs::read_dir(directory).expect("the fixture directory") {
        let path = entry.expect("a directory entry").path();
        let name = format!(
            "{prefix}{}",
            path.file_name().unwrap_or_default().to_string_lossy()
        );
        if path.is_dir() {
            read_loose(&path, &format!("{name}/"), files);
        } else if name != "README.md" {
            files.insert(name, std::fs::read(&path).expect("a fixture file"));
        }
    }
}
