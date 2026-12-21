use super::{edit_store, froe, head};

const NAME: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

fn set(identifier: &str) -> String {
    format!(
        r#"{{"op":"set","path":"/content/page","property":"data","value":{{"type":"Binary","value":{{"external":"{identifier}"}}}}}}"#
    )
}

#[test]
fn explicit_external_records_must_resolve_before_publication() {
    let (directory, store) = edit_store("checked-external");
    let root = directory.path.join("blobs");
    let bucket = root.join("ba/78/16");
    std::fs::create_dir_all(&bucket).unwrap();
    let path = bucket.join(NAME);
    let dir = root.to_str().unwrap();
    let apply = |identifier: &str| {
        froe(
            &["apply", "-", "--yes", "--data-store", dir],
            &store,
            Some(&set(identifier)),
        )
    };
    let previous = head(&store);
    let good = format!("{NAME}#3");
    assert!(!apply(&good).success);
    assert!(!froe(&["apply", "-", "--yes"], &store, Some(&set(&good))).success);
    std::fs::write(&path, b"bad").unwrap();
    assert!(!apply(&good).success);
    std::fs::write(&path, b"abc").unwrap();
    for bad in [
        format!("{NAME}#4"),
        format!("{NAME}#x"),
        "0x61#2".to_owned(),
        "0xzz".to_owned(),
    ] {
        assert!(!apply(&bad).success);
    }
    assert_eq!(previous, head(&store));
    let applied = apply(&good);
    assert!(applied.success, "{}", applied.stderr);
    let check = || froe(&["check", "--strict", "--data-store", dir], &store, None);
    assert!(check().success);
    std::fs::write(&path, b"bad").unwrap();
    let damaged = check();
    assert!(!damaged.success);
    assert!(damaged.stdout.contains(NAME), "{}", damaged.stdout);
    std::fs::remove_file(&path).unwrap();
    assert!(!check().success);
    assert!(froe(&["check", "--strict"], &store, None).success);
    assert!(
        froe(
            &[
                "check",
                "--strict",
                "--data-store",
                dir,
                "--path",
                "/content/other"
            ],
            &store,
            None
        )
        .success
    );
}

#[test]
fn check_finds_the_revision_before_a_missing_asset_was_added() {
    let (directory, store) = edit_store("asset-history");
    let previous = froe::Repository::open(&store)
        .unwrap()
        .head_journal_entry()
        .revision_text
        .clone();
    let root = directory.path.join("blobs");
    let bucket = root.join("ba/78/16");
    std::fs::create_dir_all(&bucket).unwrap();
    let record = bucket.join(NAME);
    std::fs::write(&record, b"abc").unwrap();
    let dir = root.to_str().unwrap();
    let batch = format!(
        r#"{{"op":"add-node","path":"/content/asset","primaryType":"nt:unstructured","properties":{{"data":{{"type":"Binary","value":{{"external":"{NAME}#3"}}}}}}}}"#
    );
    let applied = froe(
        &["apply", "-", "--yes", "--data-store", dir],
        &store,
        Some(&batch),
    );
    assert!(applied.success, "{}", applied.stderr);
    std::fs::remove_file(record).unwrap();

    let check = |path: &str| {
        froe(
            &["check", "--data-store", dir, "--path", path],
            &store,
            None,
        )
    };
    let parent = check("/content");
    assert!(parent.success, "{}", parent.stdout);
    assert!(
        parent.stdout.contains(&format!(
            "latest good revision for path /content is {previous}"
        )),
        "{}",
        parent.stdout
    );
    assert!(!check("/content/asset").success);
    assert!(!froe(&["check", "--strict", "--data-store", dir], &store, None).success);
}
