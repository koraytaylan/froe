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

#[test]
fn checkpoint_commands_validate_the_head_before_writable_startup() {
    let directory = TestDirectory::new("checkpoint-invalid-journal");
    let path = &directory.path;
    for bytes in [
        "not-a-revision root 1\n",
        "00000000-0000-4000-a000-000000000000:1 root 1\n",
    ] {
        std::fs::write(path.join("journal.log"), bytes).unwrap();
        for action in ["create", "remove-all"] {
            let result = checkpoint(path, action, &[]);
            assert!(!result.status.success(), "{result:?}");
            assert_eq!(std::fs::read_dir(path).unwrap().count(), 1);
            assert_eq!(
                std::fs::read_to_string(path.join("journal.log")).unwrap(),
                bytes
            );
        }
    }

    // Even when taking the existing lock is harmless, an unresolved
    // revision must not trigger a manifest upgrade or archive recovery.
    std::fs::write(path.join("repo.lock"), []).unwrap();
    std::fs::write(path.join("manifest"), "store.version=1\n").unwrap();
    let result = checkpoint(path, "remove-unreferenced", &[]);
    assert!(!result.status.success(), "{result:?}");
    assert_eq!(
        std::fs::read_to_string(path.join("manifest")).unwrap(),
        "store.version=1\n"
    );
    assert_eq!(std::fs::read_dir(path).unwrap().count(), 3);
}
