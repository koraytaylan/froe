//! Resource bounds of unchanged-backup verification on shared property records.

use super::properties::VerifiedValues;
use super::*;
use crate::content::node::MAX_PROPERTY_MATERIALIZED_BYTES;
use crate::content::property::{PropertyType, PropertyValue};
use crate::content::provider::tests::CountingSegmentProvider;
use crate::progress::DiscardedProgress;
use crate::writer::backup::test_support::TestDirectory;
use crate::writer::backup::{BackupOutcome, CopySource, SourceHeadPolicy};
use crate::writer::{
    ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite, WritableRepository, compaction,
};

fn populate_properties(
    directory: &TestDirectory,
    build: impl FnOnce(
        &mut crate::writer::RecordWriter<crate::writer::StoreSink<'_>>,
    ) -> Vec<PropertyToWrite>,
) {
    let store = WritableRepository::open(&directory.path).unwrap();
    let root = store
        .head_node()
        .child_node("root")
        .unwrap()
        .unwrap()
        .record_identifier();
    let mut writer = store.record_writer(store.writing_generation().unwrap());
    let properties = build(&mut writer);
    let children = ChildNodesToWrite::One {
        name: "root".into(),
        node: root,
    };
    let head = writer
        .write_node(None, &[], &children, &properties)
        .unwrap();
    writer.finish().unwrap();
    store.replace_head(head);
    store.close().unwrap();
}

#[test]
fn mixed_scalar_and_array_slots_read_each_shared_binary_payload_once_per_store() {
    let source = TestDirectory::new("mixed-shared-source");
    let target = TestDirectory::new("mixed-shared-target");
    let bulk_bytes = 256 * 1024;
    populate_properties(&source, |writer| {
        let large = writer.write_binary_content(&vec![1; bulk_bytes]).unwrap();
        let small = writer.write_binary_content(b"small").unwrap();
        let mut properties: Vec<_> = (0..256)
            .map(|index| PropertyToWrite {
                name: format!("value-{index}"),
                property_type: PropertyType::Binary,
                values: PropertyValuesToWrite::Single(large),
            })
            .collect();
        properties.push(PropertyToWrite {
            name: "array".into(),
            property_type: PropertyType::Binary,
            values: PropertyValuesToWrite::Multiple([large, small].repeat(257)),
        });
        properties
    });
    compaction::copy_repository(&source.path, &target.path);
    let source = Repository::open(&source.path).unwrap();
    let target = Repository::open(&target.path).unwrap();
    let original = CountingSegmentProvider::new(&source);
    let copied = CountingSegmentProvider::new(&target);
    let left = NodeState::new(&original, source.head_record_identifier());
    let right = NodeState::new(&copied, target.head_record_identifier());
    assert!(
        equal_node(
            left,
            right,
            &left.template().unwrap(),
            &right.template().unwrap(),
            &mut VerifiedValues::new()
        )
        .unwrap()
    );
    for (repository, provider) in [(&source, &original), (&target, &copied)] {
        let reads: usize = repository.archives()[0]
            .index()
            .unwrap()
            .entries()
            .iter()
            .filter(|entry| entry.segment_identifier.is_bulk_segment())
            .map(|entry| provider.segment_reads_for(entry.segment_identifier))
            .sum();
        assert_eq!(reads, bulk_bytes / 4096);
    }
}

#[test]
fn unchanged_backup_charges_every_array_occurrence_at_the_byte_limit() {
    for extra in [0, 1] {
        let source = TestDirectory::new("array-budget-source");
        let target = TestDirectory::new("array-budget-target");
        populate_properties(&source, |writer| {
            let count = 1024;
            let payload_length =
                MAX_PROPERTY_MATERIALIZED_BYTES / count - size_of::<PropertyValue>();
            let payload = "s".repeat(payload_length);
            let repeated = writer.write_string(&payload).unwrap();
            let mut elements = vec![repeated; count];
            if extra != 0 {
                elements[count - 1] = writer.write_string(&(payload + "x")).unwrap();
            }
            vec![PropertyToWrite {
                name: "array".into(),
                property_type: PropertyType::String,
                values: PropertyValuesToWrite::Multiple(elements),
            }]
        });
        compaction::copy_repository(&source.path, &target.path);
        let outcome = CopySource::open_with_progress(&source.path, &mut DiscardedProgress)
            .unwrap()
            .backup_to_with_outcome(
                &target.path,
                SourceHeadPolicy::RequireNewest,
                &mut DiscardedProgress,
            );
        if extra == 0 {
            assert_eq!(outcome.unwrap(), BackupOutcome::Unchanged);
        } else {
            assert!(
                matches!(outcome, Err(Error::InvalidFormat { details }) if details.contains("exceeds maximum materialized size"))
            );
        }
    }
}

#[test]
fn shared_long_records_are_compared_again_when_read_as_strings() {
    let source = TestDirectory::new("array-type-source");
    let target = TestDirectory::new("array-type-target");
    populate_properties(&source, |writer| {
        let record = writer.write_string("+04249817").unwrap();
        vec![
            PropertyToWrite {
                name: "a".into(),
                property_type: PropertyType::Long,
                values: PropertyValuesToWrite::Multiple(vec![record; 2]),
            },
            PropertyToWrite {
                name: "b".into(),
                property_type: PropertyType::String,
                values: PropertyValuesToWrite::Single(record),
            },
        ]
    });
    compaction::copy_repository(&source.path, &target.path);
    let archive = target.path.join("data00000a.tar");
    let mut bytes = std::fs::read(&archive).unwrap();
    let offset = bytes
        .windows(9)
        .position(|field| field == b"+04249817")
        .unwrap();
    bytes[offset] = b'0';
    std::fs::write(archive, bytes).unwrap();
    let outcome = CopySource::open_with_progress(&source.path, &mut DiscardedProgress)
        .unwrap()
        .backup_to_with_outcome(
            &target.path,
            SourceHeadPolicy::RequireNewest,
            &mut DiscardedProgress,
        )
        .unwrap();
    assert_eq!(outcome, BackupOutcome::Copied);
}
