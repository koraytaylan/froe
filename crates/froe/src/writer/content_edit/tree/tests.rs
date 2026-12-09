use crate::content::node::NodeState;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::format::parse_operation;
use crate::writer::content_edit::model::{
    BinarySource, ContentPath, NodeSpec, Operation, TypedProperty, TypedValue,
};
use crate::writer::content_edit::snapshot::{node_at, node_spec};
use crate::writer::memory_segments::MemorySegments;
use crate::writer::record_writer::RecordWriter;
use crate::writer::segment_builder::GarbageCollectionGeneration;

use super::{ChangeScope, ContentChange, EditTree};
use crate::writer::content_edit::problem::{EditError, EditProblem};

const GENERATION: GarbageCollectionGeneration = GarbageCollectionGeneration {
    generation: 1,
    full_generation: 1,
    is_compacted: false,
};

const SIBLINGS: usize = 40;

fn writer() -> RecordWriter<MemorySegments> {
    RecordWriter::new(MemorySegments::default(), GENERATION)
}

/// A super-root over `/content/parent` with [`SIBLINGS`] children
/// `child<i>`, each titled, and a `checkpoints` child; `/content/parent`
/// carries `keep` and `title`.
fn store() -> (MemorySegments, RecordIdentifier) {
    use crate::writer::content_edit::fixture::{Node, standard_types, store};
    let mut parent = Node::typed("nt:unstructured")
        .mixin("mix:title")
        .string("keep", "kept")
        .string("title", "parent");
    for index in 0..SIBLINGS {
        parent = parent.child(
            &format!("child{index}"),
            Node::typed("nt:unstructured")
                .string("jcr:title", &format!("title {index}"))
                .string("keep", "kept"),
        );
    }
    store(
        &standard_types(),
        vec![(
            "content",
            Node::typed("sling:Folder").child("parent", parent),
        )],
    )
}

fn operations(lines: &[&str]) -> Vec<Operation> {
    lines
        .iter()
        .map(|line| parse_operation(line).unwrap())
        .collect()
}

fn path(text: &str) -> ContentPath {
    ContentPath::parse(text).unwrap()
}

/// Resolves and writes `lines` over a fresh store, merging what was
/// written into it. Returns the store, the old head and the written
/// outcome (`None` for no change).
fn edit(
    lines: &[&str],
) -> (
    MemorySegments,
    RecordIdentifier,
    Option<super::WrittenContent>,
) {
    let (mut store, head) = store();
    let written = {
        let tree = EditTree::resolve(&store, head, &operations(lines)).unwrap();
        let mut writer = writer();
        let written = tree.write(&mut writer).unwrap();
        let segments = writer.finish().unwrap();
        (written, segments)
    };
    store.segments.extend(written.1.segments);
    (store, head, written.0)
}

fn refusal(
    store: &MemorySegments,
    head: RecordIdentifier,
    lines: &[&str],
) -> (Option<usize>, EditProblem) {
    match EditTree::resolve(store, head, &operations(lines)) {
        Err(EditError::Refused { operation, problem }) => (operation, problem),
        Err(other) => panic!("store failure: {other}"),
        Ok(_) => panic!("{lines:?} resolved"),
    }
}

fn content_root(store: &MemorySegments, head: RecordIdentifier) -> NodeState<'_> {
    NodeState::new(store, head)
        .child_node("root")
        .unwrap()
        .unwrap()
}

fn record_at(store: &MemorySegments, head: RecordIdentifier, at: &str) -> RecordIdentifier {
    node_at(content_root(store, head), &path(at))
        .unwrap()
        .unwrap()
        .record_identifier()
}

fn title(store: &MemorySegments, head: RecordIdentifier, at: &str) -> Option<TypedProperty> {
    node_spec(
        &node_at(content_root(store, head), &path(at))
            .unwrap()
            .unwrap(),
        0,
    )
    .unwrap()
    .properties
    .into_iter()
    .find(|(name, _)| name == "jcr:title")
    .map(|(_, property)| property)
}

fn string(text: &str) -> TypedProperty {
    TypedProperty::single(TypedValue::String(text.to_owned()))
}

#[test]
fn many_edits_under_one_parent_write_the_parent_once_and_share_the_rest() {
    const EDITED: usize = 10;
    let mut lines: Vec<String> = (0..EDITED)
        .map(|index| {
            format!(
                r#"{{"op":"set","path":"/content/parent/child{index}","property":"jcr:title","value":{{"type":"String","value":"edited {index}"}}}}"#
            )
        })
        .collect();
    lines.push(
        r#"{"op":"set","path":"/content/parent","property":"title","value":{"type":"String","value":"edited"}}"#
            .to_owned(),
    );
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let (store, old_head, written) = edit(&lines);
    let written = written.expect("a change");

    // The edited children, the parent, /content, the root, the super-root.
    assert_eq!(written.nodes_written, EDITED + 4);
    assert_eq!(written.changes.len(), EDITED + 1);

    for index in 0..SIBLINGS {
        let at = format!("/content/parent/child{index}");
        if index < EDITED {
            assert_eq!(
                title(&store, written.head, &at),
                Some(string(&format!("edited {index}")))
            );
        } else {
            assert_eq!(
                record_at(&store, written.head, &at),
                record_at(&store, old_head, &at),
                "an untouched sibling keeps its record"
            );
        }
    }
    let parent = node_at(content_root(&store, written.head), &path("/content/parent"))
        .unwrap()
        .unwrap();
    let spec = node_spec(&parent, 0).unwrap();
    assert_eq!(spec.mixins, ["mix:title"]);
    let keep = |head| {
        node_at(content_root(&store, head), &path("/content/parent"))
            .unwrap()
            .unwrap()
            .property("keep")
            .unwrap()
    };
    assert_eq!(keep(written.head), keep(old_head));
    // The checkpoints child is carried by identity.
    let checkpoints = |head| {
        NodeState::new(&store, head)
            .child_node("checkpoints")
            .unwrap()
            .unwrap()
            .record_identifier()
    };
    assert_eq!(checkpoints(written.head), checkpoints(old_head));
}

#[test]
fn each_operation_reads_the_effects_of_the_ones_before_it() {
    let (store, _, written) = edit(&[
        r#"{"op":"add-node","path":"/content/new","primaryType":"nt:unstructured","mixins":["mix:title"],"properties":{"a":{"type":"Long","value":1}},"children":{"inner":{"primaryType":"nt:unstructured"}}}"#,
        r#"{"op":"test","path":"/content/new/inner","exists":true}"#,
        r#"{"op":"set","path":"/content/new/inner","property":"b","value":{"type":"Boolean","value":true}}"#,
        r#"{"op":"test","path":"/content/new/inner","property":"b","equals":{"type":"Boolean","value":true}}"#,
        r#"{"op":"remove-node","path":"/content/parent/child3"}"#,
        r#"{"op":"test","path":"/content/parent/child3","exists":false}"#,
        r#"{"op":"remove-property","path":"/content/parent/child4","property":"keep"}"#,
        r#"{"op":"test","path":"/content/parent/child4","property":"keep","absent":true}"#,
        r#"{"op":"set-mixins","path":"/content/parent/child5","mixins":["mix:title"]}"#,
        r#"{"op":"test","path":"/content/parent/child5","property":"jcr:mixinTypes","equals":{"type":"Name","values":["mix:title"]}}"#,
    ]);
    let written = written.unwrap();
    let root = content_root(&store, written.head);

    let new = node_spec(&node_at(root, &path("/content/new")).unwrap().unwrap(), 1).unwrap();
    let mut expected = NodeSpec {
        primary_type: Some("nt:unstructured".to_owned()),
        mixins: vec!["mix:title".to_owned()],
        properties: vec![("a".to_owned(), TypedProperty::single(TypedValue::Long(1)))],
        children: Vec::new(),
    };
    expected.children.push((
        "inner".to_owned(),
        NodeSpec {
            primary_type: Some("nt:unstructured".to_owned()),
            properties: vec![(
                "b".to_owned(),
                TypedProperty::single(TypedValue::Boolean(true)),
            )],
            ..NodeSpec::default()
        },
    ));
    assert_eq!(new, expected);
    assert!(
        node_at(root, &path("/content/parent/child3"))
            .unwrap()
            .is_none()
    );
    let four = node_spec(
        &node_at(root, &path("/content/parent/child4"))
            .unwrap()
            .unwrap(),
        0,
    )
    .unwrap();
    assert!(four.properties.iter().all(|(name, _)| name != "keep"));
    let five = node_spec(
        &node_at(root, &path("/content/parent/child5"))
            .unwrap()
            .unwrap(),
        0,
    )
    .unwrap();
    assert_eq!(five.mixins, ["mix:title"]);

    let paths: Vec<(&str, bool, bool)> = written
        .changes
        .iter()
        .map(|change| {
            (
                change.path.as_str(),
                change.before.is_some(),
                change.after.is_some(),
            )
        })
        .collect();
    assert_eq!(
        paths,
        [
            ("/content/new", false, true),
            ("/content/parent/child3", true, false),
            ("/content/parent/child4", true, true),
            ("/content/parent/child5", true, true),
        ]
    );
}

#[test]
fn a_batch_of_no_ops_changes_nothing() {
    let (_, _, written) = edit(&[
        r#"{"op":"set","path":"/content/parent/child1","property":"jcr:title","value":{"type":"String","value":"title 1"}}"#,
        r#"{"op":"set","path":"/content/parent/child2","property":"jcr:title","value":{"type":"String","value":"other"}}"#,
        r#"{"op":"set","path":"/content/parent/child2","property":"jcr:title","value":{"type":"String","value":"title 2"}}"#,
        r#"{"op":"set-mixins","path":"/content/parent","mixins":["mix:title"]}"#,
        r#"{"op":"add-node","path":"/content/transient","primaryType":"nt:unstructured"}"#,
        r#"{"op":"remove-node","path":"/content/transient"}"#,
        r#"{"op":"test","path":"/content/parent","exists":true}"#,
    ]);
    assert!(written.is_none());
}

#[test]
fn a_removed_and_re_added_node_is_one_change_from_the_old_record() {
    let (store, old_head, written) = edit(&[
        r#"{"op":"remove-node","path":"/content/parent/child9"}"#,
        r#"{"op":"add-node","path":"/content/parent/child9","primaryType":"nt:folder"}"#,
    ]);
    let written = written.unwrap();
    assert_eq!(
        written.changes,
        [ContentChange {
            path: path("/content/parent/child9"),
            before: Some(record_at(&store, old_head, "/content/parent/child9")),
            after: Some(record_at(&store, written.head, "/content/parent/child9")),
            scope: ChangeScope::Subtree,
        }]
    );
    assert_eq!(title(&store, written.head, "/content/parent/child9"), None);
}

#[test]
fn binaries_are_written_inline_or_kept_by_record() {
    let large: Vec<u8> = (0..70_000u32).map(|index| (index % 251) as u8).collect();
    let set = Operation::Set {
        path: path("/content/parent"),
        name: "data".to_owned(),
        property: TypedProperty::single(TypedValue::Binary(BinarySource::Inline(large.clone()))),
    };
    let (mut store, old_head) = store();
    let head = {
        let tree = EditTree::resolve(&store, old_head, &[set]).unwrap();
        let mut writer = writer();
        let head = tree.write(&mut writer).unwrap().unwrap().head;
        let segments = writer.finish().unwrap();
        drop(tree);
        store.segments.extend(segments.segments);
        head
    };
    let parent = node_at(content_root(&store, head), &path("/content/parent"))
        .unwrap()
        .unwrap();
    let data = node_spec(&parent, 0)
        .unwrap()
        .properties
        .into_iter()
        .find(|(name, _)| name == "data")
        .unwrap()
        .1;
    let [TypedValue::Binary(BinarySource::Preserved { record, length })] = data.values() else {
        panic!("{data:?}");
    };
    assert_eq!(*length, large.len() as u64);
    assert_eq!(
        crate::content::value::read_binary_content(&store, *record).unwrap(),
        large
    );

    // The printed record round-trips as a preserved binary, by identity.
    let preserved = format!(
        r#"{{"op":"set","path":"/content/parent/child0","property":"copy","value":{}}}"#,
        crate::writer::content_edit::format::print_property(&data)
    );
    let tree = EditTree::resolve(&store, head, &operations(&[&preserved])).unwrap();
    let mut writer = writer();
    let again = tree.write(&mut writer).unwrap().unwrap();
    let segments = writer.finish().unwrap();
    drop(tree);
    store.segments.extend(segments.segments);
    let child = node_at(
        content_root(&store, again.head),
        &path("/content/parent/child0"),
    )
    .unwrap()
    .unwrap();
    let copy = node_spec(&child, 0)
        .unwrap()
        .properties
        .into_iter()
        .find(|(name, _)| name == "copy")
        .unwrap()
        .1;
    assert_eq!(copy, data);
}

#[test]
fn operations_the_content_refuses_name_the_operation_and_the_problem() {
    let (store, head) = store();
    let parent = record_at(&store, head, "/content/parent");
    let cases: Vec<(Vec<String>, usize, EditProblem)> = vec![
        (
            vec![r#"{"op":"set","path":"/content/absent","property":"a","value":{"type":"String","value":"x"}}"#.to_owned()],
            0,
            EditProblem::NodeNotFound { path: "/content/absent".to_owned() },
        ),
        (
            vec![
                r#"{"op":"test","path":"/content","exists":true}"#.to_owned(),
                r#"{"op":"add-node","path":"/content/parent","primaryType":"nt:unstructured"}"#.to_owned(),
            ],
            1,
            EditProblem::NodeExists { path: "/content/parent".to_owned() },
        ),
        (
            vec![r#"{"op":"add-node","path":"/absent/child","primaryType":"nt:unstructured"}"#.to_owned()],
            0,
            EditProblem::NodeNotFound { path: "/absent".to_owned() },
        ),
        (
            vec![r#"{"op":"remove-property","path":"/content/parent","property":"absent"}"#.to_owned()],
            0,
            EditProblem::PropertyNotFound { path: "/content/parent".to_owned(), name: "absent".to_owned() },
        ),
        (
            vec![
                r#"{"op":"remove-node","path":"/content/parent/child1"}"#.to_owned(),
                r#"{"op":"remove-node","path":"/content/parent/child1"}"#.to_owned(),
            ],
            1,
            EditProblem::NodeNotFound { path: "/content/parent/child1".to_owned() },
        ),
        (
            vec![r#"{"op":"remove-node","path":"/"}"#.to_owned()],
            0,
            EditProblem::RootNotEditable,
        ),
        (
            vec![r#"{"op":"test","path":"/content/parent","property":"title","equals":{"type":"String","value":"other"}}"#.to_owned()],
            0,
            EditProblem::PreconditionFailed {
                path: "/content/parent".to_owned(),
                details: r#"property title is {"type":"String","value":"parent"}"#.to_owned(),
            },
        ),
        (
            vec![format!(r#"{{"op":"test","head":"{parent}"}}"#)],
            0,
            EditProblem::PreconditionFailed {
                path: "/".to_owned(),
                details: format!("head is {head}, not {parent}"),
            },
        ),
        (
            vec![format!(
                r#"{{"op":"set","path":"/content","property":"data","value":{{"type":"Binary","value":{{"record":"{parent}","length":3}}}}}}"#
            )],
            0,
            EditProblem::BinaryRecordMismatch {
                record: parent,
                found: String::new(),
            },
        ),
    ];
    for (lines, expected_operation, expected) in cases {
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let (operation, problem) = refusal(&store, head, &lines);
        assert_eq!(operation, Some(expected_operation), "{lines:?}");
        match (&problem, &expected) {
            (
                EditProblem::BinaryRecordMismatch { record, .. },
                EditProblem::BinaryRecordMismatch {
                    record: expected, ..
                },
            ) => assert_eq!(record, expected),
            _ => assert_eq!(problem, expected, "{lines:?}"),
        }
    }
    let matching_head = format!(r#"{{"op":"test","head":"{head}"}}"#);
    assert!(EditTree::resolve(&store, head, &operations(&[&matching_head])).is_ok());
}

#[test]
fn reads_through_the_overlay_see_pending_changes() {
    let (store, head) = store();
    let mut tree = EditTree::new(&store, head).unwrap();
    let set = parse_operation(
        r#"{"op":"set","path":"/content/parent/child0","property":"jcr:title","value":{"type":"String","value":"pending"}}"#,
    )
    .unwrap();
    assert_eq!(
        tree.property(&path("/content/parent/child0"), "jcr:title")
            .unwrap(),
        Some(string("title 0"))
    );
    tree.apply(0, &set).unwrap();
    assert_eq!(
        tree.property(&path("/content/parent/child0"), "jcr:title")
            .unwrap(),
        Some(string("pending"))
    );
    assert_eq!(
        tree.property(&path("/content/parent"), "jcr:primaryType")
            .unwrap(),
        Some(TypedProperty::single(TypedValue::Name(
            "nt:unstructured".to_owned()
        )))
    );
    assert!(tree.exists(&path("/content/parent/child39")).unwrap());
    assert!(!tree.exists(&path("/content/parent/child40")).unwrap());
    assert!(!tree.is_unchanged());
}

#[test]
fn a_file_binary_is_streamed_and_reported() {
    let directory = std::env::temp_dir().join(format!(
        "froe-content-edit-binary-{}",
        crate::writer::identifier_generator::random_u32()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let file = directory.join("data.bin");
    let bytes: Vec<u8> = (0..40_000u32).map(|index| (index % 7) as u8).collect();
    std::fs::write(&file, &bytes).unwrap();
    let set = Operation::Set {
        path: path("/content/parent"),
        name: "data".to_owned(),
        property: TypedProperty::single(TypedValue::Binary(BinarySource::File(file.clone()))),
    };
    let (store, head) = store();
    let tree = EditTree::resolve(&store, head, std::slice::from_ref(&set)).unwrap();
    let mut written_into = writer();
    let written = tree.write(&mut written_into).unwrap().unwrap();
    assert_eq!(
        written.binaries,
        [super::WrittenBinary {
            path: path("/content/parent"),
            property: "data".to_owned(),
            length: bytes.len() as u64,
            crc32: crate::checksum::crc32(&bytes),
            blob_identifier: None,
        }]
    );

    // A store whose binaries live in a blob store refuses new content.
    let mut tree = EditTree::new(&store, head).unwrap();
    tree.refuse_new_binaries();
    let Err(EditError::Refused { problem, .. }) = tree.apply(0, &set) else {
        panic!("a new binary was accepted");
    };
    assert!(matches!(
        problem,
        EditProblem::Refused {
            rule: "R-external-blob-store",
            ..
        }
    ));

    // A missing file is refused when the operation resolves.
    std::fs::remove_dir_all(&directory).unwrap();
    let Err(EditError::Refused { problem, .. }) = EditTree::resolve(&store, head, &[set]) else {
        panic!("a missing file was accepted");
    };
    assert!(matches!(
        problem,
        EditProblem::Refused {
            rule: "binary-file",
            ..
        }
    ));
}
