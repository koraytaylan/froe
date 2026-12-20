//! Data-store policy and tracker inputs when a registration creates binary defaults.

use super::{StagedSegments, bootstrap, cnd_line, initial, operations, quoted, refusal};
use crate::writer::content_edit::fixture::stage_with_binaries;
use crate::writer::content_edit::operation_tests::Scratch;
use crate::writer::content_edit::pipeline::NewBinaries;
use crate::writer::content_edit::tree::{DataStore, DataStoreOptions, external_content};

#[test]
fn binary_defaults_share_the_session_policy_and_data_store() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let scratch = Scratch::new("binary-defaults");
    let store = DataStore::open(&DataStoreOptions::new(&scratch.0), &[])
        .unwrap()
        .writing();
    let file = scratch.0.join("input");
    let text = "X".repeat(18_000);
    std::fs::write(&file, &text).unwrap();
    let file_name = quoted(file.to_str().unwrap());
    let template = format!(
        r#"{{"op":"register-node-types","types":[{{"name":"WithPhoto","supertypes":["nt:unstructured"],"properties":[{{"name":"photo","requiredType":"Binary","defaultValues":{{"type":"Binary","values":[{{"file":{file_name}}}]}}}}]}}]}}"#
    );
    let cnd = cnd_line(&format!(
        "[WithPhoto] > nt:unstructured\n - photo (BINARY) = '{text}'"
    ));
    for line in [&template, &cnd] {
        let calls = operations(&[line]);
        let run = |at, policy| stage_with_binaries(&staged, at, &calls, policy);
        assert_eq!(
            refusal(run(head, NewBinaries::Refused)).0,
            "R-external-blob-store"
        );
        let batch = run(head, NewBinaries::DataStore(&store)).unwrap();
        let [id] = batch.created_binaries.as_slice() else {
            panic!("expected one tracker id")
        };
        assert_eq!(external_content(Some(&store), id).unwrap(), text.as_bytes());
        let [binary] = batch.binaries.as_slice() else {
            panic!("expected one binary default")
        };
        assert_eq!(binary.property, "jcr:defaultValues");
        assert_eq!(binary.blob_identifier.as_ref(), Some(id));
        if line == &cnd {
            let skipped = run(batch.head_after.unwrap(), NewBinaries::DataStore(&store)).unwrap();
            assert!(skipped.head_after.is_none());
            assert_eq!(skipped.created_binaries.len(), 0);
        }
    }
}

#[test]
fn binary_conversions_are_tracked_only_when_the_property_survives_to_save() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = super::apply(
        &staged,
        head,
        &[
            &cnd_line("[WithPhoto] > nt:base\n - photo (BINARY)\n - badge (BINARY)"),
            r#"{"op":"add-node","path":"/content/profile","primaryType":"WithPhoto"}"#,
        ],
    );
    let text = "X".repeat(18_000);
    let set = format!(
        r#"{{"op":"set","path":"/content/profile","property":"photo","value":{{"type":"String","value":"{text}"}}}}"#
    );
    let remove = r#"{"op":"remove-property","path":"/content/profile","property":"photo"}"#;
    let run =
        |lines: &[&str], policy| stage_with_binaries(&staged, head, &operations(lines), policy);
    assert_eq!(
        refusal(run(&[&set], NewBinaries::Refused)).0,
        "R-external-blob-store"
    );
    let scratch = Scratch::new("converted-binaries");
    let store = DataStore::open(&DataStoreOptions::new(&scratch.0), &[])
        .unwrap()
        .writing();
    let policy = NewBinaries::DataStore(&store);
    let kept = run(&[&set], policy).unwrap();
    let id = kept.binaries[0].blob_identifier.as_deref().unwrap();
    assert_eq!(kept.created_binaries, [id]);
    let dropped = run(&[&set, remove], policy).unwrap();
    assert!(dropped.head_after.is_none());
    assert_eq!(dropped.created_binaries.len(), 0);

    let file = scratch.0.join("photo");
    std::fs::write(&file, &text).unwrap();
    let file = quoted(file.to_str().unwrap());
    let explicit = |name| {
        format!(
            r#"{{"op":"set","path":"/content/profile","property":"{name}","value":{{"type":"Binary","value":{{"file":{file}}}}}}}"#
        )
    };
    let replaced = run(&[&set, &explicit("photo")], policy).unwrap();
    assert_eq!(replaced.created_binaries, [id]);
    let both = run(&[&set, &explicit("badge")], policy).unwrap();
    assert_eq!(both.created_binaries, [id, id]);
}
