//! The explicit version operations (§5.7; cases 16–18, 24).

use super::*;

/// Case 16: `checkin`, `checkout` and `checkpoint`; a check-in of a
/// checked-in node and a check-point of one make no version.
#[test]
fn checkin_checkout_and_checkpoint() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_versionable(&staged, head);
    let history = history(&staged, head, "/content/v");
    let batch = run(&staged, head, &[&version_op("checkin", "/content/v", "")]);
    assert_eq!(
        events(&batch, VersionEventKind::Checkin),
        ["/content/v 1.0"]
    );
    let head = batch.head_after.unwrap();
    assert_eq!(
        value(&staged, head, "/content/v", "jcr:isCheckedOut").as_deref(),
        Some("false")
    );
    assert!(
        stage_lines(
            &staged,
            head,
            &[&version_op("checkin", "/content/v", "")],
            true
        )
        .unwrap()
        .head_after
        .is_none()
    );
    let batch = run(
        &staged,
        head,
        &[&version_op("checkpoint", "/content/v", "")],
    );
    assert!(events(&batch, VersionEventKind::Checkin).is_empty());
    assert_eq!(events(&batch, VersionEventKind::Checkout), ["/content/v"]);
    let head = batch.head_after.unwrap();
    assert_eq!(
        values(&staged, head, "/content/v", "jcr:predecessors"),
        values(&staged, head, &format!("{history}/1.0"), "jcr:uuid")
    );
    let batch = run(
        &staged,
        head,
        &[&version_op("checkpoint", "/content/v", "")],
    );
    assert_eq!(
        events(&batch, VersionEventKind::Checkin),
        ["/content/v 1.1"]
    );
    let head = batch.head_after.unwrap();
    assert_eq!(
        value(&staged, head, "/content/v", "jcr:isCheckedOut").as_deref(),
        Some("true")
    );
    let (code, _) = refusal(stage_lines(
        &staged,
        head,
        &[&version_op("checkin", "/content/v/c", "")],
        true,
    ));
    assert_eq!(code, "UnsupportedRepositoryOperationException");
}

/// Case 17: labels — added, refused when present unless moved, refused
/// on the root version, removed, refused when absent.
#[test]
fn version_labels() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_versionable(&staged, head);
    let head = apply(
        &staged,
        head,
        &[&version_op("checkpoint", "/content/v", "")],
    );
    let head = apply(
        &staged,
        head,
        &[&version_op("checkpoint", "/content/v", "")],
    );
    let history = history(&staged, head, "/content/v");
    let labels = format!("{history}/jcr:versionLabels");
    let label = |version: &str, moving: bool| {
        version_op(
            "add-version-label",
            "/content/v",
            &format!(r#","version":"{version}","label":"live","move":{moving}"#),
        )
    };
    let head = apply(&staged, head, &[&label("1.0", false)]);
    assert_eq!(
        value(&staged, head, &labels, "live"),
        value(&staged, head, &format!("{history}/1.0"), "jcr:uuid")
    );
    let (code, _) = refusal(stage_lines(&staged, head, &[&label("1.1", false)], true));
    assert_eq!(code, "LabelExistsVersionException");
    let moved = apply(&staged, head, &[&label("1.1", true)]);
    assert_eq!(
        value(&staged, moved, &labels, "live"),
        value(&staged, moved, &format!("{history}/1.1"), "jcr:uuid")
    );
    let (code, _) = refusal(stage_lines(
        &staged,
        head,
        &[&label("jcr:rootVersion", true)],
        true,
    ));
    assert_eq!(code, "OakVersion0002");
    let remove = version_op("remove-version-label", "/content/v", r#","label":"live""#);
    let removed = apply(&staged, head, &[&remove]);
    assert_eq!(value(&staged, removed, &labels, "live"), None);
    let (code, _) = refusal(stage_lines(&staged, removed, &[&remove], true));
    assert_eq!(code, "VersionException");
}

/// Case 18: removing a middle version relinks its neighbours and drops
/// its labels; the base version is still referenced; the root version
/// cannot go.
#[test]
fn version_removal() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_versionable(&staged, head);
    let mut head = head;
    for _ in 0..3 {
        head = apply(
            &staged,
            head,
            &[&version_op("checkpoint", "/content/v", "")],
        );
    }
    let history = history(&staged, head, "/content/v");
    assert_eq!(versions(&staged, head, &history), ["1.0", "1.1", "1.2"]);
    let uuid =
        |head, name: &str| value(&staged, head, &format!("{history}/{name}"), "jcr:uuid").unwrap();
    let head = apply(
        &staged,
        head,
        &[&version_op(
            "add-version-label",
            "/content/v",
            r#","version":"1.1","label":"mid""#,
        )],
    );
    let removed = apply(
        &staged,
        head,
        &[&version_op(
            "remove-version",
            "/content/v",
            r#","version":"1.1""#,
        )],
    );
    assert_eq!(versions(&staged, removed, &history), ["1.0", "1.2"]);
    assert_eq!(
        values(
            &staged,
            removed,
            &format!("{history}/1.0"),
            "jcr:successors"
        ),
        [uuid(head, "1.2")]
    );
    assert_eq!(
        values(
            &staged,
            removed,
            &format!("{history}/1.2"),
            "jcr:predecessors"
        ),
        [uuid(head, "1.0")]
    );
    assert_eq!(
        value(
            &staged,
            removed,
            &format!("{history}/jcr:versionLabels"),
            "mid"
        ),
        None
    );
    let (rule, details) = refusal(stage_lines(
        &staged,
        head,
        &[&version_op(
            "remove-version",
            "/content/v",
            r#","version":"1.2""#,
        )],
        true,
    ));
    assert!(details.contains("integrity"), "{rule}: {details}");
    let (code, _) = refusal(stage_lines(
        &staged,
        head,
        &[&version_op(
            "remove-version",
            "/content/v",
            r#","version":"jcr:rootVersion""#,
        )],
        true,
    ));
    assert_eq!(code, "OakVersion0007");
}

/// Case 24: an explicit version operation after a content operation.
#[test]
fn a_version_operation_after_content_is_refused() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_versionable(&staged, head);
    let (rule, _) = refusal(stage_lines(
        &staged,
        head,
        &[
            &set("/content/v", "title", "t"),
            &version_op("checkin", "/content/v", ""),
        ],
        true,
    ));
    assert_eq!(rule, "R-version-op-order");
}

/// **R-lock**: a version operation on a locked node, whose lock token
/// `checkNotLocked` compares froe does not hold.
#[test]
fn a_version_operation_on_a_locked_node_is_refused() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_versionable(&staged, head);
    let head = apply(
        &staged,
        head,
        &[
            r#"{"op":"set-mixins","path":"/content/v","mixins":["mix:versionable","mix:lockable"]}"#,
            r#"{"op":"lock","path":"/content/v"}"#,
        ],
    );
    let (rule, _) = refusal(stage_lines(
        &staged,
        head,
        &[&version_op("checkin", "/content/v", "")],
        true,
    ));
    assert_eq!(rule, "R-lock");
}

/// **R-version-restore**: restoring a version whose frozen node holds a
/// versioned child, when that child's node is gone, needs a chained
/// restore froe does not reproduce.
#[test]
fn a_restore_needing_a_chained_restore_of_a_removed_child_is_refused() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_versionable(&staged, head);
    let head = apply(&staged, head, &[&add_versionable("/content/v/w")]);
    let head = apply(&staged, head, &[&version_op("checkin", "/content/v", "")]);
    let head = apply(
        &staged,
        head,
        &[r#"{"op":"remove-node","path":"/content/v/w"}"#],
    );
    let (rule, details) = refusal(stage_lines(
        &staged,
        head,
        &[&version_op("restore", "/content/v", r#","version":"1.0""#)],
        true,
    ));
    assert_eq!(rule, "R-version-restore", "{details}");
}

/// The version operations decode and print back as written, `move`
/// defaulting to `false`; a missing field is refused.
#[test]
fn version_operations_round_trip_through_the_format() {
    use crate::writer::content_edit::format::{parse_operation, print_operation};
    for line in [
        r#"{"op":"checkin","path":"/content/v"}"#,
        r#"{"op":"checkout","path":"/content/v"}"#,
        r#"{"op":"checkpoint","path":"/content/v"}"#,
        r#"{"op":"restore","path":"/content/v","version":"1.0"}"#,
        r#"{"op":"add-version-label","path":"/content/v","version":"1.0","label":"live","move":true}"#,
        r#"{"op":"remove-version-label","path":"/content/v","label":"live"}"#,
        r#"{"op":"remove-version","path":"/content/v","version":"1.0"}"#,
    ] {
        assert_eq!(print_operation(&parse_operation(line).unwrap()), line);
    }
    let defaulted = parse_operation(
        r#"{"op":"add-version-label","path":"/content/v","version":"1.0","label":"live"}"#,
    )
    .unwrap();
    assert!(print_operation(&defaulted).ends_with(r#""move":false}"#));
    assert!(parse_operation(r#"{"op":"restore","path":"/content/v"}"#).is_err());
}

/// A label is mapped as `getOakName` maps a JCR name, then judged by the
/// tree and by `NameValidator` in the label's commit — Oak's checks, no
/// more: an expanded name is stored under its prefix, an unregistered URI
/// and a hidden name are refused by the session, an unregistered prefix
/// by `NameValidator`, and a removal looks the name up and finds nothing.
#[test]
fn version_labels_get_oaks_name_checks() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_versionable(&staged, head);
    let head = apply(
        &staged,
        head,
        &[&version_op("checkpoint", "/content/v", "")],
    );
    let labels = format!("{}/jcr:versionLabels", history(&staged, head, "/content/v"));
    let label = |label: &str| {
        version_op(
            "add-version-label",
            "/content/v",
            &format!(r#","version":"1.0","label":"{label}""#),
        )
    };
    let expanded = apply(&staged, head, &[&label("{http://www.jcp.org/jcr/1.0}live")]);
    assert!(value(&staged, expanded, &labels, "jcr:live").is_some());
    let plain = apply(&staged, head, &[&label("two words")]);
    assert!(value(&staged, plain, &labels, "two words").is_some());
    for (refused, expected) in [
        ("{urn:none}live", "RepositoryException"),
        (":live", "IllegalArgumentException"),
        ("zz:live", "NameValidator"),
        ("a/b", "NameValidator"),
        ("", "NameValidator"),
    ] {
        let (code, details) = refusal(stage_lines(&staged, head, &[&label(refused)], true));
        assert_eq!(code, expected, "{refused}: {details}");
    }
    let remove = version_op("remove-version-label", "/content/v", r#","label":"a/b""#);
    let (code, _) = refusal(stage_lines(&staged, head, &[&remove], true));
    assert_eq!(code, "VersionException");
}
