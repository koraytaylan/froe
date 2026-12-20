//! The operation against stores on disk: the dry run, the lock boundary,
//! publication, and the rows of the mutation table a returned error can
//! reach. The process-death rows are in `fault_injection::content_edit`.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::store::Repository;
use crate::writer::content_edit::fixture::{Node, disk_store, operations, standard_types};
use crate::writer::content_edit::problem::EditProblem;
use crate::writer::content_edit::{EditError, EditOptions, PreparedEdit, apply_edit, plan_edit};

pub(crate) struct Scratch(pub(crate) PathBuf);

impl Scratch {
    pub(crate) fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "froe-content-edit-{name}-{}",
            crate::writer::identifier_generator::random_u32()
        ));
        std::fs::create_dir_all(&path).unwrap();
        Scratch(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A store with a unique `uuid` index and a referenceable node.
pub(crate) fn write_edit_fixture(directory: &Path) {
    let index = Node::typed("nt:unstructured").child(
        "uuid",
        Node::typed("oak:QueryIndexDefinition")
            .string("type", "property")
            .names("propertyNames", &["jcr:uuid"])
            .boolean("unique", true)
            .child(":index", Node::default()),
    );
    let content = Node::typed("nt:unstructured")
        .child(
            "page",
            Node::typed("nt:unstructured").string("jcr:title", "Home"),
        )
        .names(":childOrder", &["page"]);
    disk_store(
        directory,
        &standard_types(),
        vec![("oak:index", index), ("content", content)],
    );
}

pub(crate) fn files(directory: &Path) -> BTreeMap<OsString, Vec<u8>> {
    std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            (
                entry.file_name(),
                std::fs::read(entry.path()).unwrap_or_default(),
            )
        })
        .collect()
}

fn head(directory: &Path) -> crate::segment::record::RecordIdentifier {
    Repository::open(directory)
        .unwrap()
        .head_record_identifier()
}

fn title(directory: &Path, at: &str) -> Option<String> {
    let repository = Repository::open(directory).unwrap();
    let node = repository.node_at_path(at).unwrap()?;
    node.property("jcr:title")
        .unwrap()
        .map(|property| match property.values {
            crate::content::node::PropertyValues::Single(value) => {
                crate::writer::content_edit::node_types::value_text(&value)
            }
            crate::content::node::PropertyValues::Multiple(_) => String::new(),
        })
}

const SET_TITLE: &str = r#"{"op":"set","path":"/content/page","property":"jcr:title","value":{"type":"String","value":"Welcome"}}"#;

pub(crate) fn set_binary_file(at: &str, name: &str, file: &Path) -> super::Operation {
    use super::{BinarySource, ContentPath, Operation, TypedProperty, TypedValue};

    Operation::Set {
        path: ContentPath::parse(at).unwrap(),
        name: name.to_owned(),
        property: TypedProperty::single(TypedValue::Binary(BinarySource::File(file.to_owned()))),
    }
}

pub(crate) fn assert_changed_binary_refused(prepared: PreparedEdit, file: &Path) {
    let directory = prepared.plan().directory.clone();
    let journal = directory.join("journal.log");
    let before = std::fs::read(&journal).unwrap();
    let original = head(&directory);
    let error = prepared.apply().expect_err("a changed file was applied");
    let EditError::Store(crate::Error::InputOutput(source)) = error else {
        panic!("unexpected error: {error}")
    };
    assert_eq!(source.kind(), std::io::ErrorKind::InvalidData);
    assert!(source.to_string().contains(&file.display().to_string()));
    assert_eq!(std::fs::read(journal).unwrap(), before);
    assert_eq!(head(&directory), original);
}

#[test]
fn a_segment_binary_replaced_after_prepare_is_refused_even_with_the_same_crc32() {
    let scratch = Scratch::new("changed-segment-file");
    let store = scratch.0.join("store");
    write_edit_fixture(&store);
    let file = scratch.0.join("input.bin");
    let first = 0xd864_e513_c84f_3927_u64.to_be_bytes();
    let other = 0xd75a_8092_50bb_9ad3_u64.to_be_bytes();
    assert_eq!(
        crate::checksum::crc32(&first),
        crate::checksum::crc32(&other)
    );
    std::fs::write(&file, first).unwrap();
    let prepared = PreparedEdit::prepare(
        &store,
        vec![set_binary_file("/content/page", "data", &file)],
        EditOptions::default(),
    )
    .unwrap();
    std::fs::remove_file(&file).unwrap();
    std::fs::write(&file, other).unwrap();
    assert_changed_binary_refused(prepared, &file);
}

#[test]
fn repeating_a_segment_binary_file_writes_nothing_until_a_byte_changes() {
    let scratch = Scratch::new("segment-binary-retry");
    let store = scratch.0.join("store");
    write_edit_fixture(&store);
    let file = scratch.0.join("input.bin");
    let mut bytes = vec![17; 8 << 20];
    std::fs::write(&file, &bytes).unwrap();
    let set = || vec![set_binary_file("/content/page", "data", &file)];
    let original = apply_edit(&store, set(), EditOptions::default()).unwrap();
    let before = files(&store);
    let prepared = PreparedEdit::prepare(&store, set(), EditOptions::default()).unwrap();
    assert!(prepared.plan().is_empty());
    assert_eq!(prepared.plan().staged.binaries.len(), 0);
    assert_eq!(prepared.plan().staged.changes.len(), 0);
    let outcome = prepared.apply().unwrap();
    assert_eq!(outcome.head_after, original.head_after);
    assert_eq!(files(&store), before);

    *bytes.last_mut().unwrap() ^= 1;
    std::fs::write(&file, &bytes).unwrap();
    let changed = apply_edit(&store, set(), EditOptions::default()).unwrap();
    assert!(changed.moved_the_head());
    assert_eq!(changed.staged.binaries.len(), 1);
    let repository = Repository::open(&store).unwrap();
    let page = repository.node_at_path("/content/page").unwrap().unwrap();
    let data = super::snapshot::typed_property(page.property("data").unwrap().unwrap());
    let [super::TypedValue::Binary(super::BinarySource::Preserved { record, .. })] = data.values()
    else {
        panic!("expected a segment binary")
    };
    assert_eq!(
        crate::content::value::read_binary_content(&repository, *record).unwrap(),
        bytes
    );
}

#[test]
fn a_redundant_binary_file_is_pinned_for_empty_and_nonempty_plans() {
    let scratch = Scratch::new("redundant-binary-pin");
    let store = scratch.0.join("store");
    write_edit_fixture(&store);
    let file = scratch.0.join("input.bin");
    let set = || set_binary_file("/content/page", "data", &file);
    let bytes = vec![4; 16_513];
    std::fs::write(&file, &bytes).unwrap();
    apply_edit(&store, vec![set()], EditOptions::default()).unwrap();
    for extra in [Vec::new(), operations(&[SET_TITLE])] {
        std::fs::write(&file, &bytes).unwrap();
        let empty = extra.is_empty();
        let mut batch = vec![set()];
        batch.extend(extra);
        let prepared = PreparedEdit::prepare(&store, batch, EditOptions::default()).unwrap();
        assert_eq!(prepared.plan().is_empty(), empty);
        assert_eq!(prepared.plan().staged.binaries.len(), 0);
        std::fs::write(&file, vec![3; bytes.len()]).unwrap();
        assert_changed_binary_refused(prepared, &file);
    }
}

#[test]
fn an_empty_plan_refuses_a_binary_file_replaced_by_a_directory() {
    let scratch = Scratch::new("binary-directory-replacement");
    let store = scratch.0.join("store");
    write_edit_fixture(&store);
    let file = scratch.0.join("input.bin");
    std::fs::write(&file, b"").unwrap();
    let set = || vec![set_binary_file("/content/page", "data", &file)];
    apply_edit(&store, set(), EditOptions::default()).unwrap();
    let before = files(&store);
    let prepared = PreparedEdit::prepare(&store, set(), EditOptions::default()).unwrap();
    assert!(prepared.plan().is_empty());
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    assert!(matches!(
        prepared.apply(),
        Err(EditError::Refused {
            problem: EditProblem::Refused { rule: "binary-file", path, .. },
            ..
        }) if path == file.display().to_string()
    ));
    assert_eq!(files(&store), before);
}

#[test]
fn restoring_a_binary_array_by_content_cancels_only_an_exact_ordered_match() {
    use super::{BinarySource, ContentPath, Operation, TypedProperty, TypedValue};
    use crate::content::property::PropertyType;

    let scratch = Scratch::new("binary-array-retry");
    let store = scratch.0.join("store");
    write_edit_fixture(&store);
    let file = scratch.0.join("input.bin");
    std::fs::write(&file, b"short").unwrap();
    let inline = |bytes: &[u8]| TypedValue::Binary(BinarySource::Inline(bytes.to_owned()));
    let set = |values| Operation::Set {
        path: ContentPath::parse("/content/page").unwrap(),
        name: "data".to_owned(),
        property: TypedProperty::multiple(PropertyType::Binary, values).unwrap(),
    };
    let large = vec![42; 16_513];
    let original = vec![inline(b"short"), inline(b""), inline(&large)];
    let other = set_binary_file("/content/page", "other", &file);
    apply_edit(
        &store,
        vec![set(original.clone()), other],
        EditOptions::default(),
    )
    .unwrap();
    let repository = Repository::open(&store).unwrap();
    let page = repository.node_at_path("/content/page").unwrap().unwrap();
    let data = super::snapshot::typed_property(page.property("data").unwrap().unwrap());
    let other = super::snapshot::typed_property(page.property("other").unwrap().unwrap());
    drop(repository);
    assert_ne!(data.values()[0], other.values()[0]);
    let restored = set(vec![other.values()[0].clone(), inline(b""), inline(&large)]);
    let truncated = set(vec![inline(b"shor"), inline(b""), inline(&large)]);
    let extended = set(vec![inline(b"shorter"), inline(b""), inline(&large)]);
    let reordered = set(vec![
        inline(b""),
        TypedValue::Binary(BinarySource::File(file)),
        inline(&large),
    ]);
    let shortened = set(original[..2].to_vec());
    let cancelled = vec![reordered.clone(), restored];
    assert!(
        plan_edit(&store, &cancelled, &EditOptions::default())
            .unwrap()
            .is_empty()
    );
    for changed in [reordered, shortened, truncated, extended] {
        assert!(
            !plan_edit(&store, &[changed], &EditOptions::default())
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn a_dry_run_writes_nothing_and_creates_no_lock() {
    let scratch = Scratch::new("dry-run");
    write_edit_fixture(&scratch.0);
    let lock = scratch.0.join("repo.lock");
    if lock.exists() {
        std::fs::remove_file(&lock).unwrap();
    }
    let before = files(&scratch.0);
    crate::writer::maintenance::gate_observation::reset();
    let plan = plan_edit(
        &scratch.0,
        &operations(&[SET_TITLE]),
        &EditOptions::default(),
    )
    .unwrap();
    #[cfg(unix)]
    {
        let checks = crate::writer::maintenance::gate_observation::recorded();
        assert!(
            checks
                .iter()
                .any(|(name, _)| *name == "check_snapshot_metadata")
        );
        assert!(
            !checks
                .iter()
                .any(|(name, _)| *name == "validate_apply_environment")
        );
        assert_eq!(plan.apply_warning, None);
    }
    assert!(!plan.is_empty());
    assert_eq!(plan.staged.changes.len(), 1);
    assert_eq!(
        files(&scratch.0),
        before,
        "a dry run changed the store directory"
    );
    assert!(!lock.exists(), "a dry run created repo.lock");
}

#[test]
fn an_applied_edit_moves_the_head_once_and_reads_back_after_a_reopen() {
    let scratch = Scratch::new("apply");
    write_edit_fixture(&scratch.0);
    let journal = |directory: &Path| {
        crate::journal::read_journal(&directory.join("journal.log"))
            .unwrap()
            .len()
    };
    let lines_before = journal(&scratch.0);
    let head_before = head(&scratch.0);
    let outcome = apply_edit(&scratch.0, operations(&[SET_TITLE]), EditOptions::default()).unwrap();
    assert!(outcome.moved_the_head());
    assert_eq!(outcome.head_before, head_before);
    assert_eq!(head(&scratch.0), outcome.head_after);
    assert_eq!(journal(&scratch.0), lines_before + 1);
    assert_eq!(
        title(&scratch.0, "/content/page").as_deref(),
        Some("Welcome")
    );

    // The same batch again is a no-op: no journal line, head unmoved.
    let again = apply_edit(&scratch.0, operations(&[SET_TITLE]), EditOptions::default()).unwrap();
    assert!(!again.moved_the_head());
    assert_eq!(journal(&scratch.0), lines_before + 1);
}

#[test]
fn a_precondition_that_fails_under_the_lock_moves_nothing() {
    let scratch = Scratch::new("precondition");
    write_edit_fixture(&scratch.0);
    let head_before = head(&scratch.0);
    let prepared =
        PreparedEdit::prepare(&scratch.0, operations(&[SET_TITLE]), EditOptions::default())
            .unwrap();
    drop(prepared);
    // Another head than the one expected: refused before anything is written.
    let stale = EditOptions {
        expect_head: Some(
            crate::journal::parse_record_identifier_text(
                "0a0a0a0a-0a0a-4a0a-8a0a-0a0a0a0a0a0a.00000010",
            )
            .unwrap(),
        ),
        ..EditOptions::default()
    };
    let Err(error) = PreparedEdit::prepare(&scratch.0, operations(&[SET_TITLE]), stale) else {
        panic!("a stale expected head was accepted")
    };
    assert!(matches!(
        error,
        EditError::Refused {
            problem: EditProblem::PreconditionFailed { .. },
            ..
        }
    ));
    assert_eq!(head(&scratch.0), head_before);
    assert_eq!(title(&scratch.0, "/content/page").as_deref(), Some("Home"));
}

#[test]
fn an_edit_failing_before_publication_leaves_the_head_unmoved() {
    let scratch = Scratch::new("refused");
    write_edit_fixture(&scratch.0);
    let uuid = "0b2f8a39-6a5e-4c55-9b6c-3d1f0e4a7c21";
    let add = |name: &str| {
        format!(
            r#"{{"op":"add-node","path":"/content/{name}","primaryType":"nt:unstructured","properties":{{"jcr:uuid":{{"type":"String","value":"{uuid}"}}}}}}"#
        )
    };
    let first = add("a");
    apply_edit(&scratch.0, operations(&[&first]), EditOptions::default()).unwrap();
    let head_before = head(&scratch.0);
    let second = add("b");
    // The uniqueness violation is found after the content is written.
    let error = apply_edit(&scratch.0, operations(&[&second]), EditOptions::default())
        .expect_err("a duplicate unique key was accepted");
    assert!(error.to_string().contains("constraint 30"), "{error}");
    assert_eq!(head(&scratch.0), head_before);
    let repository = Repository::open(&scratch.0).unwrap();
    assert!(repository.node_at_path("/content/b").unwrap().is_none());
}

#[test]
fn a_store_changed_between_prepare_and_apply_is_refused_before_any_write() {
    let scratch = Scratch::new("fingerprint");
    write_edit_fixture(&scratch.0);
    let head_before = head(&scratch.0);
    let prepared =
        PreparedEdit::prepare(&scratch.0, operations(&[SET_TITLE]), EditOptions::default())
            .unwrap();
    // Something appears in the store directory after the plan was made.
    std::fs::write(scratch.0.join("data99999a.tar"), b"not an archive").unwrap();
    let before = files(&scratch.0);
    let error = prepared
        .apply()
        .expect_err("a changed directory was accepted");
    assert!(
        error
            .to_string()
            .contains("changed between planning and applying"),
        "{error}"
    );
    assert_eq!(
        files(&scratch.0),
        before,
        "the refused apply wrote into the store"
    );
    std::fs::remove_file(scratch.0.join("data99999a.tar")).unwrap();
    assert_eq!(head(&scratch.0), head_before);
}

#[test]
fn a_dry_run_keeps_binary_content_out_of_memory_and_reads_it_back() {
    use crate::writer::content_edit::pipeline::{StagedSegments, stage};
    use crate::writer::record_writer::RecordWriter;
    use crate::writer::segment_builder::GarbageCollectionGeneration;

    let scratch = Scratch::new("dry-run-binary");
    write_edit_fixture(&scratch.0);
    let binary = scratch.0.with_extension("bin");
    let content: Vec<u8> = (0..3 * 1024 * 1024_u32)
        .map(|index| u8::try_from(index.wrapping_mul(2_654_435_761) >> 24).unwrap())
        .collect();
    std::fs::write(&binary, &content).unwrap();
    let line = format!(
        r#"{{"op":"set","path":"/content/page","property":"data","value":{{"type":"Binary","value":{{"file":"{}"}}}}}}"#,
        binary.display()
    );
    let repository = Repository::open(&scratch.0).unwrap();
    let staged_segments = StagedSegments::new(&repository);
    let generation = GarbageCollectionGeneration {
        generation: 0,
        full_generation: 0,
        is_compacted: false,
    };
    let staged = stage(
        &staged_segments,
        repository.head_record_identifier(),
        &operations(&[&line]),
        crate::writer::content_edit::pipeline::NewBinaries::Segments,
        &crate::writer::content_edit::session::values::SessionValues::default(),
        true,
        &mut || Ok(RecordWriter::new(staged_segments.sink(), generation)),
    )
    .unwrap();
    std::fs::remove_file(&binary).unwrap();
    assert_eq!(staged.binaries.len(), 1);
    let (kept, spilled) = staged_segments.counts();
    assert!(
        spilled >= 12,
        "3 MiB of binary content fills at least twelve bulk segments, {spilled} were spilled"
    );
    assert!(
        kept <= 4,
        "only node and index records stay in memory, {kept} segments were kept"
    );
    // Every spilled byte reads back, as a later stage of the batch reads it.
    let page = crate::content::node::NodeState::new(&staged_segments, staged.head_after.unwrap())
        .child_node("root")
        .unwrap()
        .unwrap()
        .child_node("content")
        .unwrap()
        .unwrap()
        .child_node("page")
        .unwrap()
        .unwrap();
    let crate::content::node::PropertyValues::Single(
        crate::content::property::PropertyValue::Binary(
            crate::content::value::BinaryValue::Inline {
                record_identifier, ..
            },
        ),
    ) = page.property("data").unwrap().unwrap().values
    else {
        panic!("data is an inline binary");
    };
    assert!(
        crate::content::value::read_binary_content(&staged_segments, record_identifier).unwrap()
            == content
    );
}

#[test]
fn a_copy_splits_the_batch_into_commits_published_by_one_head_move() {
    let scratch = Scratch::new("save-boundary");
    write_edit_fixture(&scratch.0);
    let journal_before = crate::journal::read_journal(&scratch.0.join("journal.log"))
        .unwrap()
        .len();
    let outcome = apply_edit(
        &scratch.0,
        operations(&[
            SET_TITLE,
            r#"{"op":"copy","from":"/content/page","to":"/content/copy"}"#,
            r#"{"op":"set","path":"/content/page","property":"jcr:title","value":{"type":"String","value":"Later"}}"#,
        ]),
        EditOptions::default(),
    )
    .unwrap();
    assert!(outcome.moved_the_head());
    assert_eq!(
        crate::journal::read_journal(&scratch.0.join("journal.log"))
            .unwrap()
            .len(),
        journal_before + 1
    );
    // The copy saw the title saved before it, not the one set after.
    assert_eq!(
        title(&scratch.0, "/content/copy").as_deref(),
        Some("Welcome")
    );
    assert_eq!(title(&scratch.0, "/content/page").as_deref(), Some("Later"));
    let paths: Vec<&str> = outcome
        .staged
        .changes
        .iter()
        .map(|change| change.path.as_str())
        .collect();
    assert_eq!(paths, ["/content", "/content/copy", "/content/page"]);
}

#[test]
fn a_segment_whose_commit_fails_refuses_the_batch_even_if_a_later_one_repairs_it() {
    // I-5b: Oak stops at the failing save; one commit would have passed.
    let add = |name: &str| {
        format!(
            r#"{{"op":"add-node","path":"/content/{name}","primaryType":"nt:unstructured","properties":{{"jcr:uuid":{{"type":"String","value":"5f0c8a1e-2b3d-4c5e-8f60-718293a4b5c6"}}}}}}"#
        )
    };
    let (first, second) = (add("a"), add("b"));
    let copy = r#"{"op":"copy","from":"/content/page","to":"/content/copy"}"#;
    let remove = r#"{"op":"remove-node","path":"/content/b"}"#;
    let scratch = Scratch::new("failing-segment");
    write_edit_fixture(&scratch.0);
    plan_edit(
        &scratch.0,
        &operations(&[&first, &second, remove]),
        &EditOptions::default(),
    )
    .unwrap();
    let Err(EditError::Refused { problem, .. }) = plan_edit(
        &scratch.0,
        &operations(&[&first, &second, copy, remove]),
        &EditOptions::default(),
    ) else {
        panic!("the failing segment was accepted");
    };
    let EditProblem::Refused { rule, details, .. } = &problem else {
        panic!("{problem}");
    };
    assert_eq!(*rule, "IndexUpdate");
    assert!(details.contains("constraint 30"), "{details}");
}

/// A batch that adds an index definition publishes the definition as the
/// index pass rewrote it (`reindex` cleared, `reindexCount` set), and the
/// published-head check reads that record rather than the content pass's
/// (task 1210, the `content_edit` interop phase's L1).
#[test]
fn an_added_index_definition_verifies_as_the_index_pass_wrote_it() {
    let scratch = Scratch::new("added-definition");
    write_edit_fixture(&scratch.0);
    let batch = [
        r#"{"op":"add-node","path":"/oak:index/marker","primaryType":"oak:QueryIndexDefinition","properties":{"type":{"type":"String","value":"property"},"propertyNames":{"type":"Name","values":["marker"]}}}"#,
        r#"{"op":"add-node","path":"/content/marked","primaryType":"nt:unstructured","properties":{"marker":{"type":"String","value":"v1"}}}"#,
    ];
    let outcome = apply_edit(&scratch.0, operations(&batch), EditOptions::default()).unwrap();
    assert!(outcome.moved_the_head());
    let repository = Repository::open(&scratch.0).unwrap();
    let definition = repository
        .node_at_path("/oak:index/marker")
        .unwrap()
        .unwrap();
    assert!(definition.property("reindexCount").unwrap().is_some());
    let change = outcome
        .staged
        .changes
        .iter()
        .find(|change| change.path.as_str() == "/oak:index/marker")
        .unwrap();
    assert_eq!(change.after, Some(definition.record_identifier()));
}

#[test]
fn external_comparison_is_rechecked_before_unpublished_writes() {
    use super::{
        BinarySource, Condition, ContentPath, DataStoreOptions, Operation, TypedProperty,
        TypedValue,
    };
    let scratch = Scratch::new("external-condition");
    let store = scratch.0.join("store");
    write_edit_fixture(&store);
    let data = scratch.0.join("blobs");
    std::fs::create_dir(&data).unwrap();
    let options = EditOptions {
        data_store: Some(DataStoreOptions::new(&data)),
        ..EditOptions::default()
    };
    let path = ContentPath::parse("/content/page").unwrap();
    let binary =
        |byte| TypedProperty::single(TypedValue::Binary(BinarySource::Inline(vec![byte; 20_000])));
    let set = |name: &str, byte| Operation::Set {
        path: path.clone(),
        name: name.to_owned(),
        property: binary(byte),
    };
    let initial = apply_edit(&store, vec![set("asset", 7)], options.clone()).unwrap();
    let record = |id: &str| {
        let name = id.split_once('#').unwrap().0;
        data.join(&name[0..2])
            .join(&name[2..4])
            .join(&name[4..6])
            .join(name)
    };
    let old = record(&initial.staged.created_binaries[0]);
    let check = Operation::Test {
        path: path.clone(),
        condition: Condition::PropertyEquals {
            name: "asset".to_owned(),
            property: binary(7),
        },
    };
    let batch = vec![
        check,
        set("tmp", 42),
        Operation::RemoveProperty {
            path,
            name: "tmp".to_owned(),
        },
    ];
    let prepared = PreparedEdit::prepare(&store, batch, options).unwrap();
    assert!(prepared.plan().is_empty());
    let new = record(&prepared.plan().staged.created_binaries[0]);
    std::fs::write(old, vec![8; 20_000]).unwrap();
    let err = prepared
        .apply()
        .expect_err("the tested external record changed");
    assert!(err.to_string().contains("different value"), "{err}");
    assert!(!new.exists());
    assert_eq!(head(&store), initial.head_after);
}
