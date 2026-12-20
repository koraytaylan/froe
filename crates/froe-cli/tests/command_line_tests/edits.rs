//! `froe apply`, `set`, `remove`, `move` and `copy`: dry runs, confirmed
//! and refused edits, and a `get` → edit → `apply` → `get` round trip.

use froe::content::property::PropertyType;
use froe::writer::record_writer::{
    PropertyToWrite, PropertyValuesToWrite, RecordWriter, SegmentSink, sort_properties_for_template,
};

use super::*;

/// A node to write: primary type, properties as text, children.
#[derive(Default)]
struct Node {
    primary: Option<&'static str>,
    properties: Vec<(&'static str, PropertyType, Vec<String>, bool)>,
    children: Vec<(String, Node)>,
}

impl Node {
    fn typed(primary: &'static str) -> Self {
        Node {
            primary: Some(primary),
            ..Node::default()
        }
    }

    fn property(
        mut self,
        name: &'static str,
        property_type: PropertyType,
        values: &[&str],
        multiple: bool,
    ) -> Self {
        self.properties.push((
            name,
            property_type,
            values.iter().map(|value| (*value).to_owned()).collect(),
            multiple,
        ));
        self
    }

    fn child(mut self, name: &str, child: Node) -> Self {
        self.children.push((name.to_owned(), child));
        self
    }
}

fn write<Sink: SegmentSink>(
    writer: &mut RecordWriter<Sink>,
    node: &Node,
) -> froe::segment::record::RecordIdentifier {
    let mut properties = Vec::new();
    for (name, property_type, values, multiple) in &node.properties {
        let records: Vec<_> = values
            .iter()
            .map(|value| writer.write_string(value).expect("value"))
            .collect();
        properties.push(PropertyToWrite {
            name: (*name).to_owned(),
            property_type: *property_type,
            values: if *multiple {
                PropertyValuesToWrite::Multiple(records)
            } else {
                PropertyValuesToWrite::Single(records[0])
            },
        });
    }
    sort_properties_for_template(&mut properties);
    let mut children: Vec<_> = node
        .children
        .iter()
        .map(|(name, child)| (name.clone(), write(writer, child)))
        .collect();
    let children = match children.len() {
        0 => ChildNodesToWrite::Zero,
        1 => {
            let (name, node) = children.remove(0);
            ChildNodesToWrite::One { name, node }
        }
        _ => ChildNodesToWrite::Many(children),
    };
    writer
        .write_node(node.primary, &[], &children, &properties)
        .expect("node")
}

/// A compiled node type with residual definitions, as Oak registers
/// `nt:unstructured`-like types.
fn node_type(name: &'static str, orderable: bool, is_abstract: bool, mixin: bool) -> Node {
    let boolean = |value: bool| if value { "true" } else { "false" };
    let mut node = Node::typed("nt:nodeType")
        .property("jcr:nodeTypeName", PropertyType::Name, &[name], false)
        .property(
            "jcr:isMixin",
            PropertyType::Boolean,
            &[boolean(mixin)],
            false,
        )
        .property(
            "jcr:isAbstract",
            PropertyType::Boolean,
            &[boolean(is_abstract)],
            false,
        )
        .property(
            "jcr:hasOrderableChildNodes",
            PropertyType::Boolean,
            &[boolean(orderable)],
            false,
        )
        .property(
            "rep:supertypes",
            PropertyType::Name,
            if mixin || name == "nt:base" {
                &[][..]
            } else {
                &["nt:base"][..]
            },
            true,
        );
    if !mixin {
        node = node
            .child(
                "rep:residualPropertyDefinitions",
                Node::typed("nt:unstructured")
                    .child(
                        "UNDEFINED",
                        Node::typed("nt:propertyDefinition").property(
                            "jcr:requiredType",
                            PropertyType::String,
                            &["UNDEFINED"],
                            false,
                        ),
                    )
                    .child(
                        "UNDEFINEDS",
                        Node::typed("nt:propertyDefinition").property(
                            "jcr:requiredType",
                            PropertyType::String,
                            &["UNDEFINED"],
                            false,
                        ),
                    ),
            )
            .child(
                "rep:residualChildNodeDefinitions",
                Node::typed("nt:unstructured")
                    .child("nt:base", Node::typed("nt:childNodeDefinition")),
            );
    }
    node
}

/// `mix:referenceable` as Oak compiles it: an autocreated, mandatory,
/// protected `jcr:uuid`, which a new node draws at random.
fn referenceable() -> Node {
    node_type("mix:referenceable", false, false, true)
        .property(
            "rep:protectedProperties",
            PropertyType::Name,
            &["jcr:uuid"],
            true,
        )
        .property(
            "rep:mandatoryProperties",
            PropertyType::Name,
            &["jcr:uuid"],
            true,
        )
        .child(
            "rep:namedPropertyDefinitions",
            Node::typed("nt:unstructured").child(
                "rep:uuid",
                Node::typed("nt:unstructured").child(
                    "STRING",
                    Node::typed("nt:propertyDefinition")
                        .property("jcr:autoCreated", PropertyType::Boolean, &["true"], false)
                        .property("jcr:mandatory", PropertyType::Boolean, &["true"], false)
                        .property("jcr:protected", PropertyType::Boolean, &["true"], false)
                        .property("jcr:multiple", PropertyType::Boolean, &["false"], false)
                        .property("jcr:requiredType", PropertyType::String, &["STRING"], false),
                ),
            ),
        )
}

/// The edit fixture: a registry, namespaces, `/content/page` titled
/// "Home" with a sibling `/content/other`.
fn edit_store(name: &str) -> (TestDirectory, std::path::PathBuf) {
    let directory = TestDirectory::new(name);
    let path = directory.path.join("segmentstore");
    std::fs::create_dir_all(&path).expect("create store directory");
    let prefixes = ["jcr", "nt", "mix", "rep", "sling"];
    let mut namespaces = Node::typed("rep:Unstructured").child(
        "rep:nsdata",
        Node::typed("rep:Unstructured").property(
            "rep:prefixes",
            PropertyType::String,
            &prefixes,
            true,
        ),
    );
    for prefix in prefixes {
        namespaces = namespaces.property(
            prefix,
            PropertyType::String,
            &["http://example.com/"],
            false,
        );
    }
    let types = Node::typed("rep:nodeTypes")
        .child("nt:base", node_type("nt:base", false, true, false))
        .child(
            "nt:unstructured",
            node_type("nt:unstructured", true, false, false),
        )
        .child("nt:folder", node_type("nt:folder", false, false, false))
        .child("rep:root", node_type("rep:root", false, false, false))
        .child("mix:title", node_type("mix:title", false, false, true))
        .child("mix:referenceable", referenceable());
    let root = Node::typed("rep:root")
        .child(
            "jcr:system",
            Node::typed("rep:system")
                .child("jcr:nodeTypes", types)
                .child("rep:namespaces", namespaces),
        )
        .child(
            "content",
            Node::typed("nt:folder")
                .child(
                    "page",
                    Node::typed("nt:unstructured")
                        .property("jcr:title", PropertyType::String, &["Home"], false)
                        .property("tags", PropertyType::String, &["a", "b"], true),
                )
                .child("other", Node::typed("nt:folder")),
        );
    let super_root = Node::default()
        .child("root", root)
        .child("checkpoints", Node::default());
    let store = WritableRepository::open(&path).expect("open");
    let generation = store.writing_generation().expect("generation");
    let mut writer = store.record_writer(generation);
    let head = write(&mut writer, &super_root);
    writer.finish().expect("finish");
    let previous = store.head();
    assert!(store.compare_and_set_head(previous, head));
    store.flush().expect("flush");
    store.close().expect("close");
    (directory, path)
}

struct Run {
    success: bool,
    stdout: String,
    stderr: String,
}

fn froe(arguments: &[&str], store: &std::path::Path, stdin: Option<&str>) -> Run {
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_froe"));
    command.arg(arguments[0]).arg(store).args(&arguments[1..]);
    command.stdin(std::process::Stdio::piped());
    command.stdout(std::process::Stdio::piped());
    command.stderr(std::process::Stdio::piped());
    let mut child = command.spawn().expect("run froe");
    {
        let mut input = child.stdin.take().expect("stdin");
        if let Some(text) = stdin {
            input.write_all(text.as_bytes()).expect("write stdin");
        }
    }
    let output = child.wait_with_output().expect("wait");
    Run {
        success: output.status.success(),
        stdout: String::from_utf8(output.stdout).expect("utf-8"),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

fn head(store: &std::path::Path) -> String {
    froe::store::Repository::open(store)
        .expect("open")
        .head_record_identifier()
        .to_string()
}

#[test]
fn get_and_remove_disambiguate_at_signs_in_node_paths() {
    let (_directory, store) = edit_store("edit-at-sign-paths");
    let batch = concat!(
        r#"{"op":"set","path":"/","property":"team","value":{"type":"String","value":"Root property"}}"#,
        "\n",
        r#"{"op":"add-node","path":"/@team","primaryType":"nt:unstructured","properties":{"@label":{"type":"String","value":"Team property"}}}"#,
        "\n",
        r#"{"op":"add-node","path":"/@team/jcr:content","primaryType":"nt:unstructured"}"#,
        "\n",
    );
    let setup = froe(&["apply", "-", "--yes"], &store, Some(batch));
    assert!(setup.success, "{}", setup.stderr);

    let root_property = froe(&["get", "/@team"], &store, None);
    assert!(root_property.success, "{}", root_property.stderr);
    assert_eq!(
        root_property.stdout,
        "{\"type\":\"String\",\"value\":\"Root property\"}\n"
    );
    for path in [&["/@team", "--node"][..], &["/@team/jcr:content"]] {
        let node = froe(&[&["get"], path].concat(), &store, None);
        assert!(node.success, "{}", node.stderr);
        assert!(node.stdout.contains(r#""primaryType":"nt:unstructured""#));
    }
    for target in [&["/@team/@@label"][..], &["/@team", "--property", "@label"]] {
        let property = froe(&[&["get"], target].concat(), &store, None);
        assert!(property.success, "{}", property.stderr);
        assert_eq!(
            property.stdout,
            "{\"type\":\"String\",\"value\":\"Team property\"}\n"
        );
    }

    for target in [
        &["/@team/jcr:content"][..],
        &["/@team", "--property", "@label"],
        &["/@team", "--node"],
    ] {
        let removal = froe(&[&["remove", "--yes"], target].concat(), &store, None);
        assert!(removal.success, "{}", removal.stderr);
        let lookup = froe(&[&["get"], target].concat(), &store, None);
        assert!(!lookup.success, "removed target still found: {target:?}");
    }
    let property = froe(&["get", "/@team"], &store, None);
    assert!(property.success, "{}", property.stderr);
    assert_eq!(property.stdout, root_property.stdout);
}

#[test]
pub(crate) fn get_edit_apply_get_changes_exactly_the_edited_property() {
    let (directory, store) = edit_store("edit-round-trip");
    let before = froe(&["get", "/content/page"], &store, None);
    assert!(before.success, "{}", before.stderr);
    let title = froe(&["get", "/content/page/@jcr:title"], &store, None);
    assert_eq!(title.stdout, "{\"type\":\"String\",\"value\":\"Home\"}\n");

    let edited = title.stdout.trim_end().replace("Home", "Welcome");
    let batch = directory.path.join("edits.jsonl");
    std::fs::write(
        &batch,
        format!("{{\"op\":\"set\",\"path\":\"/content/page\",\"property\":\"jcr:title\",\"value\":{edited}}}\n"),
    )
    .expect("write the batch");
    let applied = froe(
        &["apply", batch.to_str().expect("path"), "--yes"],
        &store,
        None,
    );
    assert!(applied.success, "{}", applied.stderr);
    assert!(applied.stdout.contains("head moved"), "{}", applied.stdout);

    let after = froe(&["get", "/content/page"], &store, None);
    assert_eq!(
        after.stdout,
        before.stdout.replace("\"Home\"", "\"Welcome\"")
    );
}

#[test]
pub(crate) fn a_dry_run_prints_the_plan_and_changes_nothing() {
    let (_directory, store) = edit_store("edit-dry-run");
    let head_before = head(&store);
    let run = froe(
        &["set", "/content/page", "jcr:title", "Draft", "--dry-run"],
        &store,
        None,
    );
    assert!(run.success, "{}", run.stderr);
    assert!(
        run.stdout.contains("changed  /content/page"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains("dry-run: repository was not modified"),
        "{}",
        run.stdout
    );
    assert_eq!(head(&store), head_before);

    let json = froe(
        &["remove", "/content/other", "--dry-run", "--output", "json"],
        &store,
        None,
    );
    assert!(json.success, "{}", json.stderr);
    assert!(
        json.stdout.starts_with("{\"dry_run\":true"),
        "{}",
        json.stdout
    );
    assert!(
        json.stdout.contains("\"change\":\"removed\""),
        "{}",
        json.stdout
    );
    assert_eq!(head(&store), head_before);
}

#[test]
pub(crate) fn each_one_shot_command_applies_when_confirmed() {
    let (_directory, store) = edit_store("edit-one-shot");
    for arguments in [
        &[
            "set",
            "/content/page",
            "count",
            "3",
            "--type",
            "Long",
            "--yes",
        ][..],
        &[
            "set",
            "/content/page",
            "tags",
            "x",
            "y",
            "--multiple",
            "--yes",
        ],
        &["remove", "/content/page/@tags", "--yes"],
        &["move", "/content/other", "/content/moved", "--yes"],
        &["copy", "/content/page", "/content/copied", "--yes"],
        &["remove", "/content/moved", "--yes", "--output", "json"],
    ] {
        let run = froe(arguments, &store, None);
        assert!(run.success, "{arguments:?}: {}", run.stderr);
    }
    let count = froe(&["get", "/content/page/@count"], &store, None);
    assert_eq!(count.stdout, "{\"type\":\"Long\",\"value\":3}\n");
    assert!(!froe(&["get", "/content/page/@tags"], &store, None).success);
    assert!(!froe(&["get", "/content/moved"], &store, None).success);
    let copied = froe(&["get", "/content/copied/@jcr:title"], &store, None);
    assert_eq!(copied.stdout, "{\"type\":\"String\",\"value\":\"Home\"}\n");
}

#[test]
pub(crate) fn refused_and_cancelled_edits_leave_the_head_where_it_was() {
    let (_directory, store) = edit_store("edit-refused");
    let head_before = head(&store);

    let refused = froe(
        &["set", "/jcr:system/jcr:nodeTypes", "x", "y", "--yes"],
        &store,
        None,
    );
    assert!(!refused.success);
    assert!(
        refused.stderr.contains("R-system-protected"),
        "{}",
        refused.stderr
    );

    let missing = froe(&["remove", "/content/absent", "--yes"], &store, None);
    assert!(!missing.success);
    assert!(
        missing.stderr.contains("no node at /content/absent"),
        "{}",
        missing.stderr
    );

    let stale = froe(
        &[
            "set",
            "/content/page",
            "jcr:title",
            "x",
            "--yes",
            "--expect-head",
            "0a0a0a0a-0a0a-4a0a-8a0a-0a0a0a0a0a0a.00000010",
        ],
        &store,
        None,
    );
    assert!(!stale.success);
    assert!(
        stale.stderr.contains("not the expected"),
        "{}",
        stale.stderr
    );

    let cancelled = froe(
        &["set", "/content/page", "jcr:title", "x"],
        &store,
        Some("no\n"),
    );
    assert!(!cancelled.success);
    assert!(
        cancelled.stderr.contains("edit cancelled"),
        "{}",
        cancelled.stderr
    );

    let malformed = froe(&["apply", "-"], &store, Some("{\"op\":\"set\"}\n"));
    assert!(!malformed.success);
    assert!(malformed.stderr.contains("line 1"), "{}", malformed.stderr);

    assert_eq!(head(&store), head_before);
}

#[test]
pub(crate) fn the_session_flags_are_checked_and_the_generated_values_reported() {
    let (_directory, store) = edit_store("edit-session-flags");
    let head_before = head(&store);
    let batch =
        "{\"op\":\"add-node\",\"path\":\"/content/new\",\"primaryType\":\"nt:unstructured\"}\n";
    let run = froe(
        &[
            "apply",
            "-",
            "--dry-run",
            "--output",
            "json",
            "--user",
            "editor",
            "--now",
            "2024-02-29T13:14:15.678+02:00",
            "--time-zone=-05:30",
            "--no-auto-version",
        ],
        &store,
        Some(batch),
    );
    assert!(run.success, "{}", run.stderr);
    assert!(run.stdout.contains("\"generated\":["), "{}", run.stdout);
    assert!(run.stdout.contains("\"versioning\":[]"), "{}", run.stdout);
    for (flag, value) in [
        ("--now", "2024-02-29T13:14:15Z"),
        ("--now", "2024-02-30T00:00:00.000Z"),
        ("--time-zone", "Europe/Paris"),
    ] {
        let run = froe(
            &["apply", "-", "--dry-run", flag, value],
            &store,
            Some(batch),
        );
        assert!(!run.success, "{flag} {value} was accepted");
        assert!(run.stderr.contains(flag), "{}", run.stderr);
    }
    assert_eq!(head(&store), head_before);
}

#[test]
pub(crate) fn a_large_binary_goes_to_the_named_data_store() {
    let (directory, store) = edit_store("edit-data-store");
    let data_store = directory.path.join("datastore");
    std::fs::create_dir_all(&data_store).expect("create the data store");
    let file = directory.path.join("data.bin");
    let content: Vec<u8> = (0..20_000u32).map(|index| (index % 13) as u8).collect();
    std::fs::write(&file, &content).expect("write the binary");
    let arguments = |extra: &[&'static str]| {
        let mut arguments = vec![
            "set".to_owned(),
            "/content/page".to_owned(),
            "data".to_owned(),
            file.to_str().expect("path").to_owned(),
            "--type".to_owned(),
            "Binary".to_owned(),
            "--data-store".to_owned(),
            data_store.to_str().expect("path").to_owned(),
        ];
        arguments.extend(extra.iter().map(|argument| (*argument).to_owned()));
        arguments
    };
    let record_count = || {
        let mut count = 0;
        let mut pending = vec![data_store.clone()];
        while let Some(directory) = pending.pop() {
            for entry in std::fs::read_dir(directory).expect("read the data store") {
                let path = entry.expect("entry").path();
                if path.is_dir() {
                    pending.push(path);
                } else {
                    count += 1;
                }
            }
        }
        count
    };
    let head_before = head(&store);
    let dry = arguments(&["--dry-run", "--output", "json"]);
    let dry: Vec<&str> = dry.iter().map(String::as_str).collect();
    let run = froe(&dry, &store, None);
    assert!(run.success, "{}", run.stderr);
    assert!(run.stdout.contains("#20000\""), "{}", run.stdout);
    assert_eq!(record_count(), 0, "the dry run wrote a record");
    assert_eq!(head(&store), head_before);

    // An in-memory id with a minimum record length above the content.
    let inline = arguments(&["--dry-run", "--data-store-min-record-length", "20000"]);
    let inline: Vec<&str> = inline.iter().map(String::as_str).collect();
    let run = froe(&inline, &store, None);
    assert!(run.success, "{}", run.stderr);
    assert!(run.stdout.contains("blob 0x000102"), "{}", run.stdout);

    let apply = arguments(&["--yes"]);
    let apply: Vec<&str> = apply.iter().map(String::as_str).collect();
    let run = froe(&apply, &store, None);
    assert!(run.success, "{}", run.stderr);
    assert!(run.stdout.contains("#20000"), "{}", run.stdout);
    assert_eq!(record_count(), 1);
    assert_ne!(head(&store), head_before);

    // The record-length flags need the data store.
    let run = froe(
        &[
            "set",
            "/content/page",
            "jcr:title",
            "x",
            "--dry-run",
            "--data-store-length-in-id",
            "false",
        ],
        &store,
        None,
    );
    assert!(!run.success);
    assert!(run.stderr.contains("--data-store"), "{}", run.stderr);
}

// SHA-256 of 22,000 'x' bytes.
const TRANSIENT_DIGEST: &str = "db02b791d9c36f97f56b41e6bb54ea026f87195f4d95ba09fd1a979d34f91980";

fn transient_binary_batch(
    directory: &TestDirectory,
    after_removal: &str,
) -> (std::path::PathBuf, std::path::PathBuf) {
    let data_store = directory.path.join("datastore");
    std::fs::create_dir(&data_store).unwrap();
    std::fs::write(directory.path.join("data.bin"), vec![b'x'; 22_000]).unwrap();
    let batch = directory.path.join("edits.jsonl");
    let operations = concat!(
        r#"{"op":"set","path":"/content/page","property":"data","value":{"type":"Binary","value":{"file":"data.bin"}}}"#,
        "\n",
        r#"{"op":"remove-property","path":"/content/page","property":"data"}"#,
        "\n",
    );
    std::fs::write(&batch, format!("{operations}{after_removal}")).unwrap();
    (batch, data_store)
}

fn assert_storage_prompt_cancelled(cancelled: &Run, effect: &str) {
    assert!(!cancelled.success);
    assert_eq!(cancelled.stdout, "");
    let (preview, _) = cancelled.stderr.split_once("Continue?").expect("prompt");
    assert!(preview.contains(effect));
    assert!(preview.contains("without moving the head"));
}

#[test]
fn a_transient_binary_requires_confirmation_even_without_a_head_move() {
    use crate::filesystem_snapshot::directory_snapshot;

    let (directory, store) = edit_store("edit-transient");
    let (batch, data_store) = transient_binary_batch(&directory, "");
    let arguments = [
        "apply",
        batch.to_str().unwrap(),
        "--data-store",
        data_store.to_str().unwrap(),
    ];
    let run = |flags: &[&str], answer| froe(&[&arguments[..], flags].concat(), &store, answer);
    let original = head(&store);
    let journal = store.join("journal.log");
    let original_journal = std::fs::read(&journal).unwrap();
    let repository_before = directory_snapshot(&store);
    let records_before = directory_snapshot(&data_store);
    let effect = format!("data store record {TRANSIENT_DIGEST}#22000");
    let created = format!(r#""created_binaries":["{TRANSIENT_DIGEST}#22000"]"#);

    let dry = run(&["--dry-run"], None);
    assert!(dry.success, "{}", dry.stderr);
    assert!(dry.stdout.contains(&effect), "{}", dry.stdout);
    assert!(dry.stdout.contains("dry-run: repository was not modified"));
    let plan = run(&["--dry-run", "--output", "json"], None);
    assert!(plan.success, "{}", plan.stderr);
    assert!(plan.stdout.contains(&created));
    assert!(
        plan.stdout
            .contains(r#""would_change":false,"would_write_storage":true"#)
    );
    assert_eq!(directory_snapshot(&store), repository_before);

    let cancelled = run(&["--output", "json"], Some("n\n"));
    assert_storage_prompt_cancelled(&cancelled, &effect);
    assert_eq!(directory_snapshot(&data_store), records_before);

    let accepted = run(&[], Some("y\n"));
    assert!(accepted.success, "{}", accepted.stderr);
    assert_eq!(accepted.stdout.matches(&effect).count(), 1);
    assert!(
        accepted
            .stdout
            .contains(&format!("head unchanged: {original}"))
    );
    assert!(!accepted.stdout.contains("head moved"));
    let record = data_store.join("db/02/b7").join(TRANSIENT_DIGEST);
    assert_eq!(std::fs::read(record).unwrap(), vec![b'x'; 22_000]);
    let repeated = run(&["--yes", "--output", "json"], None);
    assert!(repeated.success, "{}", repeated.stderr);
    assert!(repeated.stdout.contains(&created));
    assert!(repeated.stdout.contains(r#""head_after":null"#));
    assert_eq!(head(&store), original);
    assert_eq!(std::fs::read(journal).unwrap(), original_journal);
}

#[test]
fn a_transient_binary_is_reported_separately_from_published_content() {
    let (directory, store) = edit_store("edit-transient-title");
    let (batch, data_store) = transient_binary_batch(
        &directory,
        r#"{"op":"set","path":"/content/page","property":"jcr:title","value":{"type":"String","value":"Draft"}}"#,
    );
    let original = head(&store);
    let result = froe(
        &[
            "apply",
            batch.to_str().unwrap(),
            "--data-store",
            data_store.to_str().unwrap(),
            "--output",
            "json",
        ],
        &store,
        Some("y\n"),
    );
    assert!(result.success, "{}", result.stderr);
    let (preview, _) = result.stderr.split_once("Continue?").expect("prompt");
    assert!(preview.contains("changed  /content/page"));
    assert!(preview.contains(&format!("data store record {TRANSIENT_DIGEST}#22000")));
    assert!(result.stdout.contains(r#""binaries":[]"#));
    assert!(result.stdout.contains(&format!(
        r#""created_binaries":["{TRANSIENT_DIGEST}#22000"]"#
    )));
    let published = head(&store);
    assert_ne!(published, original);
    assert!(
        result
            .stdout
            .contains(&format!(r#""head_after":"{published}""#))
    );
    let record = data_store.join("db/02/b7").join(TRANSIENT_DIGEST);
    assert_eq!(std::fs::read(record).unwrap(), vec![b'x'; 22_000]);
    let title = froe(&["get", "/content/page/@jcr:title"], &store, None);
    assert_eq!(title.stdout, "{\"type\":\"String\",\"value\":\"Draft\"}\n");
    assert!(!froe(&["get", "/content/page/@data"], &store, None).success);
}

mod binary_tests;
mod json_effects;
mod replay;
mod review;
mod stream;

#[test]
fn a_transient_inline_binary_needs_no_confirmation_and_exposes_no_bytes() {
    let (directory, store) = edit_store("edit-transient-inline");
    let (batch, data_store) = transient_binary_batch(&directory, "");
    let original = head(&store);
    let result = froe(
        &[
            "apply",
            batch.to_str().unwrap(),
            "--data-store",
            data_store.to_str().unwrap(),
            "--data-store-min-record-length",
            "22000",
            "--output",
            "json",
        ],
        &store,
        None,
    );
    assert!(result.success, "{}", result.stderr);
    assert!(!result.stderr.contains("Continue?"));
    assert!(!result.stdout.contains("0x78"));
    assert!(result.stdout.contains(r#""created_binaries":[]"#));
    assert_eq!(head(&store), original);
    assert_eq!(std::fs::read_dir(data_store).unwrap().count(), 0);
}

/// The `generated` array of a JSON outcome.
fn generated_array(outcome: &str) -> &str {
    let start = outcome.find("\"generated\":[").expect("a generated array");
    outcome[start..].trim_end().trim_end_matches('}')
}

#[test]
pub(crate) fn a_dry_runs_generated_values_replay_exactly_with_generated() {
    let (directory, store) = edit_store("edit-generated");
    let head_before = head(&store);
    let batch = "{\"op\":\"add-node\",\"path\":\"/content/n\",\"primaryType\":\"nt:unstructured\",\"mixins\":[\"mix:referenceable\"]}\n";
    let dry = froe(
        &["apply", "-", "--dry-run", "--output", "json"],
        &store,
        Some(batch),
    );
    assert!(dry.success, "{}", dry.stderr);
    let plan = directory.path.join("plan.json");
    std::fs::write(&plan, &dry.stdout).expect("write the plan");
    let shown = generated_array(&dry.stdout);
    assert!(shown.contains("\"kind\":\"identifier\""), "{shown}");
    let uuid_start = shown.find("\"value\":\"").expect("a value") + 9;
    let uuid = &shown[uuid_start..uuid_start + 36];

    // A value the batch never generates refuses the replay, and so does a
    // file that is no log of generated values.
    let stray = directory.path.join("stray.jsonl");
    std::fs::write(
        &stray,
        format!(
            "{{\"path\":\"/content/other\",\"property\":\"jcr:uuid\",\"kind\":\"identifier\",\"value\":\"{uuid}\"}}\n"
        ),
    )
    .expect("write the stray value");
    let refused = froe(
        &[
            "apply",
            "-",
            "--yes",
            "--generated",
            stray.to_str().expect("path"),
        ],
        &store,
        Some(batch),
    );
    assert!(!refused.success);
    assert!(
        refused
            .stderr
            .contains("pinned generated value at /content/other"),
        "{}",
        refused.stderr
    );
    let malformed = directory.path.join("malformed.jsonl");
    std::fs::write(&malformed, "{\"path\":\"/n\"}\n").expect("write");
    let refused = froe(
        &[
            "apply",
            "-",
            "--dry-run",
            "--generated",
            malformed.to_str().expect("path"),
        ],
        &store,
        Some(batch),
    );
    assert!(!refused.success);
    assert!(
        refused.stderr.contains("--generated") && refused.stderr.contains("line 1"),
        "{}",
        refused.stderr
    );
    assert_eq!(head(&store), head_before);

    let applied = froe(
        &[
            "apply",
            "-",
            "--yes",
            "--output",
            "json",
            "--generated",
            plan.to_str().expect("path"),
        ],
        &store,
        Some(batch),
    );
    assert!(applied.success, "{}", applied.stderr);
    assert_eq!(generated_array(&applied.stdout), shown);
    let stored = froe(&["get", "/content/n/@jcr:uuid"], &store, None);
    assert_eq!(
        stored.stdout,
        format!("{{\"type\":\"String\",\"value\":\"{uuid}\"}}\n")
    );
}

#[test]
pub(crate) fn an_empty_user_is_refused() {
    let (_directory, store) = edit_store("edit-empty-user");
    let run = froe(
        &[
            "set",
            "/content/page",
            "jcr:title",
            "x",
            "--dry-run",
            "--user",
            "",
        ],
        &store,
        None,
    );
    assert!(!run.success);
    assert!(run.stderr.contains("--user"), "{}", run.stderr);
}

#[test]
pub(crate) fn set_handles_special_doubles_and_rejects_comma_injection() {
    let (_directory, store) = edit_store("edit-double-special");
    for special in ["NaN", "Infinity", "-Infinity"] {
        let dry = froe(
            &[
                "set",
                "--type",
                "Double",
                "--dry-run",
                "--",
                "/content/page",
                "metric",
                special,
            ],
            &store,
            None,
        );
        assert!(dry.success, "{special} failed: {}", dry.stderr);
    }

    let injected = froe(
        &[
            "set",
            "/content/page",
            "metrics",
            "1, 2",
            "--type",
            "Double",
            "--multiple",
            "--dry-run",
        ],
        &store,
        None,
    );
    assert!(
        !injected.success,
        "comma-injected Double must be rejected, stdout: {}",
        injected.stdout
    );
}

#[test]
fn binary_effects_are_visible_before_confirmation_in_both_formats() {
    let (directory, store) = edit_store("edit-confirm-binary");
    let original = head(&store);
    let file = directory.path.join("payload");
    std::fs::write(&file, b"image bytes\n").unwrap();
    let arguments = [
        "set",
        "/content/page",
        "file",
        file.to_str().unwrap(),
        "--type",
        "Binary",
    ];
    let binary = "binary   /content/page/@file: 12 bytes, crc32 fb878e6d";
    let text = froe(&arguments, &store, Some("n\n"));
    assert!(!text.success);
    assert!(text.stdout.contains(binary), "{}", text.stdout);
    let mut json = arguments.to_vec();
    json.extend(["--output", "json"]);
    let refused = froe(&json, &store, Some("n\n"));
    assert!(!refused.success);
    assert_eq!(refused.stdout, "");
    let (preview, _) = refused.stderr.split_once("Continue?").expect("prompt");
    assert!(preview.contains("changed  /content/page"));
    assert!(preview.contains(binary));
    assert_eq!(head(&store), original);
    let accepted = froe(&arguments, &store, Some("y\n"));
    assert!(accepted.success, "{}", accepted.stderr);
    assert_eq!(accepted.stdout.matches(binary).count(), 1);
    assert!(accepted.stdout.contains("head moved:"));
    assert_ne!(head(&store), original);
}

mod external_records;
