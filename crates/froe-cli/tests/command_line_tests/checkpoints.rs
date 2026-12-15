//! Checkpoint commands operate on existing repositories only.

use super::{TestDirectory, populate};
use std::path::Path;
use std::process::{Command, Output};

fn checkpoint(store: &Path, action: &str, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_froe"))
        .args(["checkpoint", action])
        .arg(store)
        .args(args)
        .arg("--yes")
        .output()
        .expect("run checkpoint command")
}

#[test]
fn checkpoint_commands_leave_missing_and_empty_destinations_untouched() {
    let directory = TestDirectory::new("checkpoint-missing");
    let store = directory.path.join("missing");
    let invalid = checkpoint(&store, "create", &["--lifetime-milliseconds", "0"]);
    assert!(!invalid.status.success());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("lifetime must be positive"));
    assert!(!store.exists());

    for (action, args) in [
        ("create", &[][..]),
        ("remove", &["absent"][..]),
        ("remove-all", &[][..]),
        ("remove-unreferenced", &[][..]),
    ] {
        for path in [&store, &directory.path] {
            let output = checkpoint(path, action, args);
            assert!(!output.status.success(), "{action}");
            assert!(
                String::from_utf8_lossy(&output.stderr).contains("existing store"),
                "{output:?}"
            );
            assert_eq!(std::fs::read_dir(&directory.path).unwrap().count(), 0);
        }
    }
}

#[test]
fn checkpoint_creation_and_removal_still_persist_in_existing_stores() {
    let directory = TestDirectory::new("checkpoint-existing");
    populate(&directory.path);
    let created = checkpoint(&directory.path, "create", &[]);
    assert!(created.status.success(), "{created:?}");
    for count in [1, 0] {
        let removed = checkpoint(&directory.path, "remove-all", &[]);
        assert!(removed.status.success(), "{removed:?}");
        assert_eq!(
            String::from_utf8(removed.stdout).unwrap().trim(),
            format!("removed {count} checkpoints")
        );
    }
}
