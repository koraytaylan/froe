use super::{NodeState, PropertyValues};
use crate::content::property::{PropertyType, PropertyValue};
use crate::content::provider::tests::{CountingSegmentProvider, MemorySegmentProvider};
use crate::content::template::tests::{TemplateArity, template_record};
use crate::content::value::BinaryValue;
use crate::hashing::map_entry_hash;
use crate::segment::parsed_segment::tests::{data_segment_identifier, synthetic_data_segment};
use crate::segment::record::RecordIdentifier;

/// The value records of a property are the records its values are
/// read from: an external binary's names its blob, in value order.
#[test]
fn property_value_records_name_each_value() {
    use crate::content::property::read_property_value;
    use crate::writer::content_edit::fixture::{self, Node};
    let mut writer = fixture::writer();
    let record = fixture::write(
        &mut writer,
        &Node::default()
            .string("s", "x")
            .external("one", &["b1#10"], false)
            .external("two", &["b2#20", "b3#30"], true)
            .external("none", &[], true),
    );
    let segments = writer.finish().expect("segments");
    let node = NodeState::new(&segments, record);
    let blobs = |name: &str| -> Vec<String> {
        node.property_value_records(name)
            .expect("readable")
            .expect("stored")
            .into_iter()
            .map(|value| {
                match read_property_value(&segments, value, PropertyType::Binary).expect("a value")
                {
                    PropertyValue::Binary(BinaryValue::External { blob_identifier }) => {
                        blob_identifier
                    }
                    other => panic!("{other:?}"),
                }
            })
            .collect()
    };
    assert_eq!(blobs("one"), ["b1#10"]);
    assert_eq!(blobs("two"), ["b2#20", "b3#30"]);
    assert_eq!(blobs("none"), Vec::<String>::new());
    assert_eq!(
        node.property_value_records("s")
            .expect("readable")
            .map(|records| records.len()),
        Some(1)
    );
    assert_eq!(
        node.property_value_records("missing").expect("readable"),
        None
    );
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

/// A node record: stable identifier (self by default), template, and
/// further slots.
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

/// Builds a provider holding one segment with a two-property node:
/// title (a string) and tags (a multi-valued string pair).
fn provider_with_property_node() -> (MemorySegmentProvider, RecordIdentifier) {
    let segment = data_segment_identifier(1);
    // Property name strings.
    let mut records: Vec<(u32, u8, Vec<u8>)> = vec![
        (1, 4, small_string_record("title")),
        (2, 4, small_string_record("tags")),
        (3, 4, small_string_record("nt:unstructured")),
        // Values.
        (4, 4, small_string_record("Hello")),
        (5, 4, small_string_record("a")),
        (6, 4, small_string_record("b")),
    ];
    // Record 10: bucket of property names [1, 2].
    let mut name_bucket = Vec::new();
    name_bucket.extend_from_slice(&identifier_bytes(1));
    name_bucket.extend_from_slice(&identifier_bytes(2));
    records.push((10, 2, name_bucket));
    // Record 11: bucket of the two tag values [5, 6].
    let mut tags_bucket = Vec::new();
    tags_bucket.extend_from_slice(&identifier_bytes(5));
    tags_bucket.extend_from_slice(&identifier_bytes(6));
    records.push((11, 2, tags_bucket));
    // Record 12: counted list for tags: size 2, body = record 11.
    let mut counted = 2u32.to_be_bytes().to_vec();
    counted.extend_from_slice(&identifier_bytes(11));
    records.push((12, 3, counted));
    // Record 13: bucket of property values [4 (title), 12 (tags)].
    let mut value_bucket = Vec::new();
    value_bucket.extend_from_slice(&identifier_bytes(4));
    value_bucket.extend_from_slice(&identifier_bytes(12));
    records.push((13, 2, value_bucket));
    // Record 20: template, zero children, properties [STRING, -STRING].
    records.push((
        20,
        6,
        template_record(Some(3), &[], &TemplateArity::Zero, Some(10), &[1, -1]),
    ));
    // Record 30: the node.
    records.push((30, 7, node_record(30, 20, &[13])));

    let mut provider = MemorySegmentProvider::default();
    provider.insert(segment, synthetic_data_segment(&[], &records));
    (provider, RecordIdentifier::new(segment, 30))
}

#[test]
fn reads_properties_with_synthesized_type_properties() {
    let (provider, node_identifier) = provider_with_property_node();
    let node = NodeState::new(&provider, node_identifier);

    let properties = node.properties().expect("properties");
    let names: Vec<&str> = properties
        .iter()
        .map(|property| property.name.as_str())
        .collect();
    assert_eq!(names, ["jcr:primaryType", "title", "tags"]);

    let primary_type = node
        .property("jcr:primaryType")
        .expect("read")
        .expect("present");
    assert_eq!(
        primary_type.values,
        PropertyValues::Single(PropertyValue::Name("nt:unstructured".to_owned()))
    );

    let title = node.property("title").expect("read").expect("present");
    assert_eq!(title.property_type, PropertyType::String);
    assert_eq!(
        title.values,
        PropertyValues::Single(PropertyValue::String("Hello".to_owned()))
    );

    let tags = node.property("tags").expect("read").expect("present");
    assert_eq!(
        tags.values,
        PropertyValues::Multiple(vec![
            PropertyValue::String("a".to_owned()),
            PropertyValue::String("b".to_owned()),
        ])
    );

    assert_eq!(node.property("missing").expect("read"), None);
    assert_eq!(node.property("jcr:mixinTypes").expect("read"), None);
    assert_eq!(node.child_node_count().expect("count"), 0);
    assert!(node.child_node_entries().expect("children").is_empty());
}

#[test]
fn resolves_single_child_nodes() {
    let segment = data_segment_identifier(1);
    let mut records: Vec<(u32, u8, Vec<u8>)> = vec![
        (1, 4, small_string_record("jcr:content")),
        // Child template (zero children, no properties, no type).
        (
            20,
            6,
            template_record(None, &[], &TemplateArity::Zero, None, &[]),
        ),
        // Parent template: single child named jcr:content.
        (
            21,
            6,
            template_record(None, &[], &TemplateArity::One(1), None, &[]),
        ),
    ];
    // Record 30: child node; record 31: parent node.
    records.push((30, 7, node_record(30, 20, &[])));
    records.push((31, 7, node_record(31, 21, &[30])));
    let mut provider = MemorySegmentProvider::default();
    provider.insert(segment, synthetic_data_segment(&[], &records));

    let parent = NodeState::new(&provider, RecordIdentifier::new(segment, 31));
    assert_eq!(parent.child_node_count().expect("count"), 1);
    let child = parent
        .child_node("jcr:content")
        .expect("read")
        .expect("present");
    assert_eq!(
        child.record_identifier(),
        RecordIdentifier::new(segment, 30)
    );
    assert!(parent.child_node("other").expect("read").is_none());

    let entries = parent.child_node_entries().expect("entries");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].0, "jcr:content");
}

#[test]
fn stable_identifier_of_uncompacted_node_is_its_own_identifier() {
    let (provider, node_identifier) = provider_with_property_node();
    let node = NodeState::new(&provider, node_identifier);
    let stable = node.stable_identifier().expect("stable identifier");
    assert_eq!(
        stable,
        format!(
            "{}:{}",
            node_identifier.segment, node_identifier.record_number
        )
    );
}

#[test]
fn reads_binary_properties() {
    let segment = data_segment_identifier(1);
    let content = vec![1u8, 2, 3];
    let mut binary_record = vec![content.len() as u8];
    binary_record.extend_from_slice(&content);
    let records: Vec<(u32, u8, Vec<u8>)> = vec![
        (1, 4, small_string_record("data")),
        (4, 4, binary_record),
        (
            20,
            6,
            template_record(None, &[], &TemplateArity::Zero, Some(1), &[2]),
        ),
        (30, 7, node_record(30, 20, &[4])),
    ];
    let mut provider = MemorySegmentProvider::default();
    provider.insert(segment, synthetic_data_segment(&[], &records));

    let node = NodeState::new(&provider, RecordIdentifier::new(segment, 30));
    let data = node.property("data").expect("read").expect("present");
    assert_eq!(data.property_type, PropertyType::Binary);
    assert_eq!(
        data.values,
        PropertyValues::Single(PropertyValue::Binary(BinaryValue::Inline {
            length: 3,
            record_identifier: RecordIdentifier::new(segment, 4),
        }))
    );
}

fn foreign_identifier_bytes(segment_reference: u16, record_number: u32) -> [u8; 6] {
    let mut bytes = [0u8; 6];
    bytes[0..2].copy_from_slice(&segment_reference.to_be_bytes());
    bytes[2..6].copy_from_slice(&record_number.to_be_bytes());
    bytes
}

#[test]
fn a_property_value_list_already_walked_while_enumerating_is_not_walked_again() {
    let node_segment = data_segment_identifier(1);
    let list_segment = data_segment_identifier(2);
    let names = ["one", "two", "three", "four"];
    let mut records: Vec<(u32, u8, Vec<u8>)> = names
        .iter()
        .enumerate()
        .map(|(index, name)| (1 + index as u32, 4, small_string_record(name)))
        .collect();
    for (index, name) in names.iter().enumerate() {
        records.push((10 + index as u32, 4, small_string_record(name)));
    }
    let mut name_bucket = Vec::new();
    for record_number in 1..=4u32 {
        name_bucket.extend_from_slice(&identifier_bytes(record_number));
    }
    records.push((20, 2, name_bucket));
    records.push((
        21,
        6,
        template_record(None, &[], &TemplateArity::Zero, Some(20), &[1, 1, 1, 1]),
    ));
    let mut node = Vec::new();
    node.extend_from_slice(&identifier_bytes(30));
    node.extend_from_slice(&identifier_bytes(21));
    node.extend_from_slice(&foreign_identifier_bytes(1, 1));
    records.push((30, 7, node));

    let mut value_bucket = Vec::new();
    for record_number in 10..=13u32 {
        value_bucket.extend_from_slice(&foreign_identifier_bytes(1, record_number));
    }

    let mut inner = MemorySegmentProvider::default();
    inner.insert(
        node_segment,
        synthetic_data_segment(&[list_segment], &records),
    );
    inner.insert(
        list_segment,
        synthetic_data_segment(&[node_segment], &[(1, 2, value_bucket)]),
    );
    let provider = CountingSegmentProvider::new(&inner);
    let node = NodeState::new(&provider, RecordIdentifier::new(node_segment, 30));

    let properties = node.properties().expect("properties");
    assert_eq!(properties.len(), 4);
    assert_eq!(
        provider.segment_reads_for(list_segment),
        1,
        "enumerating four stored properties must walk the value-list \
         bucket once, not once per slot"
    );
}

#[test]
fn a_child_map_record_already_read_to_leave_the_diff_chain_is_not_read_again() {
    let node_segment = data_segment_identifier(3);
    let map_segment = data_segment_identifier(4);
    let mut child_name = vec![5u8];
    child_name.extend_from_slice(b"child");
    let mut child = Vec::new();
    child.extend_from_slice(&identifier_bytes(31));
    child.extend_from_slice(&identifier_bytes(22));
    let mut root = Vec::new();
    root.extend_from_slice(&identifier_bytes(30));
    root.extend_from_slice(&identifier_bytes(21));
    root.extend_from_slice(&foreign_identifier_bytes(1, 10));

    let mut leaf = 1u32.to_be_bytes().to_vec();
    leaf.extend_from_slice(&map_entry_hash("child").to_be_bytes());
    leaf.extend_from_slice(&foreign_identifier_bytes(1, 1));
    leaf.extend_from_slice(&foreign_identifier_bytes(1, 31));

    let mut inner = MemorySegmentProvider::default();
    inner.insert(
        node_segment,
        synthetic_data_segment(
            &[map_segment],
            &[
                (1, 4, child_name),
                (21, 6, (1u32 << 28).to_be_bytes().to_vec()),
                (
                    22,
                    6,
                    template_record(None, &[], &TemplateArity::Zero, None, &[]),
                ),
                (30, 7, root),
                (31, 7, child),
            ],
        ),
    );
    inner.insert(
        map_segment,
        synthetic_data_segment(&[node_segment], &[(10, 0, leaf)]),
    );
    let provider = CountingSegmentProvider::new(&inner);
    let node = NodeState::new(&provider, RecordIdentifier::new(node_segment, 30));

    let entries = node.child_node_entries().expect("children");
    assert_eq!(entries.len(), 1);
    assert_eq!(
        provider.segment_reads_for(map_segment),
        1,
        "enumerating a leaf child map must not re-read the record already \
         opened to leave the diff chain"
    );
}

#[test]
fn corrupt_maximum_size_counted_list_property_fails_without_huge_preallocation() {
    let segment = data_segment_identifier(5);
    let mut counted = (crate::content::list::MAXIMUM_LIST_SIZE as u32)
        .to_be_bytes()
        .to_vec();
    counted.extend_from_slice(&identifier_bytes(11));

    let records: Vec<(u32, u8, Vec<u8>)> = vec![
        (1, 4, small_string_record("tags")),
        // Truncated bucket body for a list declaring MAXIMUM_LIST_SIZE entries.
        (11, 2, vec![0x01]),
        (12, 3, counted),
        (
            20,
            6,
            template_record(None, &[], &TemplateArity::Zero, Some(1), &[-1]),
        ),
        (30, 7, node_record(30, 20, &[12])),
    ];
    let mut provider = MemorySegmentProvider::default();
    provider.insert(segment, synthetic_data_segment(&[], &records));

    let node = NodeState::new(&provider, RecordIdentifier::new(segment, 30));
    let err = node.property("tags").unwrap_err();
    assert!(
        matches!(err, crate::error::Error::InvalidFormat { .. }),
        "expected InvalidFormat, got {err:?}"
    );
}

#[test]
fn multi_valued_property_materialization_enforces_cumulative_byte_budget() {
    use crate::content::value::{BLOCK_SIZE, MEDIUM_VALUE_LIMIT};
    let segment = data_segment_identifier(6);
    let half_len = 32 * 1024 * 1024u64 - size_of::<PropertyValue>() as u64;
    let top_entries = half_len.div_ceil(BLOCK_SIZE).div_ceil(255) as usize;
    let repeated_ids = |record_number: u32, count: usize| -> Vec<u8> {
        let id = identifier_bytes(record_number);
        let mut bytes = Vec::with_capacity(count * id.len());
        for _ in 0..count {
            bytes.extend_from_slice(&id);
        }
        bytes
    };
    let mut long_string_record = ((half_len - MEDIUM_VALUE_LIMIT) | (0x3 << 62))
        .to_be_bytes()
        .to_vec();
    long_string_record.extend_from_slice(&identifier_bytes(11));
    let mut two_elements = identifier_bytes(12).to_vec();
    two_elements.extend_from_slice(&identifier_bytes(12));
    let mut counted_ok = 2u32.to_be_bytes().to_vec();
    counted_ok.extend_from_slice(&identifier_bytes(13));
    let mut three_elements = two_elements.clone();
    three_elements.extend_from_slice(&identifier_bytes(2));
    let mut counted_over = 3u32.to_be_bytes().to_vec();
    counted_over.extend_from_slice(&identifier_bytes(15));
    let records = vec![
        (1, 4, small_string_record("tags")),
        (2, 4, small_string_record("x")),
        (3, 5, vec![b'a'; BLOCK_SIZE as usize]),
        (10, 2, repeated_ids(3, 255)),
        (11, 2, repeated_ids(10, top_entries)),
        (12, 4, long_string_record),
        (13, 2, two_elements),
        (14, 3, counted_ok),
        (15, 2, three_elements),
        (16, 3, counted_over),
        (
            20,
            6,
            template_record(None, &[], &TemplateArity::Zero, Some(1), &[-1]),
        ),
        (30, 7, node_record(30, 20, &[14])),
        (31, 7, node_record(31, 20, &[16])),
    ];
    let mut provider = MemorySegmentProvider::default();
    provider.insert(segment, synthetic_data_segment(&[], &records));

    let ok_node = NodeState::new(&provider, RecordIdentifier::new(segment, 30));
    assert!(ok_node.property("tags").is_ok());
    let over_node = NodeState::new(&provider, RecordIdentifier::new(segment, 31));
    assert!(matches!(
        over_node.property("tags"),
        Err(crate::error::Error::InvalidFormat { .. })
    ));
    over_node
        .verify_properties_shallow(false)
        .expect("shallow verification does not hit materialization cap");
}

#[test]
fn maximum_list_size_empty_string_and_boolean_multi_valued_properties_are_rejected_upfront() {
    let node_segment = data_segment_identifier(7);
    let body_segment = data_segment_identifier(8);
    let mut counted = (crate::content::list::MAXIMUM_LIST_SIZE as u32)
        .to_be_bytes()
        .to_vec();
    counted.extend_from_slice(&foreign_identifier_bytes(1, 10));

    let mut name_bucket = Vec::new();
    name_bucket.extend_from_slice(&identifier_bytes(1));
    name_bucket.extend_from_slice(&identifier_bytes(2));
    let mut value_bucket = Vec::new();
    value_bucket.extend_from_slice(&identifier_bytes(12));
    value_bucket.extend_from_slice(&identifier_bytes(12));

    let records = vec![
        (1, 4, small_string_record("strings")),
        (2, 4, small_string_record("flags")),
        (12, 3, counted),
        (13, 2, name_bucket),
        (14, 2, value_bucket),
        (
            20,
            6,
            template_record(None, &[], &TemplateArity::Zero, Some(13), &[-1, -6]),
        ),
        (30, 7, node_record(30, 20, &[14])),
    ];
    let mut inner = MemorySegmentProvider::default();
    inner.insert(
        node_segment,
        synthetic_data_segment(&[body_segment], &records),
    );
    // Body segment is never read because slot-budget check rejects upfront.
    inner.insert(
        body_segment,
        synthetic_data_segment(&[], &[(10, 2, vec![0x01])]),
    );
    let provider = CountingSegmentProvider::new(&inner);
    let node = NodeState::new(&provider, RecordIdentifier::new(node_segment, 30));

    let strings_err = node.property("strings").unwrap_err();
    assert!(matches!(
        strings_err,
        crate::error::Error::InvalidFormat { .. }
    ));
    let flags_err = node.property("flags").unwrap_err();
    assert!(matches!(
        flags_err,
        crate::error::Error::InvalidFormat { .. }
    ));
    assert_eq!(
        provider.segment_reads_for(body_segment),
        0,
        "slot budget must reject MAXIMUM_LIST_SIZE before walking the element list"
    );
}

#[test]
fn verify_properties_shallow_accepts_over_64mib_string_and_rejects_corrupt_long() {
    use crate::content::value::{BLOCK_SIZE, MEDIUM_VALUE_LIMIT};
    let segment = data_segment_identifier(9);
    let huge_len = 64 * 1024 * 1024u64 + BLOCK_SIZE; // > MAX_STRING_MATERIALIZED_BYTES
    let top_entries = huge_len.div_ceil(BLOCK_SIZE).div_ceil(255) as usize;
    let repeated_ids = |record_number: u32, count: usize| -> Vec<u8> {
        let id = identifier_bytes(record_number);
        let mut bytes = Vec::with_capacity(count * id.len());
        for _ in 0..count {
            bytes.extend_from_slice(&id);
        }
        bytes
    };
    let mut huge_string_record = ((huge_len - MEDIUM_VALUE_LIMIT) | (0x3 << 62))
        .to_be_bytes()
        .to_vec();
    huge_string_record.extend_from_slice(&identifier_bytes(11));

    let mut name_bucket = Vec::new();
    name_bucket.extend_from_slice(&identifier_bytes(1));
    name_bucket.extend_from_slice(&identifier_bytes(2));
    let mut bad_value_bucket = Vec::new();
    bad_value_bucket.extend_from_slice(&identifier_bytes(12));
    bad_value_bucket.extend_from_slice(&identifier_bytes(4));

    let records = vec![
        (1, 4, small_string_record("huge")),
        (2, 4, small_string_record("bad_long")),
        (3, 5, vec![b'a'; BLOCK_SIZE as usize]),
        (4, 4, small_string_record("not-a-number")),
        (5, 4, small_string_record("nt:unstructured")),
        (6, 4, small_string_record("mix:referenceable")),
        (10, 2, repeated_ids(3, 255)),
        (11, 2, repeated_ids(10, top_entries)),
        (12, 4, huge_string_record),
        (13, 2, name_bucket),
        (14, 2, bad_value_bucket),
        // Template with only huge string (plus synthetic primaryType and mixinTypes).
        (
            20,
            6,
            template_record(Some(5), &[6], &TemplateArity::Zero, Some(1), &[1]),
        ),
        // Template with huge string and a Long property.
        (
            21,
            6,
            template_record(Some(5), &[], &TemplateArity::Zero, Some(13), &[1, 3]),
        ),
        (30, 7, node_record(30, 20, &[12])),
        (31, 7, node_record(31, 21, &[14])),
    ];
    let mut provider = MemorySegmentProvider::default();
    provider.insert(segment, synthetic_data_segment(&[], &records));

    let huge_node = NodeState::new(&provider, RecordIdentifier::new(segment, 30));
    assert!(matches!(
        huge_node.property("huge"),
        Err(crate::error::Error::InvalidFormat { .. })
    ));
    huge_node
        .verify_properties_shallow(false)
        .expect("shallow verification accepts valid >64 MiB string");

    let filtered = huge_node
        .properties_matching(|name, ty| {
            ty == PropertyType::Binary || name == "jcr:primaryType" || name == "jcr:mixinTypes"
        })
        .expect("properties_matching skips unrequested >64 MiB string");
    let names: Vec<&str> = filtered.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["jcr:primaryType", "jcr:mixinTypes"]);

    let corrupt_long_node = NodeState::new(&provider, RecordIdentifier::new(segment, 31));
    assert!(matches!(
        corrupt_long_node.verify_properties_shallow(false),
        Err(crate::error::Error::InvalidFormat { .. })
    ));
}
