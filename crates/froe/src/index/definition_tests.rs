use std::collections::BTreeSet;

use super::{IndexDefinition, IndexError, collect_mirror_matches, planner_definition_entries};
use crate::content::node::NodeState;
use crate::content::property::PropertyType;
use crate::content::provider::tests::MemorySegmentProvider;
use crate::content::template::tests::{TemplateArity, template_record};
use crate::hashing::map_entry_hash;
use crate::segment::parsed_segment::tests::{data_segment_identifier, synthetic_data_segment};
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::fixture::{self, Node};

fn with_root(root: &Node, check: impl FnOnce(&NodeState<'_>)) {
    let mut writer = fixture::writer();
    let record = fixture::write(&mut writer, root);
    let store = writer.finish().expect("segments");
    check(&NodeState::new(&store, record));
}

fn property_index(build: impl FnOnce(Node) -> Node) -> Node {
    build(Node::typed("oak:QueryIndexDefinition").string("type", "property"))
}

fn child<'p>(node: &NodeState<'p>, name: &str) -> NodeState<'p> {
    node.child_node(name).expect("readable").expect("present")
}

fn read(root: &NodeState<'_>, name: &str) -> IndexDefinition {
    let node = child(&child(root, "oak:index"), name);
    IndexDefinition::read(&node, &format!("/oak:index/{name}")).expect("a definition")
}

fn names<T>(entries: Vec<(String, T)>) -> Vec<String> {
    entries.into_iter().map(|(name, _)| name).collect()
}

fn small_string_record(text: &str) -> Vec<u8> {
    let mut bytes = vec![text.len() as u8];
    bytes.extend_from_slice(text.as_bytes());
    bytes
}

fn identifier_bytes(record_number: u32) -> [u8; 6] {
    let mut bytes = [0u8; 6];
    bytes[2..6].copy_from_slice(&record_number.to_be_bytes());
    bytes
}

fn node_record(
    own_record_number: u32,
    template_record_number: u32,
    extra_slots: &[u32],
) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&identifier_bytes(own_record_number));
    bytes.extend_from_slice(&identifier_bytes(template_record_number));
    for slot in extra_slots {
        bytes.extend_from_slice(&identifier_bytes(*slot));
    }
    bytes
}

fn leaf_map_record(entries: &[(&str, u32, u32)]) -> Vec<u8> {
    let mut bytes = (entries.len() as u32).to_be_bytes().to_vec();
    for (name, _, _) in entries {
        bytes.extend_from_slice(&map_entry_hash(name).to_be_bytes());
    }
    for (_, key_rec, val_rec) in entries {
        bytes.extend_from_slice(&identifier_bytes(*key_rec));
        bytes.extend_from_slice(&identifier_bytes(*val_rec));
    }
    bytes
}

#[test]
fn the_planner_enumerates_every_oak_index_child_in_stored_order() {
    let mut oak_index = Node::typed("nt:unstructured");
    for name in ["zeta", "alpha", "nodetype", "mid", "uuid", "b"] {
        oak_index = oak_index.child(name, property_index(|node| node));
    }
    oak_index = oak_index.child("notADefinition", Node::typed("nt:unstructured"));
    with_root(&Node::default().child("oak:index", oak_index), |root| {
        let listed = names(planner_definition_entries(root).expect("readable"));
        let stored = names(
            child(root, "oak:index")
                .child_node_entries()
                .expect("readable"),
        );
        assert_eq!(listed, stored);
        assert_eq!(listed.len(), 7);
        assert!(listed.iter().any(|name| name == "notADefinition"));
    });
    with_root(&Node::default(), |root| {
        let listed = planner_definition_entries(root).expect("readable");
        assert!(listed.is_empty());
    });
}

#[test]
fn the_planner_reads_keep_present_but_unreadable_apart_from_absent() {
    let types = ["nt:unstructured"];
    let unreadable = property_index(|node| {
        let node = node.string("propertyNames", "foo");
        node.multiple("declaringNodeTypes", PropertyType::String, &types)
    });
    let declared = property_index(|node| {
        let node = node.names("propertyNames", &["foo", "bar"]);
        node.names("declaringNodeTypes", &types)
    });
    let absent = property_index(|node| node.names("propertyNames", &["foo"]));
    let oak_index = Node::typed("nt:unstructured")
        .child("absent", absent)
        .child("unreadable", unreadable)
        .child("declared", declared);
    with_root(&Node::default().child("oak:index", oak_index), |root| {
        let absent = read(root, "absent").property.planner;
        assert_eq!(absent.property_names, ["foo"]);
        assert_eq!(absent.declaring_node_types, None);

        let unreadable = read(root, "unreadable").property;
        assert_eq!(unreadable.property_names, ["foo"], "the editor converts");
        assert_eq!(unreadable.planner.property_names, Vec::<String>::new());
        assert_eq!(unreadable.planner.declaring_node_types, Some(Vec::new()));

        let declared = read(root, "declared").property.planner;
        assert_eq!(declared.property_names, ["foo", "bar"]);
        let expected = vec!["nt:unstructured".to_owned()];
        assert_eq!(declared.declaring_node_types, Some(expected));
    });
}

#[test]
fn collect_mirror_matches_rejects_cycle_with_invalid_format() {
    let segment = data_segment_identifier(1);
    let records = vec![
        (1, 4, small_string_record("a")),
        (2, 4, small_string_record("b")),
        (
            20,
            6,
            template_record(None, &[], &TemplateArity::One(1), None, &[]),
        ),
        (
            21,
            6,
            template_record(None, &[], &TemplateArity::One(2), None, &[]),
        ),
        // Cycle: node 30 -> child "a" = node 31 -> child "b" = node 30.
        (30, 7, node_record(30, 20, &[31])),
        (31, 7, node_record(31, 21, &[30])),
    ];
    let mut provider = MemorySegmentProvider::default();
    provider.insert(segment, synthetic_data_segment(&[], &records));

    let root = NodeState::new(&provider, RecordIdentifier::new(segment, 30));
    let mut paths = Vec::new();
    let mut seen = BTreeSet::new();
    let err = collect_mirror_matches(&root, &mut paths, &mut seen)
        .expect_err("cyclic mirror subtree must be rejected");
    assert!(
        matches!(err, IndexError::Record(crate::Error::InvalidFormat { .. })),
        "expected InvalidFormat, got {err:?}"
    );
}

#[test]
fn collect_mirror_matches_allows_sibling_dag_sharing() {
    let segment = data_segment_identifier(2);
    let mut records = vec![
        (1, 4, small_string_record("match")),
        (2, 4, small_string_record("true")),
        (3, 4, small_string_record("left")),
        (4, 4, small_string_record("right")),
        // Leaf template with boolean property `match` (single property: name record 1 directly), no children.
        (
            20,
            6,
            template_record(None, &[], &TemplateArity::Zero, Some(1), &[6]),
        ),
        // Shared leaf node carrying match = true (single property: value record 2 directly).
        (30, 7, node_record(30, 20, &[2])),
        // Root template with Many children, no properties.
        (
            21,
            6,
            template_record(None, &[], &TemplateArity::Many, None, &[]),
        ),
    ];
    // Child map where both "left" and "right" point to shared leaf record 30.
    let mut map_entries = [("left", 3, 30), ("right", 4, 30)];
    map_entries.sort_by_key(|(name, _, _)| map_entry_hash(name));
    records.push((12, 1, leaf_map_record(&map_entries)));
    records.push((31, 7, node_record(31, 21, &[12])));
    records.sort_by_key(|(record_number, _, _)| *record_number);

    let mut provider = MemorySegmentProvider::default();
    provider.insert(segment, synthetic_data_segment(&[], &records));

    let root = NodeState::new(&provider, RecordIdentifier::new(segment, 31));
    let mut paths = Vec::new();
    let mut seen = BTreeSet::new();
    collect_mirror_matches(&root, &mut paths, &mut seen).expect("sibling DAG must succeed");
    paths.sort();
    assert_eq!(paths, ["/left", "/right"]);
}
