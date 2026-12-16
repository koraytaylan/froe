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
