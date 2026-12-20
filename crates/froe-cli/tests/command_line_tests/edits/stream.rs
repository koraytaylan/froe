//! A completed edit cannot be undone by errors while reporting its result.

#[cfg(unix)]
#[test]
fn a_closed_json_result_stream_preserves_the_published_edit() {
    use std::io::Read as _;
    use std::process::{Command, Stdio};

    use super::{edit_store, froe, head};

    let (directory, store) = edit_store("edit-closed-json-stream");
    let before = head(&store);
    let batch = directory.path.join("many-properties.jsonl");
    let stderr_path = directory.path.join("stderr.txt");
    // The report must exceed the pipe capacity, so even a writer that runs
    // ahead of the reader cannot complete before the reader closes it.
    let long_name = "p".repeat(64 * 1024);
    {
        use std::io::Write as _;
        let mut file = std::fs::File::create(&batch).expect("create batch");
        for index in 0..20 {
            writeln!(
                file,
                r#"{{"op":"set","path":"/content/page","property":"{long_name}{index}","value":{{"type":"String","value":"saved"}}}}"#
            )
            .expect("write batch");
        }
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_froe"))
        .arg("apply")
        .arg(&store)
        .arg(&batch)
        .args(["--yes", "--silent", "--output", "json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(std::fs::File::create(&stderr_path).expect("capture stderr"))
        .spawn()
        .expect("run edit");
    let mut reader = child.stdout.take().expect("stdout");
    let mut prefix = [0; 512];
    let prefix_result = reader.read_exact(&mut prefix);
    drop(reader);

    let status = child.wait().expect("wait for edit");
    let warning = std::fs::read_to_string(stderr_path).expect("utf-8 warning");
    assert!(status.success(), "{status:?}: {warning}");
    assert!(prefix_result.is_ok(), "{prefix_result:?}: {warning}");
    assert!(prefix.starts_with(b"{\"dry_run\":false"));
    let after = head(&store);
    assert_ne!(after, before);
    assert!(
        warning.contains(&format!("edit committed at {after}")),
        "{warning}"
    );
    assert_eq!(
        warning.matches("Could not write the result").count(),
        1,
        "{warning}"
    );
    let property_name = format!("{long_name}19");
    let saved = froe(
        &["get", "/content/page", "--property", &property_name],
        &store,
        None,
    );
    assert!(saved.success, "{}", saved.stderr);
    assert_eq!(saved.stdout, "{\"type\":\"String\",\"value\":\"saved\"}\n");
    let repository = froe::Repository::open(&store).expect("reopen");
    assert!(
        repository
            .archives()
            .iter()
            .all(|archive| archive.index().is_some())
    );
}
