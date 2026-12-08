//! `froe get`: surgical reads in the edit format, against the head, a
//! checkpoint and an earlier revision.

use froe::content::property::PropertyType;
use froe::writer::commit::{create_checkpoint, replace_content_root};
use froe::writer::content_edit::{BinarySource, TypedValue, parse_node_spec, parse_property};
use froe::writer::record_writer::{
    PropertyToWrite, PropertyValuesToWrite, sort_properties_for_template,
};

use super::*;

/// Writes a content root holding `/content/page` (title, tags, count, a
/// binary, a hidden property) with one child, and returns its record.
fn write_content_root(
    store: &WritableRepository,
    title: &str,
) -> froe::segment::record::RecordIdentifier {
    let generation = store.writing_generation().expect("generation");
    let mut writer = store.record_writer(generation);
    let title = writer.write_string(title).expect("title");
    let first = writer.write_string("a").expect("tag");
    let second = writer.write_string("b").expect("tag");
    let count = writer.write_string("42").expect("count");
    let data = writer.write_binary_content(b"binary!").expect("binary");
    let hidden = writer.write_string("x").expect("hidden");
    let mut properties = vec![
        PropertyToWrite {
            name: "jcr:title".to_owned(),
            property_type: PropertyType::String,
            values: PropertyValuesToWrite::Single(title),
        },
        PropertyToWrite {
            name: "tags".to_owned(),
            property_type: PropertyType::String,
            values: PropertyValuesToWrite::Multiple(vec![first, second]),
        },
        PropertyToWrite {
            name: "count".to_owned(),
            property_type: PropertyType::Long,
            values: PropertyValuesToWrite::Single(count),
        },
        PropertyToWrite {
            name: "data".to_owned(),
            property_type: PropertyType::Binary,
            values: PropertyValuesToWrite::Single(data),
        },
        PropertyToWrite {
            name: ":hidden".to_owned(),
            property_type: PropertyType::String,
            values: PropertyValuesToWrite::Single(hidden),
        },
    ];
    sort_properties_for_template(&mut properties);
    let child = writer
        .write_node(Some("nt:unstructured"), &[], &ChildNodesToWrite::Zero, &[])
        .expect("child");
    let page = writer
        .write_node(
            Some("nt:unstructured"),
            &["mix:title".to_owned()],
            &ChildNodesToWrite::One {
                name: "child".to_owned(),
                node: child,
            },
            &properties,
        )
        .expect("page");
    let content = writer
        .write_node(
            Some("nt:folder"),
            &[],
            &ChildNodesToWrite::One {
                name: "page".to_owned(),
                node: page,
            },
            &[],
        )
        .expect("content");
    let root = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: "content".to_owned(),
                node: content,
            },
            &[],
        )
        .expect("root");
    writer.finish().expect("finish");
    root
}

/// Publishes a first head whose content root is `root`, and returns it.
fn write_first_head(
    store: &WritableRepository,
    root: froe::segment::record::RecordIdentifier,
) -> String {
    let generation = store.writing_generation().expect("generation");
    let mut writer = store.record_writer(generation);
    let head = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: "root".to_owned(),
                node: root,
            },
            &[],
        )
        .expect("super root");
    writer.finish().expect("finish");
    let previous = store.head();
    assert!(store.compare_and_set_head(previous, head));
    store.flush().expect("flush");
    head.to_string()
}

struct Store {
    _directory: TestDirectory,
    path: std::path::PathBuf,
    checkpoint: String,
    first_revision: String,
}

/// A store whose first revision titles the page "First", checkpointed,
/// and whose head titles it "Second".
fn store(name: &str) -> Store {
    let directory = TestDirectory::new(name);
    let path = directory.path.join("segmentstore");
    std::fs::create_dir_all(&path).expect("create store directory");
    let store = WritableRepository::open(&path).expect("open");
    let first = write_content_root(&store, "First");
    let first_revision = write_first_head(&store, first);
    let checkpoint = create_checkpoint(&store, 3_600_000, &[]).expect("checkpoint");
    let second = write_content_root(&store, "Second");
    replace_content_root(&store, second).expect("replace the content root");
    store.close().expect("close");
    Store {
        _directory: directory,
        path,
        checkpoint,
        first_revision,
    }
}

fn get(store: &Store, arguments: &[&str]) -> (bool, String, String) {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_froe"))
        .arg("get")
        .arg(&store.path)
        .args(arguments)
        .output()
        .expect("run froe get");
    (
        output.status.success(),
        String::from_utf8(output.stdout).expect("utf-8 stdout"),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn title_of(line: &str) -> TypedValue {
    let node = parse_node_spec(line.trim_end()).expect("get output parses as a node");
    node.properties
        .iter()
        .find(|(name, _)| name == "jcr:title")
        .expect("title")
        .1
        .values()[0]
        .clone()
}

#[test]
pub(crate) fn get_prints_a_node_that_parses_back_in_the_edit_format() {
    let store = store("get-node");
    let (success, stdout, stderr) = get(&store, &["/content/page"]);
    assert!(success, "{stderr}");
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    let node = parse_node_spec(stdout.trim_end()).expect("parses");
    assert_eq!(node.primary_type.as_deref(), Some("nt:unstructured"));
    assert_eq!(node.mixins, ["mix:title"]);
    assert!(node.children.is_empty(), "depth 0 prints no children");
    let names: Vec<&str> = node
        .properties
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    assert!(!names.contains(&":hidden"), "{names:?}");
    assert_eq!(title_of(&stdout), TypedValue::String("Second".to_owned()));
    let data = &node
        .properties
        .iter()
        .find(|(name, _)| name == "data")
        .expect("data")
        .1;
    assert!(matches!(
        data.values(),
        [TypedValue::Binary(BinarySource::Preserved {
            length: 7,
            ..
        })]
    ));

    let (success, stdout, _) = get(&store, &["/content/page", "--depth", "1"]);
    assert!(success);
    let node = parse_node_spec(stdout.trim_end()).expect("parses");
    assert_eq!(node.children.len(), 1);
    assert_eq!(node.children[0].0, "child");
}

#[test]
pub(crate) fn get_prints_one_property() {
    let store = store("get-property");
    let (success, stdout, stderr) = get(&store, &["/content/page/@tags"]);
    assert!(success, "{stderr}");
    let property = parse_property(stdout.trim_end()).expect("parses");
    assert!(property.is_multiple());
    assert_eq!(property.property_type(), PropertyType::String);
    assert_eq!(
        property.values(),
        [
            TypedValue::String("a".to_owned()),
            TypedValue::String("b".to_owned())
        ]
    );
    let (success, stdout, _) = get(&store, &["/content/page/@count"]);
    assert!(success);
    assert_eq!(stdout, "{\"type\":\"Long\",\"value\":42}\n");
}

#[test]
pub(crate) fn get_reads_a_checkpoint_and_an_earlier_revision() {
    let store = store("get-retained");
    let (success, stdout, stderr) = get(
        &store,
        &["/content/page", "--checkpoint", &store.checkpoint],
    );
    assert!(success, "{stderr}");
    assert_eq!(title_of(&stdout), TypedValue::String("First".to_owned()));
    let (success, stdout, stderr) = get(
        &store,
        &["/content/page", "--revision", &store.first_revision],
    );
    assert!(success, "{stderr}");
    assert_eq!(title_of(&stdout), TypedValue::String("First".to_owned()));
}

#[test]
pub(crate) fn get_fails_with_a_message_for_what_is_not_there() {
    let store = store("get-missing");
    for arguments in [
        &["/content/absent"][..],
        &["/content/page/@absent"],
        &["/content/page/@:hidden"],
        &["content/page"],
        &["/content/page", "--checkpoint", "no-such-checkpoint"],
        &["/content/page", "--revision", "not-a-record"],
    ] {
        let (success, stdout, stderr) = get(&store, arguments);
        assert!(!success, "{arguments:?} must fail");
        assert!(stdout.is_empty(), "{arguments:?} printed {stdout}");
        assert!(stderr.starts_with("froe: "), "{arguments:?}: {stderr}");
    }
}
