//! Reading the language-analysis fixtures, whose data files `compact.py`
//! bundles into one zlib-compressed `data.z` per directory.
//!
//! The bundles inflate through the crate's own `java.util.zip.Inflater`
//! port (`froe::zlib`). Shared by the integration tests and, through
//! `#[path]`, by the crate's own unit tests (where `froe` names the crate
//! itself, see `lib.rs`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// The fixture tree.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/lucene-language")
}

/// One directory's `data.z`, unpacked: relative path to bytes.
type Bundle = HashMap<String, Vec<u8>>;

/// The `data.z` of a top-level fixture directory, inflated once.
fn bundle(directory: &str) -> Option<Arc<Bundle>> {
    static BUNDLES: OnceLock<Mutex<HashMap<String, Option<Arc<Bundle>>>>> = OnceLock::new();
    let mut bundles = BUNDLES
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    bundles
        .entry(directory.to_owned())
        .or_insert_with(|| {
            let packed = std::fs::read(root().join(directory).join("data.z")).ok()?;
            let archive =
                zlib(&packed).unwrap_or_else(|error| panic!("inflate {directory}/data.z: {error}"));
            let mut files = HashMap::new();
            let mut at = 0;
            while at < archive.len() {
                let newline = at
                    + archive[at..]
                        .iter()
                        .position(|&byte| byte == b'\n')
                        .expect("an entry header");
                let header = std::str::from_utf8(&archive[at..newline]).expect("a UTF-8 header");
                let (name, length) = header.split_once('\t').expect("name and length");
                let length: usize = length.parse().expect("a length");
                let start = newline + 1;
                files.insert(name.to_owned(), archive[start..start + length].to_vec());
                at = start + length;
            }
            Some(Arc::new(files))
        })
        .clone()
}

/// A fixture's bytes by its path under the tree: the file itself, or its
/// entry in its top-level directory's `data.z`.
pub(crate) fn fixture_bytes(relative: &str) -> Option<Vec<u8>> {
    if let Ok(bytes) = std::fs::read(root().join(relative)) {
        return Some(bytes);
    }
    let (directory, rest) = relative.split_once('/')?;
    bundle(directory)?.get(rest).cloned()
}

/// A fixture's text (UTF-8); it must exist.
pub(crate) fn fixture_text(relative: &str) -> String {
    let bytes = fixture_bytes(relative).unwrap_or_else(|| panic!("no fixture {relative}"));
    String::from_utf8(bytes).unwrap_or_else(|_| panic!("{relative} is not UTF-8"))
}

/// The data files directly in a top-level fixture directory, by name.
pub(crate) fn fixture_names(directory: &str) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(root().join(directory))
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    if let Some(bundle) = bundle(directory) {
        names.extend(bundle.keys().filter(|name| !name.contains('/')).cloned());
    }
    names.sort();
    names
}

/// The most a bundle may inflate to.
const BUNDLE_LIMIT: usize = 1 << 30;

/// Inflates a zlib stream, which must end with a matching Adler-32.
fn zlib(data: &[u8]) -> Result<Vec<u8>, String> {
    match froe::zlib::inflate(data, froe::zlib::Wrapper::Zlib, BUNDLE_LIMIT) {
        Ok(froe::zlib::InflateOutcome::Finished { output, .. }) => Ok(output),
        Ok(outcome) => Err(format!("incomplete zlib stream: {outcome:?}")),
        Err(error) => Err(error.to_string()),
    }
}
