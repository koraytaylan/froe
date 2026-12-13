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

        let gen_one = GarbageCollectionGeneration {
            generation: 1,
            full_generation: 1,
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
