//! Binary inputs to Authorizable.setProperty use the session's blob store.

use super::{SLINGSHOT, bootstrap, initial, refusal};
use crate::content::property::PropertyType;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::fixture::stage_with_binaries;
use crate::writer::content_edit::model::{
    BinarySource, Operation, TypedProperty, TypedValue, UserAction,
};
use crate::writer::content_edit::operation_tests::Scratch;
use crate::writer::content_edit::pipeline::{NewBinaries, StagedSegments};
use crate::writer::content_edit::problem::{EditError, EditProblem};
use crate::writer::content_edit::tree::{DataStore, DataStoreOptions, external_content};

fn set(relative_path: &str, property: TypedProperty) -> Operation {
    Operation::UserManagement {
        id: SLINGSHOT.to_owned(),
        action: UserAction::SetProperty {
            relative_path: relative_path.to_owned(),
            property,
        },
    }
}

#[test]
fn authorizable_binary_sources_are_checked_before_the_property_is_written() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let run = |source, policy| {
        let property = TypedProperty::single(TypedValue::Binary(source));
        stage_with_binaries(&staged, head, &[set("profile/photo", property)], policy)
    };
    let scratch = Scratch::new("authorizable-sources");
    assert_eq!(
        refusal(run(
            BinarySource::Inline(vec![7; 18_000]),
            NewBinaries::Refused
        ))
        .0,
        "R-external-blob-store"
    );
    assert_eq!(
        refusal(run(
            BinarySource::File(scratch.0.clone()),
            NewBinaries::Segments
        ))
        .0,
        "binary-file"
    );
    let missing = RecordIdentifier::new(head.segment, u32::MAX);
    assert!(matches!(
        run(BinarySource::Preserved { record: missing, length: 1 }, NewBinaries::Segments),
        Err(EditError::Refused {
            operation: Some(0),
            problem: EditProblem::BinaryRecordMismatch { record, .. }
        }) if record == missing
    ));
}

#[test]
fn repeating_an_authorizable_binary_preserves_the_segment_record() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let photo = TypedProperty::single(TypedValue::Binary(BinarySource::Inline(vec![7; 18_000])));
    let operations = [set("photo", photo)];
    let first = stage_with_binaries(&staged, head, &operations, NewBinaries::Segments).unwrap();
    let repeated = stage_with_binaries(
        &staged,
        first.head_after.unwrap(),
        &operations,
        NewBinaries::Segments,
    )
    .unwrap();
    assert!(repeated.head_after.is_none());
    assert_eq!(repeated.binaries.len(), 0);
}

#[test]
fn authorizable_binary_creations_reach_the_tracker_in_order_even_after_removal() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let scratch = Scratch::new("authorizable-records");
    let store = DataStore::open(&DataStoreOptions::new(&scratch.0), &[])
        .unwrap()
        .writing();
    let file = scratch.0.join("photo");
    let bytes = vec![7; 18_000];
    std::fs::write(&file, &bytes).unwrap();
    let other = vec![9; 18_000];
    let property = TypedProperty::multiple(
        PropertyType::Binary,
        vec![
            TypedValue::Binary(BinarySource::File(file)),
            TypedValue::Binary(BinarySource::Inline(other.clone())),
            TypedValue::Binary(BinarySource::Inline(bytes.clone())),
        ],
    )
    .unwrap();
    let operations = [
        set("photo", property),
        Operation::UserManagement {
            id: SLINGSHOT.to_owned(),
            action: UserAction::RemoveProperty {
                relative_path: "photo".to_owned(),
            },
        },
    ];
    let batch =
        stage_with_binaries(&staged, head, &operations, NewBinaries::DataStore(&store)).unwrap();
    assert!(batch.head_after.is_none());
    let contents: Vec<_> = batch
        .created_binaries
        .iter()
        .map(|id| external_content(Some(&store), id).unwrap())
        .collect();
    assert_eq!(contents, [bytes.clone(), other, bytes]);
    assert_eq!(batch.binaries.len(), 0);

    let kept = stage_with_binaries(
        &staged,
        head,
        &operations[..1],
        NewBinaries::DataStore(&store),
    )
    .unwrap();
    let persisted_ids: Vec<_> = kept
        .binaries
        .iter()
        .map(|binary| binary.blob_identifier.as_ref().unwrap())
        .collect();
    assert_eq!(
        persisted_ids,
        kept.created_binaries.iter().collect::<Vec<_>>()
    );
}
