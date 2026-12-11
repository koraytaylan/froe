//! The clean-room differential harness, Rust side (docs/clean-room/harness.md).
//!
//! Probe programs under `tests/fixtures/clean-room/` run in the pinned
//! image through `run-probe.sh` and record what Java did as TSV vector
//! files (optionally gzip-compressed). This module loads those files and
//! compares a Rust implementation against them field by field — result,
//! exception class and exception message — reporting the first
//! divergences by case id. A test binary includes it with `mod clean_room;`.
//!
//! Written clean-room; no JDK or prior-port source consulted.

#![allow(
    dead_code,
    reason = "each test binary that includes the harness uses a different part of it"
)]

pub mod escape;
pub mod gzip;
pub mod vectors;

use std::path::{Path, PathBuf};

pub use vectors::{Case, Outcome, VectorFile};

/// The probe and vector tree, `tests/fixtures/clean-room`.
pub fn fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/clean-room")
}

/// Loads a vector file by its path under [`fixture_root`], inflating it
/// first when the name ends in `.gz`. Panics with the reason on any
/// failure: a vector file that will not load is a broken fixture.
pub fn load(relative_path: &str) -> VectorFile {
    let path = fixture_root().join(relative_path);
    let bytes =
        std::fs::read(&path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    let is_compressed = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("gz"));
    let bytes = if is_compressed {
        gzip::gunzip(&bytes)
            .unwrap_or_else(|error| panic!("gunzip {}: {}", path.display(), error.0))
    } else {
        bytes
    };
    let text = String::from_utf8(bytes).unwrap_or_else(|_| panic!("{relative_path}: not UTF-8"));
    VectorFile::parse(relative_path, &text).unwrap_or_else(|reason| panic!("{reason}"))
}

/// Compares `implementation` against every `*.tsv.gz` in `directory` (an
/// uncommitted full parity corpus, process.md §4.5), in path order, and
/// returns the number of cases. Panics on the first nonconforming file.
pub fn compare_directory(
    directory: &str,
    mut implementation: impl FnMut(&Case) -> Outcome,
) -> usize {
    let mut files: Vec<PathBuf> = std::fs::read_dir(directory)
        .unwrap_or_else(|error| panic!("read {directory}: {error}"))
        .map(|entry| entry.expect("a directory entry").path())
        .filter(|path| path.to_string_lossy().ends_with(".tsv.gz"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no corpus files in {directory}");
    let mut cases = 0;
    for path in files {
        let file = load(path.to_str().expect("a UTF-8 path"));
        cases += file.cases.len();
        file.compare(&mut implementation).assert_conforms();
    }
    cases
}

/// Lines of the probe sources under `directory` that use a marker of
/// non-public API, as `path:line: text`. The markers are
/// `forbidden-probe-patterns.txt`, the list `lint-probes.sh` also reads,
/// matched as fixed strings.
pub fn forbidden_probe_lines(directory: &Path) -> Vec<String> {
    let patterns = std::fs::read_to_string(fixture_root().join("forbidden-probe-patterns.txt"))
        .expect("read forbidden-probe-patterns.txt");
    let patterns: Vec<&str> = patterns.lines().filter(|line| !line.is_empty()).collect();
    let mut findings = Vec::new();
    for probe in probe_sources(directory) {
        let source = std::fs::read_to_string(&probe).expect("read probe source");
        for (index, line) in source.lines().enumerate() {
            if patterns.iter().any(|pattern| line.contains(pattern)) {
                findings.push(format!("{}:{}: {line}", probe.display(), index + 1));
            }
        }
    }
    findings
}

/// Every `*.java` file under `directory`, recursively, in path order.
pub fn probe_sources(directory: &Path) -> Vec<PathBuf> {
    let mut sources = Vec::new();
    let mut pending = vec![directory.to_path_buf()];
    while let Some(next) = pending.pop() {
        for entry in std::fs::read_dir(&next).expect("read fixture directory") {
            let path = entry.expect("read directory entry").path();
            if path.is_dir() {
                pending.push(path);
            } else if path
                .extension()
                .is_some_and(|extension| extension == "java")
            {
                sources.push(path);
            }
        }
    }
    sources.sort();
    sources
}
