//! The platform loader's resources against what `ClassNameProbe.java`
//! found through a loader whose parent is the platform loader, for every
//! file of the image's run-time modules, their package directories and a
//! few odd names.
//!
//! Spec: docs/clean-room/spec-jdk-classloading.md §2.2. Written
//! clean-room; no JDK (`HotSpot` included) or prior-port source consulted.

use super::super::tables::{Loader, Provider, tables};
use super::super::{boot_delegated, resource_package};
use super::builtin_resource;
use crate::clean_room::{self, Case, Outcome};

/// Files the platform loader finds that froe does not carry: misc
/// resources of `java.base` that no name `oak-lucene` resolves reaches
/// (`only_carried_files_differ_and_none_is_reachable`).
const NOT_CARRIED: &[&str] = &["META-INF/services/java.nio.file.spi.FileSystemProvider"];

fn platform(case: &Case) -> Outcome {
    let name = case.input_text().expect("escaped input");
    match builtin_resource(&name, &[Loader::Boot, Loader::Platform]) {
        None => Outcome::returned("absent"),
        Some(bytes) => {
            let head = crate::clean_room::escape::encode_hex(&bytes[..bytes.len().min(4)]);
            Outcome::returned(&format!("found:{head}"))
        }
    }
}

/// Whether the table has to answer for `name`: a name in a package the
/// table records, a name outside every recorded package, or any name
/// `oak-lucene`'s loader can ask the built-in loaders for (by boot
/// delegation, or through a package wired to the system bundle). The
/// table records only the packages that loader reaches, so a class of an
/// unrecorded package (`javax.crypto`, say) is out of scope.
fn in_scope(name: &str) -> bool {
    let package = resource_package(name);
    tables().jdk_packages.contains_key(&package)
        || boot_delegated(&package)
        || tables().wires.get(package.as_str()) == Some(&Provider::System)
        || std::path::Path::new(name)
            .extension()
            .is_none_or(|extension| extension != "class")
}

#[test]
fn platform_resources_are_found_as_in_the_image() {
    let file = clean_room::load("wp14-jdk-classloading/resources.tsv.gz");
    let mut failures = Vec::new();
    let mut skipped = 0;
    for case in &file.cases {
        let name = case.input_text().expect("escaped input");
        if NOT_CARRIED.contains(&name.as_str()) || !in_scope(&name) {
            skipped += 1;
            continue;
        }
        let actual = platform(case);
        if actual != case.expected {
            failures.push(format!(
                "{} (line {}): image {:?}, froe {actual:?}",
                case.identifier, case.line, case.expected
            ));
        }
    }
    assert!(file.cases.len() - skipped > 15_000, "{skipped} skipped");
    assert!(
        failures.is_empty(),
        "{} differ:\n{}",
        failures.len(),
        failures
            .iter()
            .take(40)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn only_carried_files_differ_and_none_is_reachable() {
    let file = clean_room::load("wp14-jdk-classloading/resources.tsv.gz");
    for name in NOT_CARRIED {
        let case = file
            .cases
            .iter()
            .find(|case| case.input_text().as_deref() == Ok(*name))
            .expect("probed");
        assert_ne!(case.expected, Outcome::returned("absent"), "{name}");
        // `oak-lucene`'s loader asks the built-in loaders for it only by
        // boot delegation or through a package wired to the system bundle.
        let package = resource_package(name);
        assert!(!boot_delegated(&package), "{name}");
        assert_ne!(
            tables().wires.get(package.as_str()),
            Some(&Provider::System),
            "{name}"
        );
    }
}
