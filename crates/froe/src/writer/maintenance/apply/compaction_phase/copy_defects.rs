//! Defects put into a compacted copy between two of its checks, so each check
//! is shown to refuse on its own, and faults while several workers write it.

use std::path::Path;

use super::{AppliedState, verify_applied_state};
use crate::content::property::PropertyType;
use crate::error::Result;
use crate::graph_walk::WORKERS_OF_WALKS;
use crate::parallel::graph_walk_worker_count;
use crate::progress::DiscardedProgress;
use crate::segment::record::RecordIdentifier;
use crate::store::Repository;
use crate::writer::compaction::CompactionKind;
use crate::writer::compaction::test_support::{TestDirectory, build_wide_store};
use crate::writer::maintenance::{CompactionOptions, compact, plan_compaction};
use crate::writer::record_writer::{ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite};
use crate::writer::segment_builder::GarbageCollectionGeneration;
use crate::writer::store_writer::WritableRepository;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Boundary {
    AfterCopy,
    AfterVerification,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Defect {
    /// A child that is a value record, not a node.
    BrokenChild,
    /// A sound tree that is no super-root: it has no `root`.
    NoContentRoot,
}

std::thread_local! {
    static ARMED: std::cell::Cell<Option<(Boundary, Defect)>> = const { std::cell::Cell::new(None) };
}

/// Replaces the copied head with an armed defect, once.
pub(super) fn inject(
    store: &WritableRepository,
    generation: GarbageCollectionGeneration,
    head: RecordIdentifier,
    boundary: Boundary,
) -> Result<RecordIdentifier> {
    match ARMED.get() {
        Some((armed, defect)) if armed == boundary => {
            ARMED.set(None);
            write_defective_head(store, generation, defect)
        }
        _ => Ok(head),
    }
}

fn write_defective_head(
    store: &WritableRepository,
    generation: GarbageCollectionGeneration,
    defect: Defect,
) -> Result<RecordIdentifier> {
    let mut writer = store.record_writer(generation);
    let value = writer.write_string("not a node")?;
    let property = PropertyToWrite {
        name: "text".to_owned(),
        property_type: PropertyType::String,
        values: PropertyValuesToWrite::Single(value),
    };
    let one = |name: &str, node| ChildNodesToWrite::One {
        name: name.to_owned(),
        node,
    };
    let (children, name) = match defect {
        Defect::BrokenChild => (one("broken", value), "root"),
        Defect::NoContentRoot => (ChildNodesToWrite::Zero, "elsewhere"),
    };
    let content = writer.write_node(None, &[], &children, &[property])?;
    let head = writer.write_node(None, &[], &one(name, content), &[])?;
    writer.finish()?;
    Ok(head)
}

fn options() -> CompactionOptions {
    CompactionOptions::default().with_compaction(CompactionKind::Full)
}

fn journal(directory: &Path) -> Vec<u8> {
    std::fs::read(directory.join("journal.log")).expect("journal")
}

/// Runs a compaction whose copy becomes defective at `boundary`; the error
/// of the check that refused it, after proving that the store kept its head.
fn refusal_of(boundary: Boundary, defect: Defect, name: &str) -> String {
    let directory = TestDirectory::new(name);
    build_wide_store(&directory, 20);
    let before = journal(&directory.path);
    ARMED.set(Some((boundary, defect)));
    let error = compact(&directory.path, options()).expect_err("a defective copy is refused");
    assert_eq!(ARMED.get().map(|_| ()), None, "the defect was injected");
    assert_eq!(journal(&directory.path), before, "nothing was published");
    let repository = Repository::open(&directory.path).expect("reader");
    crate::tooling::verify_node_tree(&repository, repository.head_record_identifier())
        .expect("the old head is intact");
    error.to_string()
}

const PRE_PUBLICATION: &str = "failed its pre-journal health traversal";

#[test]
fn the_session_check_refuses_a_defective_copy() {
    // The pre-publication check would refuse this copy too, but says so.
    let broken = refusal_of(Boundary::AfterCopy, Defect::BrokenChild, "defect-session");
    assert!(broken.contains("at /root/broken"), "{broken}");
    assert!(!broken.contains(PRE_PUBLICATION), "{broken}");
    let shape = refusal_of(Boundary::AfterCopy, Defect::NoContentRoot, "defect-shape");
    assert!(shape.contains("no content \"root\" child node"), "{shape}");
}

#[test]
fn the_pre_publication_check_refuses_a_copy_the_session_check_passed() {
    let broken = refusal_of(
        Boundary::AfterVerification,
        Defect::BrokenChild,
        "defect-publication",
    );
    assert!(broken.contains(PRE_PUBLICATION), "{broken}");
    assert!(broken.contains("at /root/broken"), "{broken}");
}

#[test]
fn the_final_check_refuses_a_defective_published_head() {
    let directory = TestDirectory::new("defect-final");
    build_wide_store(&directory, 20);
    let options = CompactionOptions::default();
    let plan = plan_compaction(&directory.path, &options).expect("plan");
    let store = WritableRepository::open(&directory.path).expect("open");
    let generation = store.writing_generation().expect("generation");
    let head = write_defective_head(&store, generation, Defect::BrokenChild).expect("head");
    assert!(store.compare_and_set_head(store.head(), head));
    store.close().expect("close");

    let error = verify_applied_state(&mut AppliedState {
        directory: &directory.path,
        expected_head_after: head,
        compaction_outcome: None,
        options: &options,
        plan: &plan,
        observer: &mut DiscardedProgress,
    })
    .expect_err("the published head is defective");
    let repository = Repository::open(&directory.path).expect("reader");
    let serial = crate::tooling::verify_node_tree(&repository, head).expect_err("defective");
    assert_eq!(error.to_string(), serial.to_string());
}

/// The copy, its verification, the pre-publication check, the check before
/// old generations are reclaimed and the final verification, each with every
/// worker this machine gives a walk.
#[test]
fn a_compaction_walks_five_times_with_every_worker() {
    let directory = TestDirectory::new("walk-phases");
    build_wide_store(&directory, 20);
    WORKERS_OF_WALKS.take();
    compact(&directory.path, options()).expect("compact");
    let workers = graph_walk_worker_count();
    let expected = if workers > 1 {
        vec![workers; 5]
    } else {
        Vec::new()
    };
    assert_eq!(WORKERS_OF_WALKS.take(), expected);
}

/// The other workers may already wait for the archive when one write fails.
/// What they hold must not follow the partial entry, or the archive is
/// sealed with an index that every later run refuses.
#[test]
fn a_write_that_fails_among_several_workers_leaves_a_store_that_compacts() {
    assert_compacts_after_a_failed_write("interrupted-copy", 5);
}

/// The new archive then holds no segment at all. Without one, neither an
/// index nor a recovery scan could make it readable.
#[test]
fn a_first_write_that_fails_leaves_a_store_that_compacts() {
    assert_compacts_after_a_failed_write("interrupted-first", 0);
}

fn assert_compacts_after_a_failed_write(name: &str, complete_segments: usize) {
    let directory = TestDirectory::new(name);
    build_wide_store(&directory, 200);
    let before = journal(&directory.path);
    crate::writer::tar_writer::interrupted_append::arm(&directory.path, complete_segments);
    let error = compact(&directory.path, options()).expect_err("the write fails");
    assert!(matches!(error, crate::Error::InputOutput(_)), "{error}");
    assert_eq!(journal(&directory.path), before, "nothing was published");
    WritableRepository::open(&directory.path)
        .and_then(WritableRepository::close)
        .expect("the store still opens for writing");

    let outcome = compact(&directory.path, options()).expect("the next run compacts");
    let repository = Repository::open(&directory.path).expect("reader");
    assert_eq!(repository.head_record_identifier(), outcome.head_after);
}

/// Process death while several workers fill the new generation: the old head
/// is untouched, and the unfinished archive is the one repair handles.
#[cfg(unix)]
#[test]
fn a_crash_while_several_workers_write_leaves_the_old_head() {
    use crate::writer::fault_injection::test_support::{
        COMPACTION_PUBLICATION_SCENARIO, assert_exact_snapshot_reopens, run_crash_child,
        snapshot_repository,
    };
    let directory = TestDirectory::new("crashed-copy");
    build_wide_store(&directory, 200);
    let before = snapshot_repository(&directory.path);
    run_crash_child(
        &directory.path,
        COMPACTION_PUBLICATION_SCENARIO,
        crate::writer::tar_writer::FIFTH_SEGMENT_APPENDED,
    );
    assert_eq!(journal(&directory.path), before.journal_bytes);
    assert_exact_snapshot_reopens(&directory.path, &before);

    let refusal = compact(&directory.path, options()).expect_err("an archive has no index");
    assert!(refusal.to_string().contains("index"), "{refusal}");
    compact(&directory.path, options().with_archive_index_repair())
        .expect("a run that repairs the archive compacts");
}
