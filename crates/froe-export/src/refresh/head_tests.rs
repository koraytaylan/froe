//! Refresh authorization and head changes without content changes.

use super::*;
use crate::parquet::read_export_provenance;
use froe::writer::store_writer::WritableRepository;

#[test]
fn a_refresh_refuses_an_unconfirmed_rewind() {
    let directory = TestDirectory::new("rewind");
    let store = directory.store();
    populate_first(&store);
    let journal = store.join("journal.log");
    let mut older = std::fs::read(&journal).unwrap();
    populate_second(&store);
    let revision = full_export(&store, "/content", None, &directory.export(), None);
    older.extend_from_slice(b"torn");
    std::fs::write(journal, older).unwrap();
    let repository = Repository::open(&store).unwrap();
    let error = refresh_parquet_export(
        &repository,
        "/content",
        None,
        &directory.export(),
        &ParquetExportOptions::default(),
        &mut |_| panic!("no rows may be replaced"),
    )
    .unwrap_err();
    assert!(error.to_string().contains("older head"));
    for name in [NODES_FILE_NAME, PROPERTIES_FILE_NAME] {
        let stamp = read_export_provenance(&directory.export().join(name))
            .unwrap()
            .unwrap();
        assert_eq!(stamp.revision(), revision);
    }
}

#[test]
fn an_unchanged_head_reports_current() {
    let directory = TestDirectory::new("unchanged");
    populate_first(&directory.store());
    let revision = full_export(
        &directory.store(),
        "/content",
        None,
        &directory.export(),
        None,
    );
    let before = std::fs::read(directory.export().join("nodes.parquet")).expect("read");

    assert_eq!(
        refresh(&directory.store(), "/content", None, &directory.export()),
        ParquetRefresh::Current { revision },
    );
    assert_eq!(
        std::fs::read(directory.export().join("nodes.parquet")).expect("read"),
        before,
        "a current export is not rewritten"
    );
}

#[test]
fn a_checkpoint_only_head_move_reports_current() {
    let directory = TestDirectory::new("checkpoint-only");
    populate_first(&directory.store());
    full_export(
        &directory.store(),
        "/content",
        None,
        &directory.export(),
        None,
    );

    let store = WritableRepository::open(&directory.store()).expect("open");
    froe::writer::create_checkpoint(&store, 3_600_000, &[]).expect("checkpoint");
    store.close().expect("close");
    let revision = head_revision(&directory.store());
    assert_eq!(
        refresh(&directory.store(), "/content", None, &directory.export()),
        ParquetRefresh::Current { revision },
        "a checkpoint moves the head without touching the content tree"
    );
}

thread_local! {
    pub(super) static RANGE_PLANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Refresh through the normal entry point (which reopens the repository)
/// and count entries into range planning on this test thread.
pub(super) fn expect_current(
    store: &Path,
    scope: &str,
    depth: Option<usize>,
    output: &Path,
    plans: usize,
) {
    RANGE_PLANS.set(0);
    assert_eq!(
        refresh(store, scope, depth, output),
        ParquetRefresh::Current {
            revision: head_revision(store)
        }
    );
    assert_eq!(RANGE_PLANS.get(), plans);
}

#[test]
fn equivalent_head_depends_on_both_files_and_head() {
    let directory = TestDirectory::new("equivalence");
    let store = directory.store();
    let output = directory.export();
    populate_first(&store);
    full_export(&store, "/content", None, &output, None);
    // Rebuild all records with the same projected values.
    populate_first(&store);
    let rows = [NODES_FILE_NAME, PROPERTIES_FILE_NAME]
        .map(|name| std::fs::read(output.join(name)).unwrap());
    expect_current(&store, "/content", None, &output, 1);
    expect_current(&store, "content/", None, &output, 0);
    assert!(matches!(
        refresh(&store, "/content", Some(0), &output),
        ParquetRefresh::NotReusable {
            replaceable: false,
            ..
        }
    ));
    for (name, bytes) in [NODES_FILE_NAME, PROPERTIES_FILE_NAME]
        .into_iter()
        .zip(rows)
    {
        let path = output.join(name);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        // Even an exact copy with the same embedded stamp is a new table.
        let replacement = output.join("replacement");
        std::fs::write(&replacement, bytes).unwrap();
        std::fs::rename(replacement, path).unwrap();
        expect_current(&store, "/content", None, &output, 1);
        expect_current(&store, "/content", None, &output, 0);
    }
    let cache = output.join(equivalence::NAME);
    std::fs::remove_file(&cache).unwrap();
    expect_current(&store, "/content", None, &output, 1);
    expect_current(&store, "/content", None, &output, 0);

    populate_second(&store);
    assert!(matches!(
        refresh(&store, "/content", None, &output),
        ParquetRefresh::Refreshed { .. }
    ));
    let reference = directory.path.join("reference");
    full_export(&store, "/content", None, &reference, None);
    assert_eq!(node_rows(&output), node_rows(&reference));
    assert_eq!(property_rows(&output), property_rows(&reference));
}

#[test]
fn verify_rows_decodes_a_cached_equivalent_head() {
    let directory = TestDirectory::new("equivalent-corrupt-rows");
    let store = directory.store();
    let output = directory.export();
    populate_first(&store);
    full_export(&store, "/content", None, &output, None);
    populate_first(&store);
    expect_current(&store, "/content", None, &output, 1);
    let path = output.join(PROPERTIES_FILE_NAME);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[4..32].fill(0xff);
    // Set an explicitly distinct mtime even on a coarse-clock filesystem.
    let mut file = std::fs::File::create(path).unwrap();
    file.write_all(&bytes).unwrap();
    file.set_modified(std::time::SystemTime::UNIX_EPOCH)
        .unwrap();
    drop(file);
    expect_current(&store, "/content", None, &output, 1);
    RANGE_PLANS.set(0);
    let (outcome, _) = refresh_parquet_export_with_checks(
        &Repository::open(&store).unwrap(),
        "/content",
        None,
        &output,
        &ParquetExportOptions::default(),
        ParquetRefreshChecks {
            source_head: froe::writer::backup::SourceHeadPolicy::RequireNewest,
            verify_rows: true,
        },
        &mut |_| panic!("unexpected rewrite"),
    )
    .unwrap();
    assert!(matches!(
        outcome,
        ParquetRefresh::NotReusable {
            replaceable: true,
            ..
        }
    ));
    assert_eq!(RANGE_PLANS.get(), 0);
}

#[test]
fn an_unusable_cache_preserves_unrelated_entries() {
    let directory = TestDirectory::new("foreign-equivalence-record");
    let store = directory.store();
    let output = directory.export();
    populate_first(&store);
    full_export(&store, "/content", None, &output, None);
    populate_first(&store);
    let cache = output.join(equivalence::NAME);
    expect_current(&store, "/content", None, &output, 1);
    let mut torn = std::fs::read(&cache).unwrap();
    torn.pop();
    std::fs::write(&cache, &torn).unwrap();
    expect_current(&store, "/content", None, &output, 1);
    assert_eq!(std::fs::read(&cache).unwrap(), torn);
    std::fs::write(&cache, b"foreign").unwrap();
    expect_current(&store, "/content", None, &output, 1);
    assert_eq!(std::fs::read(&cache).unwrap(), b"foreign");

    #[cfg(unix)]
    {
        std::fs::remove_file(&cache).unwrap();
        std::os::unix::fs::symlink("missing", &cache).unwrap();
        expect_current(&store, "/content", None, &output, 1);
        assert_eq!(std::fs::read_link(&cache).unwrap(), Path::new("missing"));
        assert!(!output.join("missing").exists());
    }
}
