//! `File.exists` for the names that split a `mapping` against what the
//! Sling process of the pinned image answered (`image-file-exists.txt`,
//! written by `gen-image-fs/dump.sh`).

use super::super::image_files::file_exists;
use super::harness::{fixture_directory, unescape};

#[test]
fn file_exists_matches_the_image() {
    let text = std::fs::read_to_string(fixture_directory().join("image-file-exists.txt"))
        .expect("image-file-exists.txt");
    let mut checked = 0;
    let mut host = 0;
    let mut failures = Vec::new();
    for line in text.lines().filter(|line| !line.starts_with('#')) {
        let (name, expected) = line.rsplit_once('\t').expect("name and verdict");
        let expected = expected == "true";
        match file_exists(&unescape(name)) {
            Ok(got) if got == expected => checked += 1,
            Ok(got) => failures.push(format!("{name}: java {expected}, froe {got}")),
            Err(_) => host += 1,
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    // The refused names walk onto the deployment's file system: anywhere
    // outside the JDK and the bundles (`data/image/README.md`).
    assert!(checked >= 100, "{checked} names checked");
    assert!(host <= 560, "{host} names refused as the deployment's");
}
