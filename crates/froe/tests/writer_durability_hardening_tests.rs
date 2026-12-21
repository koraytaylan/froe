//! Regression tests for writer durability hardening fixes.

#![allow(
    dead_code,
    reason = "the shared support module is larger than any one test binary uses"
)]

mod support;

use std::path::Path;

use froe::store::Repository;
use froe::writer::compaction::CompactionKind;
use froe::writer::index::lucene_import::{LuceneImportOptions, lucene_import};
use froe::writer::index::{ReindexOptions, WorkDirectory, reindex};
use froe::writer::store_writer::WritableRepository;
use froe::writer::{CompactionOptions, compact};
use support::lucene_import_fixtures::{Shape, TestDirectory as LuceneDir, build_store, dump};
use support::reindex_fixtures::{
    TestDirectory as ReindexDir, options as reindex_options, store_with_a_flagged_title_index,
};

#[test]
fn publication_errors_retain_the_underlying_store_error_for_callers() {
    use froe::writer::content_edit::EditError;
    use froe::{Error, RecordIdentifier, SegmentIdentifier};
    use std::error::Error as _;

    let segment = SegmentIdentifier::new(0x4000, 0xa000_0000_0000_0000);
    let head_before = RecordIdentifier::new(segment, 1);
    let head_after = RecordIdentifier::new(segment, 2);
    for error in [
        Error::PublicationUncertain {
            head_before,
            candidate: head_after,
            source: Box::new(Error::InputOutput(std::io::Error::other("close"))),
        },
        Error::CommittedButCloseFailed {
            change: Box::new(froe::error::CommittedChange {
                head_before: Some(head_before),
                head_after,
                receipt: "created checkpoint test".to_owned(),
            }),
            source: Box::new(Error::InputOutput(std::io::Error::other("trailer"))),
        },
        Error::CommittedButVerificationFailed {
            head_before,
            head_after,
            source: Box::new(Error::InputOutput(std::io::Error::other("reopen"))),
        },
    ] {
        let diagnostic = error.to_string();
        let cause = error.source().unwrap().downcast_ref::<Error>().unwrap();
        assert!(matches!(cause, Error::InputOutput(_)));
        assert!(diagnostic.contains(&cause.to_string()));
        assert_eq!(EditError::Store(error).to_string(), diagnostic);
    }
}

fn write_v1_manifest(store: &Path) {
    std::fs::write(
        store.join("manifest"),
        b"custom.property=kept\nstore.version=1\n",
    )
    .expect("install version-1 manifest");
}

fn assert_upgraded_v2_manifest_preserving_custom_property(store: &Path) {
    let manifest_text =
        std::fs::read_to_string(store.join("manifest")).expect("read upgraded manifest");
    assert!(
        manifest_text.contains("custom.property=kept"),
        "manifest upgrade must preserve existing properties: {manifest_text}"
    );
    assert!(
        manifest_text.ends_with("store.version=2\n"),
        "manifest must be upgraded to store.version=2: {manifest_text}"
    );
    Repository::open(store).expect("repository reopens cleanly after manifest upgrade");
}

#[test]
fn compaction_only_run_upgrades_version_one_manifest_to_version_two() {
    let directory = ReindexDir::new("compact-v1-manifest");
    let store = directory.store();
    {
        let writer = WritableRepository::open(&store).expect("bootstrap");
        writer.close().expect("close");
    }
    write_v1_manifest(&store);

    let outcome = compact(
        &store,
        CompactionOptions::default().with_compaction(CompactionKind::Full),
    )
    .expect("compaction-only run succeeds");
    assert!(
        outcome.compacted.is_some(),
        "expected compaction-only run to write a compacted generation"
    );
    assert_upgraded_v2_manifest_preserving_custom_property(&store);
}

#[test]
fn offline_reindex_upgrades_version_one_manifest_to_version_two() {
    let directory = ReindexDir::new("reindex-v1-manifest");
    let store = store_with_a_flagged_title_index(&directory);
    write_v1_manifest(&store);

    let outcome = reindex(&store, reindex_options(&directory)).expect("offline reindex succeeds");
    assert!(outcome.moved_the_head());
    assert_upgraded_v2_manifest_preserving_custom_property(&store);
}

#[test]
fn offline_reindex_noop_leaves_version_one_manifest_untouched() {
    let directory = ReindexDir::new("reindex-v1-noop");
    let store = store_with_a_flagged_title_index(&directory);
    // Reindex once to clear the `reindex` flag, then reset manifest to v1.
    reindex(&store, reindex_options(&directory)).expect("initial reindex");
    write_v1_manifest(&store);
    let before = std::fs::read(store.join("manifest")).expect("read v1 manifest");

    let mut opts = ReindexOptions::new();
    opts = opts.with_work_directory(WorkDirectory::OperatorNamed(directory.work()));
    let outcome = reindex(&store, opts).expect("noop reindex succeeds");
    assert!(!outcome.moved_the_head());
    assert_eq!(
        std::fs::read(store.join("manifest")).expect("read manifest after noop"),
        before,
        "a no-op reindex that writes no v2 archives must not upgrade the manifest"
    );
}

#[test]
fn lucene_import_upgrades_version_one_manifest_to_version_two() {
    let directory = LuceneDir::new("import-v1-manifest");
    let store = build_store(&directory, Shape::default());
    let input = dump(&directory, &store);
    write_v1_manifest(&store);

    let outcome =
        lucene_import(&store, &LuceneImportOptions::new(input)).expect("lucene import succeeds");
    assert!(outcome.moved_the_head());
    assert_upgraded_v2_manifest_preserving_custom_property(&store);
}

#[test]
fn residue_sweep_rewrite_upgrades_version_one_manifest_to_version_two() {
    use froe::writer::{
        ChildNodesToWrite, CompactionAction, GarbageCollectionGeneration, plan_compaction,
    };

    let directory = ReindexDir::new("residue-sweep-v1-manifest");
    let store = directory.store();
    {
        let writer = WritableRepository::open(&store).expect("bootstrap");
        let gen_zero = GarbageCollectionGeneration {
            generation: 0,
            full_generation: 0,
            is_compacted: false,
        };
        let mut record_writer = writer.record_writer(gen_zero);
        let child = record_writer
            .write_node(None, &[], &ChildNodesToWrite::Zero, &[])
            .expect("child");
        let head = record_writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::One {
                    name: "root".to_owned(),
                    node: child,
                },
                &[],
            )
            .expect("head");
        record_writer.finish().expect("finish gen 0");
        assert!(writer.compare_and_set_head(writer.head(), head));

        // An interrupted tail. The later full sweep removes the whole
        // archive, so only the preceding residue sweep needs a rewrite.
        let gen_one = GarbageCollectionGeneration {
            generation: 1,
            full_generation: 0,
            is_compacted: true,
        };
        let mut residue_writer = writer.record_writer(gen_one);
        residue_writer
            .write_node(None, &[], &ChildNodesToWrite::Zero, &[])
            .expect("residue");
        residue_writer.finish().expect("finish residue");
        writer.close().expect("close");
    }
    write_v1_manifest(&store);

    let options = CompactionOptions::default().with_compaction(CompactionKind::Full);
    let plan = plan_compaction(&store, &options).expect("plan with residue sweep");
    let source_bytes = std::fs::metadata(store.join("data00000a.tar"))
        .unwrap()
        .len();
    assert_eq!(plan.estimated_archive_rewrite_source_bytes(), source_bytes);
    assert!(
        plan.actions()
            .iter()
            .any(|action| matches!(action, CompactionAction::UpgradeManifest)),
        "residue sweep rewrite on a v1 store must plan manifest upgrade: {:?}",
        plan.actions()
    );

    compact(&store, options).expect("apply residue sweep");
    assert_upgraded_v2_manifest_preserving_custom_property(&store);
}

fn write_checkpoint_named_root_archive(
    store: &Path,
    checkpoint_name: &str,
) -> froe::segment::record::RecordIdentifier {
    use froe::content::property::PropertyType;
    use froe::writer::{
        ChildNodesToWrite, GarbageCollectionGeneration, PropertyToWrite, PropertyValuesToWrite,
    };

    let gen_zero = GarbageCollectionGeneration {
        generation: 0,
        full_generation: 0,
        is_compacted: false,
    };
    let writer = WritableRepository::open(store).expect("open archive 1");
    let mut record_writer = writer.record_writer(gen_zero);
    let root_blob = record_writer
        .write_binary_content(&vec![0x11u8; 256 * 1024])
        .expect("write root bulk");
    let content_child = record_writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::Zero,
            &[PropertyToWrite {
                name: "jcr:data".to_owned(),
                property_type: PropertyType::Binary,
                values: PropertyValuesToWrite::Single(root_blob),
            }],
        )
        .expect("write content child");
    let root = record_writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: checkpoint_name.to_owned(),
                node: content_child,
            },
            &[],
        )
        .expect("write root");
    let head = record_writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: "root".to_owned(),
                node: root,
            },
            &[],
        )
        .expect("write interim head");
    record_writer.finish().expect("finish archive 1");
    assert!(writer.compare_and_set_head(writer.head(), head));
    writer.close().expect("close archive 1");
    root
}

fn write_expired_checkpoint_archive(
    store: &Path,
    checkpoint_name: &str,
    root_record: froe::segment::record::RecordIdentifier,
) {
    use froe::content::property::PropertyType;
    use froe::writer::{
        ChildNodesToWrite, GarbageCollectionGeneration, PropertyToWrite, PropertyValuesToWrite,
    };

    let gen_zero = GarbageCollectionGeneration {
        generation: 0,
        full_generation: 0,
        is_compacted: false,
    };
    let writer = WritableRepository::open(store).expect("open archive 2");
    let mut record_writer = writer.record_writer(gen_zero);
    let cp_blob = record_writer
        .write_binary_content(&vec![0x22u8; 256 * 1024])
        .expect("write cp bulk");
    let cp_root = record_writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::Zero,
            &[PropertyToWrite {
                name: "jcr:data".to_owned(),
                property_type: PropertyType::Binary,
                values: PropertyValuesToWrite::Single(cp_blob),
            }],
        )
        .expect("write cp root");
    let timestamp_prop = record_writer.write_string("1").expect("write timestamp");
    let cp_entry = record_writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: "root".to_owned(),
                node: cp_root,
            },
            &[PropertyToWrite {
                name: "timestamp".to_owned(),
                property_type: PropertyType::Long,
                values: PropertyValuesToWrite::Single(timestamp_prop),
            }],
        )
        .expect("write cp entry");
    let checkpoints = record_writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: checkpoint_name.to_owned(),
                node: cp_entry,
            },
            &[],
        )
        .expect("write checkpoints container");
    let head = record_writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::Many(vec![
                ("root".to_owned(), root_record),
                ("checkpoints".to_owned(), checkpoints),
            ]),
            &[],
        )
        .expect("write final head");
    record_writer.finish().expect("finish archive 2");
    assert!(writer.compare_and_set_head(writer.head(), head));
    writer.close().expect("close archive 2");
}

fn build_checkpoint_named_content_store(store: &Path, checkpoint_name: &str) {
    let writer = WritableRepository::open(store).expect("bootstrap");
    writer.close().expect("close bootstrap");
    let root_record = write_checkpoint_named_root_archive(store, checkpoint_name);
    write_expired_checkpoint_archive(store, checkpoint_name, root_record);
}

#[test]
fn predict_shared_bulk_segments_keeps_content_node_named_after_omitted_checkpoint() {
    use froe::content::node::PropertyValues;
    use froe::content::property::PropertyValue;
    use froe::content::value::BinaryValue;
    use froe::writer::{CompactionAction, plan_compaction};

    let directory = ReindexDir::new("predict-bulk-checkpoint-filter");
    let store = directory.store();
    let checkpoint_name = "cp-omitted";
    build_checkpoint_named_content_store(&store, checkpoint_name);

    let options = CompactionOptions::default().with_compaction(CompactionKind::Full);
    let plan = plan_compaction(&store, &options).expect("plan compaction");
    assert!(
        plan.actions().iter().any(|action| matches!(
            action,
            CompactionAction::RemoveCheckpoints { names, .. }
                if names.iter().any(|name| name == checkpoint_name)
        )),
        "expected checkpoint {checkpoint_name} to be omitted: {:?}",
        plan.actions()
    );
    assert!(
        !plan.actions().iter().any(|action| matches!(
            action,
            CompactionAction::RemoveReclaimableArchive { file_name, .. }
                if file_name == "data00001a.tar"
        )),
        "archive holding bulk segment of /root/{checkpoint_name} must NOT be predicted as wholly removable: {:?}",
        plan.actions()
    );
    assert!(
        plan.actions().iter().any(|action| matches!(
            action,
            CompactionAction::RemoveReclaimableArchive { file_name, .. }
                if file_name == "data00002a.tar"
        )),
        "archive holding only the omitted checkpoint's segments must be predicted removable: {:?}",
        plan.actions()
    );

    compact(&store, options).expect("apply compaction");
    let repository = Repository::open(&store).expect("reopen compacted store");
    let node = repository
        .node_at_path(&format!("/{checkpoint_name}"))
        .expect("resolve content node")
        .expect("content node exists");
    let prop = node
        .property("jcr:data")
        .expect("read property")
        .expect("jcr:data exists");
    let PropertyValues::Single(PropertyValue::Binary(BinaryValue::Inline {
        length,
        record_identifier,
    })) = prop.values
    else {
        panic!("expected inline binary value");
    };
    assert_eq!(length, 256 * 1024);
    let bytes = froe::content::value::read_binary_content(&repository, record_identifier)
        .expect("read binary bytes");
    assert!(bytes.iter().all(|&b| b == 0x11));
}
