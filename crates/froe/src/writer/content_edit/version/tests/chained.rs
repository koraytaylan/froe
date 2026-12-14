//! Chained restores (§3.9 step 5): a versioned child whose node is gone
//! is restored from its own history, by `DateVersionSelector` with the
//! outer version's `jcr:created` (`VersionableState.restoreVersionedChild`,
//! `ReadWriteVersionManager.restore(historyId, selector, versionable)`).

use super::*;

/// `/content/v` with a versionable child `w`, checked in `first` then
/// `second` in one batch (`w` and `v` in either order), then `w` removed
/// with `v` checked out by hand.
fn with_removed_child(
    staged: &StagedSegments<'_>,
    head: RecordIdentifier,
    first: &str,
    second: &str,
) -> (RecordIdentifier, String) {
    let head = with_versionable(staged, head);
    let head = apply(staged, head, &[&add_versionable("/content/v/w")]);
    let child = value(staged, head, "/content/v/w", "jcr:uuid").unwrap();
    let head = apply(
        staged,
        head,
        &[
            &version_op("checkin", first, ""),
            &version_op("checkin", second, ""),
        ],
    );
    let head = stage_lines(
        staged,
        head,
        &[
            &version_op("checkout", "/content/v", ""),
            r#"{"op":"remove-node","path":"/content/v/w"}"#,
        ],
        false,
    )
    .unwrap()
    .head_after
    .unwrap();
    (head, child)
}

/// The child's version created before the outer one is chosen: the child
/// comes back with its identifier, checked in at that version.
#[test]
fn a_removed_versioned_child_is_restored_from_its_history() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let (head, child) = with_removed_child(&staged, head, "/content/v/w", "/content/v");
    assert!(node(&staged, head, "/content/v/w").is_none());
    let child_history = format!(
        "/jcr:system/jcr:versionStorage/{}/{}/{}/{child}",
        &child[0..2],
        &child[2..4],
        &child[4..6]
    );
    // The outer node gained `1.0` when `w` was added (a versioned child
    // added), then `1.1` by the explicit check-in.
    let batch = run(
        &staged,
        head,
        &[&version_op("restore", "/content/v", r#","version":"1.1""#)],
    );
    assert_eq!(
        events(&batch, VersionEventKind::Restore),
        ["/content/v/w 1.0", "/content/v 1.1"]
    );
    let after = batch.head_after.unwrap();
    assert_eq!(
        value(&staged, after, "/content/v/w", "jcr:uuid"),
        Some(child)
    );
    assert_eq!(
        value(&staged, after, "/content/v/w", "jcr:isCheckedOut").as_deref(),
        Some("false")
    );
    assert_eq!(
        value(&staged, after, "/content/v/w", "jcr:baseVersion"),
        value(&staged, after, &format!("{child_history}/1.0"), "jcr:uuid")
    );
    assert_eq!(
        value(&staged, after, "/content/v/w", "jcr:versionHistory"),
        value(&staged, after, &child_history, "jcr:uuid")
    );
    assert_eq!(
        values(&staged, after, "/content/v/w", "jcr:mixinTypes"),
        ["mix:versionable"]
    );
    assert_eq!(
        values(&staged, after, "/content/v/w", "jcr:predecessors"),
        Vec::<String>::new()
    );
}

/// No version of the child's history was created at or before the outer
/// version: `OakVersion0004`.
#[test]
fn a_chained_restore_without_a_version_to_select_fails() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let (head, child) = with_removed_child(&staged, head, "/content/v", "/content/v/w");
    let (rule, details) = refusal(stage_lines(
        &staged,
        head,
        &[&version_op("restore", "/content/v", r#","version":"1.1""#)],
        true,
    ));
    assert_eq!(rule, "OakVersion0004", "{details}");
    assert_eq!(
        details,
        format!(
            "VersionSelector did not select any version from history: \
             /jcr:system/jcr:versionStorage/{}/{}/{}/{child}",
            &child[0..2],
            &child[2..4],
            &child[4..6]
        )
    );
}

/// The child's history went with it (only its root version, which
/// `OrphanedVersionCleaner` removes): the history's path is `null`, which
/// `PathUtils.relativize` dereferences.
#[test]
fn a_chained_restore_of_a_removed_history_dereferences_null() {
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
        &[&version_op("restore", "/content/v", r#","version":"1.1""#)],
        true,
    ));
    assert_eq!(rule, "NullPointerException", "{details}");
}

/// A frozen versioned child whose `jcr:childVersionHistory` is
/// multi-valued — only a damaged store holds one, written here past the
/// session — fails `getValue(REFERENCE)`'s `Validate.checkState` with an
/// `IllegalStateException`.
#[test]
fn a_multi_valued_child_history_fails_as_the_segment_property_does() {
    use crate::content::property::PropertyType;
    use crate::writer::content_edit::model::{TypedProperty, TypedValue};
    use crate::writer::content_edit::tree::{EditTree, set_property};
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let (head, child) = with_removed_child(&staged, head, "/content/v/w", "/content/v");
    let frozen = format!(
        "{}/1.1/jcr:frozenNode/w",
        history(&staged, head, "/content/v")
    );
    let mut tree = EditTree::new(&staged, head).unwrap();
    let names: Vec<&str> = frozen.trim_start_matches('/').split('/').collect();
    let node = tree.node_at_segments(&names, false).unwrap().unwrap();
    let history_identifier = value(
        &staged,
        head,
        &format!(
            "/jcr:system/jcr:versionStorage/{}/{}/{}/{child}",
            &child[0..2],
            &child[2..4],
            &child[4..6]
        ),
        "jcr:uuid",
    )
    .unwrap();
    let multiple = TypedProperty::multiple(
        PropertyType::Reference,
        vec![TypedValue::Reference(history_identifier)],
    )
    .unwrap();
    set_property(&staged, node, "jcr:childVersionHistory", Some(multiple)).unwrap();
    let generation = crate::writer::content_edit::fixture::GENERATION;
    let mut writer = RecordWriter::new(staged.sink(), generation);
    let written = tree
        .write_with_data_store(&mut writer, None)
        .unwrap()
        .unwrap();
    writer.finish().unwrap();
    drop(tree);
    let (rule, details) = refusal(stage_lines(
        &staged,
        written.head,
        &[&version_op("restore", "/content/v", r#","version":"1.1""#)],
        true,
    ));
    assert_eq!(rule, "IllegalStateException", "{details}");
}

#[test]
fn cyclic_version_history_returns_error_instead_of_stack_overflow() {
    use crate::writer::content_edit::model::{TypedProperty, TypedValue};
    use crate::writer::content_edit::tree::{EditTree, set_property};
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let (head, _) = with_removed_child(&staged, head, "/content/v/w", "/content/v");
    let v_history = history(&staged, head, "/content/v");
    let v_history_uuid = value(&staged, head, &v_history, "jcr:uuid").unwrap();
    let frozen = format!("{v_history}/1.1/jcr:frozenNode/w");
    let mut tree = EditTree::new(&staged, head).unwrap();
    let names: Vec<&str> = frozen.trim_start_matches('/').split('/').collect();
    let node = tree.node_at_segments(&names, false).unwrap().unwrap();
    let cyclic = TypedProperty::single(TypedValue::Reference(v_history_uuid));
    set_property(&staged, node, "jcr:childVersionHistory", Some(cyclic)).unwrap();
    let generation = crate::writer::content_edit::fixture::GENERATION;
    let mut writer = RecordWriter::new(staged.sink(), generation);
    let written = tree
        .write_with_data_store(&mut writer, None)
        .unwrap()
        .unwrap();
    writer.finish().unwrap();
    drop(tree);
    let error = stage_lines(
        &staged,
        written.head,
        &[&version_op("restore", "/content/v", r#","version":"1.1""#)],
        true,
    )
    .expect_err("cyclic version history must return Err");
    assert!(
        matches!(error, EditError::Store(crate::Error::InvalidFormat { .. }))
            && error.to_string().contains("cyclic version history"),
        "unexpected error: {error}"
    );
}
