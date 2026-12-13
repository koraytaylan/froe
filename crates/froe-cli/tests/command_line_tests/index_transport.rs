//! `froe index dump`: moving Lucene index data out to the filesystem.
//!
//! What these pin is the operator's contract — the store is untouched, the
//! output goes where oak-run's importer looks, an existing dump is never
//! written over, and the reporting never reaches standard output — rather
//! than the layout itself, which has its own tests in `froe`.

use std::path::{Path, PathBuf};

use froe::PropertyType;
use froe::writer::record_writer::{
    ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite, RecordWriter, SegmentSink,
};
use froe::writer::store_writer::WritableRepository;

use super::TestDirectory;
use crate::filesystem_snapshot::directory_snapshot;

fn single<Sink: SegmentSink>(
    writer: &mut RecordWriter<Sink>,
    name: &str,
    property_type: PropertyType,
    value: &str,
) -> PropertyToWrite {
    let written = writer.write_string(value).expect("property value");
    PropertyToWrite {
        name: name.to_owned(),
        property_type,
        values: PropertyValuesToWrite::Single(written),
    }
}

/// The committed sample index's files, written by Oak itself.
///
/// They have to be a *coherent* Lucene index rather than plausible bytes:
/// the import refuses an incoherent directory before it copies one, so a
/// fixture of invented files could never be imported back.
fn sample_files() -> Vec<(String, Vec<u8>)> {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../froe/tests/fixtures/lucene-4-7-sample-index");
    let mut files: Vec<(String, Vec<u8>)> = std::fs::read_dir(&directory)
        .expect("read the sample index")
        .map(|entry| {
            let entry = entry.expect("entry");
            (
                entry.file_name().to_string_lossy().into_owned(),
                std::fs::read(entry.path()).expect("read a sample index file"),
            )
        })
        .filter(|(name, _)| name != "README.md")
        .collect();
    files.sort();
    files
}

/// The `:data` child holding the sample index in the streaming encoding.
fn write_data_directory<Sink: SegmentSink>(
    writer: &mut RecordWriter<Sink>,
) -> froe::RecordIdentifier {
    let mut files = Vec::new();
    for (name, bytes) in sample_files() {
        let blob = writer.write_binary_content(&bytes).expect("write a blob");
        let properties = [
            single(writer, "blobSize", PropertyType::Long, "1047552"),
            PropertyToWrite {
                name: "jcr:data".to_owned(),
                property_type: PropertyType::Binary,
                values: PropertyValuesToWrite::Single(blob),
            },
        ];
        let node = writer
            .write_node(None, &[], &ChildNodesToWrite::Zero, &properties)
            .expect("write a file node");
        files.push((name.clone(), node));
    }

    let listing: Vec<_> = files
        .iter()
        .map(|(name, _)| writer.write_string(name).expect("listing entry"))
        .collect();
    let data_properties = [PropertyToWrite {
        name: "dirListing".to_owned(),
        property_type: PropertyType::String,
        values: PropertyValuesToWrite::Multiple(listing),
    }];
    writer
        .write_node(None, &[], &ChildNodesToWrite::Many(files), &data_properties)
        .expect("write :data")
}

/// `/:async` for the content root, and the `checkpoints` node for the
/// **super-root** — which is where Oak keeps them, and where
/// `Repository::checkpoints` reads them. A `checkpoints` child of `/` is an
/// ordinary content node and resolves nothing.
fn write_lane_state<Sink: SegmentSink>(writer: &mut RecordWriter<Sink>) -> froe::RecordIdentifier {
    let lane_properties = [single(
        writer,
        "async",
        PropertyType::String,
        "checkpoint-1",
    )];
    writer
        .write_node(None, &[], &ChildNodesToWrite::Zero, &lane_properties)
        .expect("write /:async")
}

/// A store with one asynchronous `lucene` definition whose `:data` holds two
/// files, and a resolvable lane checkpoint.
fn build_store(directory: &Path) {
    let store = WritableRepository::open(directory).expect("bootstrap");
    let generation = store.writing_generation().expect("generation");
    let mut writer = store.record_writer(generation);

    let data = write_data_directory(&mut writer);
    let definition_properties = [
        single(
            &mut writer,
            "jcr:primaryType",
            PropertyType::Name,
            "oak:QueryIndexDefinition",
        ),
        single(&mut writer, "type", PropertyType::String, "lucene"),
        single(&mut writer, "async", PropertyType::String, "async"),
    ];
    let definition = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: ":data".to_owned(),
                node: data,
            },
            &definition_properties,
        )
        .expect("write the definition");
    let oak_index = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: "lucene".to_owned(),
                node: definition,
            },
            &[],
        )
        .expect("write /oak:index");

    let async_node = write_lane_state(&mut writer);
    let root = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::Many(vec![
                (":async".to_owned(), async_node),
                ("oak:index".to_owned(), oak_index),
            ]),
            &[],
        )
        .expect("write the root");

    // The checkpoint pins the content root by record identity, which is
    // what a real checkpoint does and what the state rule compares.
    let checkpoint_node = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: "root".to_owned(),
                node: root,
            },
            &[],
        )
        .expect("write the checkpoint");
    let checkpoints = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: "checkpoint-1".to_owned(),
                node: checkpoint_node,
            },
            &[],
        )
        .expect("write the checkpoints node");
    let head = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::Many(vec![
                ("checkpoints".to_owned(), checkpoints),
                ("root".to_owned(), root),
            ]),
            &[],
        )
        .expect("write the super root");
    writer.finish().expect("finish");
    let previous = store.head();
    assert!(store.compare_and_set_head(previous, head));
    store.flush().expect("flush");
    store.close().expect("close");
}

struct Run {
    status: std::process::ExitStatus,
    stdout: String,
    stderr: String,
}

fn froe_dump(store: &Path, arguments: &[&str]) -> Run {
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_froe"));
    command.arg("index").arg("dump").arg(store);
    for argument in arguments {
        command.arg(argument);
    }
    let output = command.output().expect("run froe index dump");
    Run {
        status: output.status,
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

/// The store and an output directory beside it.
fn fixture(name: &str) -> (TestDirectory, PathBuf, PathBuf) {
    let directory = TestDirectory::new(name);
    let store = directory.path.join("segmentstore");
    let output = directory.path.join("out");
    std::fs::create_dir_all(&store).expect("create the store directory");
    build_store(&store);
    (directory, store, output)
}

#[test]
pub(crate) fn a_dump_writes_oak_runs_layout_and_leaves_the_store_untouched() {
    let (_directory, store, output) = fixture("dump-layout");
    let before = directory_snapshot(&store);

    let run = froe_dump(&store, &["--output", output.to_str().expect("utf-8")]);

    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);
    assert!(
        run.stdout.contains("/oak:index/lucene -> lucene/"),
        "the dump names what it wrote where: {}",
        run.stdout
    );
    assert!(
        run.stdout.contains("recorded checkpoint checkpoint-1"),
        "{}",
        run.stdout
    );
    // The store has no nodetype index, so the dump — which takes the path
    // service's set, as oak-run's does, where `froe index list` walks the
    // tree instead — says on standard error that non-root definitions were
    // not enumerated, and never on standard output.
    assert!(
        run.stderr
            .contains("warning: non-root index definitions were not enumerated"),
        "{}",
        run.stderr
    );
    assert!(!run.stdout.contains("warning"), "{}", run.stdout);

    // oak-run's importer scans this directory's direct children.
    let dumps = output.join("index-dumps");
    assert!(dumps.join("indexer-info.properties").is_file());
    assert!(dumps.join("index-definitions.json").is_file());
    assert!(dumps.join("lucene").join("index-details.txt").is_file());
    assert!(
        dumps
            .join("lucene")
            .join("data")
            .join("segments_1")
            .is_file()
    );

    assert_eq!(
        directory_snapshot(&store),
        before,
        "a dump must not write a byte inside the store"
    );

    // The `repo.lock` inode is left behind by whoever wrote the store, so
    // its presence proves nothing. What proves the dump takes no lock is
    // that it succeeds while this process holds it.
    let held = froe::writer::RepositoryLock::acquire(&store).expect("hold the lock");
    let under_lock = froe_dump(
        &store,
        &["--output", output.join("second").to_str().expect("utf-8")],
    );
    assert_eq!(
        under_lock.status.code(),
        Some(0),
        "a dump must run while another writer holds the lock: {}",
        under_lock.stderr
    );
    drop(held);
}

#[test]
pub(crate) fn an_output_directory_inside_the_store_is_refused_by_the_command() {
    let (_directory, store, _output) = fixture("dump-inside");
    let inside = store.join("dump-here");

    let run = froe_dump(&store, &["--output", inside.to_str().expect("utf-8")]);

    assert_ne!(run.status.code(), Some(0));
    assert!(
        run.stderr.contains("inside the repository directory"),
        "{}",
        run.stderr
    );
    assert!(
        !inside.exists(),
        "the refusal must land before anything is created"
    );
}

#[test]
pub(crate) fn an_existing_dump_is_refused_with_its_remedy() {
    let (_directory, store, output) = fixture("dump-twice");
    let first = froe_dump(&store, &["--output", output.to_str().expect("utf-8")]);
    assert_eq!(first.status.code(), Some(0), "{}", first.stderr);

    let second = froe_dump(&store, &["--output", output.to_str().expect("utf-8")]);
    assert_ne!(second.status.code(), Some(0));
    assert!(
        second.stderr.contains("already holds a dump")
            && second.stderr.contains("Delete it and rerun"),
        "{}",
        second.stderr
    );
}

#[test]
pub(crate) fn a_partially_populated_output_is_refused_rather_than_completed() {
    let (_directory, store, output) = fixture("dump-partial");
    std::fs::create_dir_all(output.join("index-dumps").join("lucene"))
        .expect("plant a partial dump");

    let run = froe_dump(&store, &["--output", output.to_str().expect("utf-8")]);
    assert_ne!(run.status.code(), Some(0));
    assert!(
        run.stderr.contains("already holds a dump"),
        "{}",
        run.stderr
    );
}

#[test]
pub(crate) fn a_definition_that_is_not_lucene_is_refused_by_name() {
    let (_directory, store, output) = fixture("dump-not-lucene");

    let run = froe_dump(
        &store,
        &[
            "--output",
            output.to_str().expect("utf-8"),
            "--index",
            "/oak:index/nothing-here",
        ],
    );
    assert_ne!(run.status.code(), Some(0));
    assert!(
        run.stderr.contains("/oak:index/nothing-here")
            && run.stderr.contains("names no lucene definition"),
        "the refusal names the path rather than reporting an empty dump: {}",
        run.stderr
    );
}

/// Progress is a report, and a report never mixes with the data an operator
/// pipes.
#[test]
pub(crate) fn reporting_never_reaches_the_standard_output_of_a_dump() {
    for progress in ["always", "never", "auto"] {
        let (_directory, store, output) = fixture(&format!("dump-reporting-{progress}"));
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_froe"));
        command
            .arg("--progress")
            .arg(progress)
            .arg("index")
            .arg("dump")
            .arg(&store)
            .arg("--output")
            .arg(&output);
        let result = command.output().expect("run froe index dump");
        let stdout = String::from_utf8_lossy(&result.stdout).into_owned();

        assert!(
            stdout.starts_with("dumped to"),
            "--progress {progress} put something before the data: {stdout}"
        );
        for reported in ["dumping index files", "\r"] {
            assert!(
                !stdout.contains(reported),
                "--progress {progress} leaked {reported:?} into standard output: {stdout}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// `froe index import`
// ---------------------------------------------------------------------------

fn froe_import(store: &Path, arguments: &[&str]) -> Run {
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_froe"));
    command.arg("index").arg("import").arg(store);
    for argument in arguments {
        command.arg(argument);
    }
    let output = command.output().expect("run froe index import");
    Run {
        status: output.status,
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

/// A store, and a dump of it to import back.
fn import_fixture(name: &str) -> (TestDirectory, PathBuf, PathBuf) {
    let (directory, store, output) = fixture(name);
    let run = froe_dump(&store, &["--output", output.to_str().expect("utf-8")]);
    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);
    let input = output.join("index-dumps");
    (directory, store, input)
}

/// A dry run plans read-only: it takes no lock and writes nothing.
#[test]
pub(crate) fn a_dry_run_import_takes_no_lock_and_writes_nothing() {
    let (_directory, store, input) = import_fixture("import-dry-run");
    let before = directory_snapshot(&store);

    // The `repo.lock` inode is left behind by whoever wrote the store, so
    // its presence proves nothing. What proves the dry run takes no lock is
    // that it succeeds while this process holds it.
    let held = froe::writer::RepositoryLock::acquire(&store).expect("hold the lock");
    let run = froe_import(
        &store,
        &["--input", input.to_str().expect("utf-8"), "--dry-run"],
    );
    drop(held);

    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);
    assert!(
        run.stdout.contains("import plan for") && run.stdout.contains("/oak:index/lucene"),
        "the plan names the store and each definition: {}",
        run.stdout
    );
    assert!(
        run.stdout.contains("dry-run: repository was not modified"),
        "{}",
        run.stdout
    );
    assert_eq!(
        directory_snapshot(&store),
        before,
        "a dry run must not write a byte inside the store"
    );
}

/// Without `--yes` the prompt is answered by an empty standard input, which
/// is not a yes, and the store is untouched.
#[test]
pub(crate) fn an_unconfirmed_import_changes_nothing() {
    let (_directory, store, input) = import_fixture("import-cancel");
    let before = directory_snapshot(&store);

    let run = froe_import(&store, &["--input", input.to_str().expect("utf-8")]);

    assert_ne!(run.status.code(), Some(0));
    assert!(
        run.stdout.contains("import plan for"),
        "the plan is printed before the question: {}",
        run.stdout
    );
    assert_eq!(
        directory_snapshot(&store),
        before,
        "a cancelled import must not write a byte"
    );
}

/// `--yes` applies, and the summary is built from the outcome.
#[test]
pub(crate) fn a_confirmed_import_applies_and_summarizes_what_happened() {
    let (_directory, store, input) = import_fixture("import-apply");

    let run = froe_import(
        &store,
        &["--input", input.to_str().expect("utf-8"), "--yes"],
    );

    assert_eq!(run.status.code(), Some(0), "{}", run.stderr);
    assert!(
        run.stdout
            .contains("imported 1 index at checkpoint checkpoint-1"),
        "the summary names what was imported and where from: {}",
        run.stdout
    );
    assert!(
        run.stdout.contains("head ") && run.stdout.contains(" -> "),
        "the summary names the head move: {}",
        run.stdout
    );
    assert!(
        run.stdout.contains("reindexCount 1"),
        "the summary names the bookkeeping: {}",
        run.stdout
    );
}

/// A path with no index directory is refused by name rather than silently
/// producing an empty plan.
#[test]
pub(crate) fn a_named_index_with_no_directory_is_refused_by_the_import_command() {
    let (_directory, store, input) = import_fixture("import-named-missing");

    let run = froe_import(
        &store,
        &[
            "--input",
            input.to_str().expect("utf-8"),
            "--index",
            "/oak:index/absent",
            "--dry-run",
        ],
    );

    assert_ne!(run.status.code(), Some(0));
    assert!(
        run.stderr.contains("/oak:index/absent"),
        "the refusal names the path: {}",
        run.stderr
    );
}

/// A definitions file that describes a different definition is refused,
/// naming the difference and the remedy.
#[test]
pub(crate) fn a_drifting_definitions_file_is_refused_by_the_import_command() {
    let (_directory, store, input) = import_fixture("import-drift");

    let path = input.join("index-definitions.json");
    let content = std::fs::read_to_string(&path).expect("read the definitions file");
    let opening = "\"/oak:index/lucene\": {";
    let at = content
        .find(opening)
        .expect("the file carries the definition")
        + opening.len();
    let mut edited = content;
    edited.insert_str(at, "\n    \"evaluatePathRestrictions\": true,");
    std::fs::write(&path, edited).expect("rewrite the definitions file");

    let run = froe_import(
        &store,
        &["--input", input.to_str().expect("utf-8"), "--dry-run"],
    );

    assert_ne!(run.status.code(), Some(0));
    assert!(
        run.stderr.contains("/evaluatePathRestrictions")
            && run.stderr.contains("never a definition change"),
        "the refusal names the difference and the remedy: {}",
        run.stderr
    );
}

/// Progress is a report, and a report never mixes with the plan an operator
/// reads.
#[test]
pub(crate) fn reporting_never_reaches_the_standard_output_of_an_import_plan() {
    for progress in ["always", "never", "auto"] {
        let (_directory, store, input) = import_fixture(&format!("import-reporting-{progress}"));
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_froe"));
        command
            .arg("--progress")
            .arg(progress)
            .arg("index")
            .arg("import")
            .arg(&store)
            .arg("--input")
            .arg(&input)
            .arg("--dry-run");
        let result = command.output().expect("run froe index import");
        let stdout = String::from_utf8_lossy(&result.stdout).into_owned();

        assert!(
            stdout.starts_with("import plan for"),
            "--progress {progress} put something before the plan: {stdout}"
        );
        for reported in ["copying index files", "\r"] {
            assert!(
                !stdout.contains(reported),
                "--progress {progress} leaked {reported:?} into standard output: {stdout}"
            );
        }
    }
}

#[test]
pub(crate) fn dump_and_import_sanitize_hostile_paths() {
    let directory = TestDirectory::new("transport-sanitize");
    let store = directory.path.join("store-\u{1b}-\u{202e}");
    let dump_dir = directory.path.join("dump-\u{1b}-\u{202e}");
    std::fs::create_dir_all(&store).expect("create hostile store");
    build_store(&store);

    let dump = froe_dump(&store, &["--output", dump_dir.to_str().expect("utf-8")]);
    assert_eq!(dump.status.code(), Some(0), "{}", dump.stderr);
    assert!(
        !dump.stdout.as_bytes().contains(&0x1b) && !dump.stdout.contains('\u{202e}'),
        "raw controls reached dump stdout:\n{}",
        dump.stdout
    );
    assert!(
        dump.stdout.contains(r"\u{1b}") && dump.stdout.contains(r"\u{202e}"),
        "expected sanitized escapes in dump stdout:\n{}",
        dump.stdout
    );

    let input = dump_dir.join("index-dumps");
    let import = froe_import(
        &store,
        &["--input", input.to_str().expect("utf-8"), "--dry-run"],
    );
    assert_eq!(import.status.code(), Some(0), "{}", import.stderr);
    assert!(
        !import.stdout.as_bytes().contains(&0x1b) && !import.stdout.contains('\u{202e}'),
        "raw controls reached import stdout:\n{}",
        import.stdout
    );
    assert!(
        import.stdout.contains(r"\u{1b}") && import.stdout.contains(r"\u{202e}"),
        "expected sanitized escapes in import stdout:\n{}",
        import.stdout
    );
}
