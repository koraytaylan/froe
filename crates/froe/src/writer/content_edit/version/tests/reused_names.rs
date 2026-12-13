//! §3.2 step 4 naming an existing version, and the runtime exceptions
//! Oak's version code fails a commit with, named as Oak raises them.

use super::*;
use crate::writer::content_edit::model::ContentPath;
use crate::writer::content_edit::session::values::{GeneratedKind, GeneratedValue};

/// The `jcr:uuid` every versionable of the history below is given.
const SHARED: &str = "0f1e2d3c-4b5a-4697-8877-665544332211";

/// Applies `lines`, automatically versioned, with the `jcr:uuid` of the
/// node added at `at` pinned to [`SHARED`].
fn apply_sharing(
    staged: &StagedSegments<'_>,
    head: RecordIdentifier,
    at: &str,
    lines: &[&str],
) -> RecordIdentifier {
    let pin = GeneratedValue {
        path: ContentPath::parse(at).unwrap(),
        property: "jcr:uuid".to_owned(),
        kind: GeneratedKind::Identifier,
        value: SHARED.to_owned(),
    };
    let generation = crate::writer::content_edit::fixture::GENERATION;
    stage(
        staged,
        head,
        &operations(lines),
        crate::writer::content_edit::pipeline::NewBinaries::Segments,
        &SessionValues::new("admin", NOW.to_owned()).with_pins(&[pin]),
        true,
        &mut || Ok(RecordWriter::new(staged.sink(), generation)),
    )
    .unwrap()
    .head_after
    .expect("the batch changes the store")
}

/// A history whose root version has one successor while a version `2.0`
/// exists, and a checked-out versionable `/content/c` connected to its
/// root version, carrying `title`: `/content/a` checked in `1.0`, was
/// removed; `/content/b` (same identifier, connected to the root) with
/// `old` and a child `kid` checked in `2.0`, then `1.0` was removed, and
/// `/content/b` too. Returns the head, the history, and the old `2.0`'s
/// identifier.
fn root_successor_count_lowered(
    staged: &StagedSegments<'_>,
    head: RecordIdentifier,
) -> (RecordIdentifier, String, String) {
    let head = bootstrap(staged, head);
    let head = apply_sharing(
        staged,
        head,
        "/content/a",
        &[&add_versionable("/content/a")],
    );
    let history = history(staged, head, "/content/a");
    let head = apply(staged, head, &[&version_op("checkin", "/content/a", "")]);
    let head = apply(
        staged,
        head,
        &[r#"{"op":"remove-node","path":"/content/a"}"#],
    );
    let head = apply_sharing(
        staged,
        head,
        "/content/b",
        &[
            &add_versionable("/content/b"),
            &set("/content/b", "old", "x"),
            r#"{"op":"add-node","path":"/content/b/kid","primaryType":"nt:unstructured"}"#,
        ],
    );
    let batch = run(staged, head, &[&version_op("checkin", "/content/b", "")]);
    assert_eq!(
        events(&batch, VersionEventKind::Checkin),
        ["/content/b 2.0"]
    );
    let head = batch.head_after.unwrap();
    let old = value(staged, head, &format!("{history}/2.0"), "jcr:uuid").unwrap();
    let head = apply(
        staged,
        head,
        &[&version_op(
            "remove-version",
            "/content/b",
            r#","version":"1.0""#,
        )],
    );
    let root = format!("{history}/jcr:rootVersion");
    assert_eq!(
        values(staged, head, &root, "jcr:successors"),
        std::slice::from_ref(&old)
    );
    let head = apply(
        staged,
        head,
        &[r#"{"op":"remove-node","path":"/content/b"}"#],
    );
    let head = apply_sharing(
        staged,
        head,
        "/content/c",
        &[
            &add_versionable("/content/c"),
            &set("/content/c", "title", "new"),
        ],
    );
    (head, history, old)
}

/// §3.2 step 4 names `2.0` again: Oak's `vHistory.child("2.0")` reuses
/// the node — its `jcr:uuid`, `jcr:created`, `jcr:predecessors` and
/// `jcr:successors` overwritten, its frozen node rewritten in place so the
/// old frozen state's other properties and children stay — and the root
/// version's successor set keeps the old identifier beside the new one.
#[test]
fn a_check_in_named_after_an_existing_version_reuses_it_as_oak_does() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let (head, history, old) = root_successor_count_lowered(&staged, head);
    let batch = run(&staged, head, &[&version_op("checkin", "/content/c", "")]);
    assert_eq!(
        events(&batch, VersionEventKind::Checkin),
        ["/content/c 2.0"]
    );
    let head = batch.head_after.unwrap();
    let version = format!("{history}/2.0");
    let frozen = format!("{version}/jcr:frozenNode");
    let new = value(&staged, head, &version, "jcr:uuid").unwrap();
    assert_ne!(new, old);
    assert_eq!(
        value(&staged, head, "/content/c", "jcr:baseVersion"),
        Some(new.clone())
    );
    assert_eq!(versions(&staged, head, &history), ["2.0"]);
    let root = format!("{history}/jcr:rootVersion");
    assert_eq!(
        values(&staged, head, &version, "jcr:predecessors"),
        values(&staged, head, &root, "jcr:uuid")
    );
    assert_eq!(
        values(&staged, head, &version, "jcr:successors"),
        Vec::<String>::new()
    );
    let mut successors = values(&staged, head, &root, "jcr:successors");
    successors.sort();
    let mut expected = vec![old.clone(), new.clone()];
    expected.sort();
    assert_eq!(successors, expected);
    assert_eq!(
        value(&staged, head, &frozen, "title").as_deref(),
        Some("new")
    );
    assert_eq!(value(&staged, head, &frozen, "old").as_deref(), Some("x"));
    assert!(node(&staged, head, &format!("{frozen}/kid")).is_some());
    assert_eq!(
        value(&staged, head, &frozen, "jcr:frozenUuid").as_deref(),
        Some(SHARED)
    );
    assert!(indexed_uuid(&staged, head, &new));
    assert!(!indexed_uuid(&staged, head, &old));
}

/// The reused version's identifier changes, which `ReferenceEditor`
/// counts as the old one's removal: a reference to it from outside
/// version storage fails the commit (`OakIntegrity0001`).
#[test]
fn reusing_a_still_referenced_version_fails_referential_integrity() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let (head, _, old) = root_successor_count_lowered(&staged, head);
    let head = apply(
        &staged,
        head,
        &[&format!(
            r#"{{"op":"add-node","path":"/content/referrer","primaryType":"nt:unstructured","properties":{{"ref":{{"type":"Reference","value":"{old}"}}}}}}"#
        )],
    );
    let (rule, details) = refusal(stage_lines(
        &staged,
        head,
        &[&version_op("checkin", "/content/c", "")],
        true,
    ));
    assert!(
        details.contains("integrity") && details.contains(&old),
        "{rule}: {details}"
    );
}

/// `remove-version` of `jcr:versionLabels`: `removeVersion` dereferences
/// the node's missing `jcr:uuid`.
#[test]
fn removing_the_labels_node_fails_with_a_null_pointer() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_versionable(&staged, head);
    let (code, details) = refusal(stage_lines(
        &staged,
        head,
        &[&version_op(
            "remove-version",
            "/content/v",
            r#","version":"jcr:versionLabels""#,
        )],
        true,
    ));
    assert_eq!(code, "NullPointerException", "{details}");
}

/// Without `/jcr:system/jcr:versionStorage`, `VersionHook`'s editor
/// providers return no editor: no history is created, so the references
/// Oak's built-in `mix:versionable` makes mandatory are missing and
/// `TypeEditor` refuses the new node (code 21).
#[test]
fn without_version_storage_the_version_hook_does_nothing() {
    let (segments, head) = initial_without_version_storage();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let (rule, details) = refusal(stage_lines(
        &staged,
        head,
        &[&add_versionable("/content/v")],
        true,
    ));
    assert_eq!(rule, "TypeEditor", "{details}");
    assert!(details.contains("constraint 21"), "{details}");
    assert!(details.contains("jcr:versionHistory"), "{details}");
    assert!(!exists_at(
        &staged,
        head,
        &["jcr:system", "jcr:versionStorage"]
    ));
}
