//! Exercise process death in a separate test executable. Spawning a child
//! while a parallel test holds a file lock can temporarily extend that lock
//! past the guard's lifetime and interfere with immediate reacquisition.

use froe_export::output_file::StagedExport;
use std::fs;
use std::io::Write;
use std::path::PathBuf;

#[test]
fn interrupted_export_leaves_only_a_temporary_and_can_retry() {
    const CHILD: &str = "FROE_TEST_INTERRUPTED_EXPORT_DIR";
    if let Some(root) = std::env::var_os(CHILD) {
        let root = PathBuf::from(root);
        let stage =
            StagedExport::create(&root.join("repo"), &root.join("nodes.jsonl")).expect("stage");
        stage.file().write_all(b"partial").expect("write");
        // Skip destructors as a killed exporter would.
        std::process::exit(42);
    }
    let root = std::env::temp_dir().join(format!("froe-stage-interrupt-{}", std::process::id()));
    fs::create_dir(&root).expect("fresh test directory");
    fs::create_dir(root.join("repo")).expect("create repository");
    let status = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .arg("interrupted_export_leaves_only_a_temporary_and_can_retry")
        .env(CHILD, &root)
        .status()
        .expect("run child");
    assert_eq!(status.code(), Some(42));
    let target = root.join("nodes.jsonl");
    assert!(!target.exists());
    let leftover = fs::read_dir(&root)
        .expect("entries")
        .map(|entry| entry.expect("entry").path())
        .find(|path| path.is_file())
        .expect("leftover");
    assert_eq!(fs::read(&leftover).expect("partial"), b"partial");
    let retry = StagedExport::create(&root.join("repo"), &target).expect("retry");
    retry.file().write_all(b"complete").expect("write");
    retry.publish().expect("publish");
    assert_eq!(fs::read(&target).expect("read"), b"complete");
    assert!(
        leftover.exists(),
        "a retry must not sweep other writers' stages"
    );
    fs::remove_dir_all(root).expect("cleanup");
}
