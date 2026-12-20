//! Automatic versioning (§5; cases 3–9, 13, 15, 20, 23).

use super::*;

/// Case 3: a change on a checked-out versionable is saved, then
/// check-pointed: version `1.0`, which the root version lists as its
/// successor and the node as its only predecessor, checked out again.
#[test]
fn a_change_on_a_checked_out_versionable_is_check_pointed() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_versionable(&staged, head);
    let batch = run(&staged, head, &[&set("/content/v", "title", "t")]);
    let head = batch.head_after.unwrap();
    let history = history(&staged, head, "/content/v");
    assert_eq!(versions(&staged, head, &history), ["1.0"]);
    assert_eq!(
        events(&batch, VersionEventKind::Checkin),
        ["/content/v 1.0"]
    );
    assert_eq!(events(&batch, VersionEventKind::Checkout), ["/content/v"]);
    let version = format!("{history}/1.0");
    let root = format!("{history}/jcr:rootVersion");
    assert_eq!(
        values(&staged, head, &root, "jcr:successors"),
        values(&staged, head, &version, "jcr:uuid")
    );
    assert_eq!(
        values(&staged, head, &version, "jcr:predecessors"),
        values(&staged, head, &root, "jcr:uuid")
    );
    assert_eq!(
        value(&staged, head, "/content/v", "jcr:isCheckedOut").as_deref(),
        Some("true")
    );
    assert_eq!(
        values(&staged, head, "/content/v", "jcr:predecessors"),
        values(&staged, head, &version, "jcr:uuid")
    );
    assert_eq!(base_version(&staged, head, "/content/v"), "1.0");
    let frozen = format!("{version}/jcr:frozenNode");
    assert_eq!(value(&staged, head, &frozen, "title").as_deref(), Some("t"));
    assert_eq!(
        value(&staged, head, &frozen, "jcr:frozenPrimaryType").as_deref(),
        Some("nt:unstructured")
    );
    assert_eq!(
        values(&staged, head, &frozen, "jcr:frozenMixinTypes"),
        ["mix:versionable"]
    );
    assert_eq!(value(&staged, head, &frozen, "jcr:isCheckedOut"), None);
    // The child is frozen through VERSION as a copy with a path identifier.
    let uuid = value(&staged, head, "/content/v", "jcr:uuid").unwrap();
    assert_eq!(
        value(&staged, head, &format!("{frozen}/c"), "jcr:frozenUuid"),
        Some(format!("{uuid}/c"))
    );
    // The version's time follows the root version's.
    assert_eq!(
        value(&staged, head, &version, "jcr:created").as_deref(),
        Some("2026-01-02T03:04:05.007Z")
    );
}

/// Case 4: a change on a checked-in versionable checks it out first, and
/// in again after: `1.1` after `1.0`.
#[test]
fn a_change_on_a_checked_in_versionable_checks_it_out_and_in() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_versionable(&staged, head);
    let head = apply(&staged, head, &[&version_op("checkin", "/content/v", "")]);
    let batch = run(&staged, head, &[&set("/content/v/c", "title", "t")]);
    let head = batch.head_after.unwrap();
    let history = history(&staged, head, "/content/v");
    assert_eq!(versions(&staged, head, &history), ["1.0", "1.1"]);
    assert_eq!(events(&batch, VersionEventKind::Checkout), ["/content/v"]);
    assert_eq!(
        events(&batch, VersionEventKind::Checkin),
        ["/content/v 1.1"]
    );
    assert_eq!(
        value(&staged, head, "/content/v", "jcr:isCheckedOut").as_deref(),
        Some("false")
    );
    assert_eq!(base_version(&staged, head, "/content/v"), "1.1");
    assert_eq!(
        values(&staged, head, "/content/v", "jcr:predecessors"),
        Vec::<String>::new()
    );
    assert_eq!(
        value(
            &staged,
            head,
            &format!("{history}/1.1/jcr:frozenNode/c"),
            "title"
        )
        .as_deref(),
        Some("t")
    );
}

/// Case 23: without automatic versioning, a checked-out versionable is
/// edited without a version, a checked-in one refuses the edit with
/// `VersionException`, and its removal is accepted.
#[test]
fn without_auto_versioning_oak_s_plain_save_is_reproduced() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_versionable(&staged, head);
    let batch = stage_lines(&staged, head, &[&set("/content/v", "title", "t")], false).unwrap();
    let edited = batch.head_after.unwrap();
    assert_eq!(
        versions(&staged, edited, &history(&staged, edited, "/content/v")),
        Vec::<String>::new()
    );
    let head = apply(&staged, head, &[&version_op("checkin", "/content/v", "")]);
    let (code, _) = refusal(stage_lines(
        &staged,
        head,
        &[&set("/content/v/c", "title", "t")],
        false,
    ));
    assert_eq!(code, "VersionException");
    let removed = stage_lines(
        &staged,
        head,
        &[r#"{"op":"remove-node","path":"/content/v"}"#],
        false,
    )
    .unwrap()
    .head_after
    .unwrap();
    assert!(node(&staged, removed, "/content/v").is_none());
}

/// `add-node` of an `nt:unstructured` node at `at`.
fn add(at: &str) -> String {
    format!(r#"{{"op":"add-node","path":"{at}","primaryType":"nt:unstructured"}}"#)
}

/// Case 5: an edit of a grandchild reached through VERSION children that
/// are not versionable, and an `order-before` there, version the outer
/// node; the frozen copy keeps path identifiers and the child order.
#[test]
fn edits_through_version_children_version_the_outer_node() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_versionable(&staged, head);
    let head = apply(
        &staged,
        head,
        &[&add("/content/v/c/g"), &add("/content/v/c/h")],
    );
    let batch = run(
        &staged,
        head,
        &[
            &set("/content/v/c/g", "title", "t"),
            r#"{"op":"order-before","path":"/content/v/c/h","before":"g"}"#,
        ],
    );
    let head = batch.head_after.unwrap();
    let history = history(&staged, head, "/content/v");
    assert_eq!(versions(&staged, head, &history), ["1.0", "1.1"]);
    let uuid = value(&staged, head, "/content/v", "jcr:uuid").unwrap();
    let frozen = format!("{history}/1.1/jcr:frozenNode/c");
    assert_eq!(
        value(&staged, head, &format!("{frozen}/g"), "jcr:frozenUuid"),
        Some(format!("{uuid}/c/g"))
    );
    assert_eq!(
        value(&staged, head, &format!("{frozen}/g"), "title").as_deref(),
        Some("t")
    );
    assert_eq!(values(&staged, head, &frozen, ":childOrder"), ["h", "g"]);
    // An order-before alone changes the frozen state too.
    let batch = run(
        &staged,
        head,
        &[r#"{"op":"order-before","path":"/content/v/c/g","before":"h"}"#],
    );
    assert_eq!(
        events(&batch, VersionEventKind::Checkin),
        ["/content/v 1.2"]
    );
}

/// Case 6: an edit inside a nested versionable versions the inner node
/// only; the outer node's frozen `nt:versionedChild` is untouched.
#[test]
fn an_edit_inside_a_nested_versionable_versions_the_inner_node_only() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_versionable(&staged, head);
    let batch = run(&staged, head, &[&add_versionable("/content/v/inner")]);
    // A versionable child added through VERSION changes the outer state.
    assert_eq!(
        events(&batch, VersionEventKind::Checkin),
        ["/content/v 1.0"]
    );
    let head = batch.head_after.unwrap();
    let outer = history(&staged, head, "/content/v");
    let inner_history = value(&staged, head, "/content/v/inner", "jcr:versionHistory");
    assert_eq!(
        value(
            &staged,
            head,
            &format!("{outer}/1.0/jcr:frozenNode/inner"),
            "jcr:childVersionHistory"
        ),
        inner_history
    );
    let batch = run(&staged, head, &[&set("/content/v/inner", "title", "t")]);
    assert_eq!(
        events(&batch, VersionEventKind::Checkin),
        ["/content/v/inner 1.0"]
    );
    let head = batch.head_after.unwrap();
    assert_eq!(versions(&staged, head, &outer), ["1.0"]);
}

/// A versionable `froe:opv` node at `at`.
fn add_opv(at: &str) -> String {
    format!(
        r#"{{"op":"add-node","path":"{at}","primaryType":"froe:opv","mixins":["mix:versionable"]}}"#
    )
}

/// Case 7: edits in both nodes of a nesting through a COPY child are
/// checked in deepest first, so the outer frozen copy records the inner
/// node's new base version.
#[test]
fn nested_versionables_through_a_copy_child_are_checked_in_deepest_first() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(
        &staged,
        head,
        &[
            &add_opv("/content/o"),
            &add_versionable("/content/o/copied"),
        ],
    );
    let batch = run(
        &staged,
        head,
        &[
            &set("/content/o", "copy", "x"),
            &set("/content/o/copied", "title", "y"),
        ],
    );
    assert_eq!(
        events(&batch, VersionEventKind::Checkin),
        ["/content/o/copied 1.0", "/content/o 1.0"]
    );
    let head = batch.head_after.unwrap();
    let outer = history(&staged, head, "/content/o");
    let frozen = format!("{outer}/1.0/jcr:frozenNode/copied");
    assert_eq!(
        value(&staged, head, &frozen, "jcr:baseVersion"),
        value(&staged, head, "/content/o/copied", "jcr:baseVersion")
    );
    assert_eq!(value(&staged, head, &frozen, "title").as_deref(), Some("y"));
}

/// Case 8: COPY and VERSION properties version the node; IGNORE,
/// INITIALIZE and COMPUTE ones do not, and an IGNORE one needs no
/// check-out of a checked-in node.
#[test]
fn only_copy_and_version_properties_make_a_version() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(&staged, head, &[&add_opv("/content/o")]);
    for (property, versioned) in [
        ("copy", true),
        ("version", true),
        ("ignore", false),
        ("initialize", false),
        ("compute", false),
    ] {
        let batch = run(&staged, head, &[&set("/content/o", property, "x")]);
        assert_eq!(
            !events(&batch, VersionEventKind::Checkin).is_empty(),
            versioned,
            "{property}"
        );
    }
    let head = apply(&staged, head, &[&version_op("checkin", "/content/o", "")]);
    let batch = run(&staged, head, &[&set("/content/o", "ignore", "x")]);
    assert_eq!(batch.versioning, Vec::new());
    let head = batch.head_after.unwrap();
    assert_eq!(
        value(&staged, head, "/content/o", "jcr:isCheckedOut").as_deref(),
        Some("false")
    );
}

/// Case 9: an ABORT item in the frozen scope fails the check-in, and with
/// it the whole batch.
#[test]
fn an_abort_item_refuses_the_batch() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(&staged, head, &[&add_opv("/content/o")]);
    let (code, details) = refusal(stage_lines(
        &staged,
        head,
        &[&set("/content/o", "abort", "x")],
        true,
    ));
    assert_eq!(code, "OakVersion0003", "{details}");
    let saved = stage_lines(&staged, head, &[&set("/content/o", "abort", "x")], false).unwrap();
    assert_eq!(saved.versioning, Vec::new());
}

/// Case 13: a node moved from one versionable's scope to another's
/// versions both.
#[test]
fn a_move_between_scopes_versions_both_containers() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(
        &staged,
        head,
        &[
            &add_versionable("/content/a"),
            &add("/content/a/x"),
            &add_versionable("/content/b"),
        ],
    );
    let batch = run(
        &staged,
        head,
        &[r#"{"op":"move","from":"/content/a/x","to":"/content/b/x"}"#],
    );
    assert_eq!(
        events(&batch, VersionEventKind::Checkin),
        ["/content/a 1.0", "/content/b 1.0"]
    );
}

/// Case 15: a node added under a checked-in versionable — referenceable
/// or not — is saved between a check-out and a check-in.
#[test]
fn an_added_child_of_a_checked_in_versionable_is_versioned() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_versionable(&staged, head);
    let head = apply(&staged, head, &[&version_op("checkin", "/content/v", "")]);
    for line in [
        add("/content/v/new"),
        r#"{"op":"add-node","path":"/content/v/new","primaryType":"nt:unstructured","mixins":["mix:referenceable"]}"#.to_owned(),
    ] {
        let batch = run(&staged, head, &[&line]);
        assert_eq!(events(&batch, VersionEventKind::Checkout), ["/content/v"], "{line}");
        assert_eq!(events(&batch, VersionEventKind::Checkin), ["/content/v 1.1"], "{line}");
        let after = batch.head_after.unwrap();
        assert_eq!(value(&staged, after, "/content/v", "jcr:isCheckedOut").as_deref(), Some("false"));
    }
    // Oak's save alone refuses the plain node and accepts the
    // referenceable one.
    let (code, _) = refusal(stage_lines(&staged, head, &[&add("/content/v/new")], false));
    assert_eq!(code, "OakVersion0001");
    let referenceable = r#"{"op":"add-node","path":"/content/v/new","primaryType":"nt:unstructured","mixins":["mix:referenceable"]}"#;
    assert!(stage_lines(&staged, head, &[referenceable], false).is_ok());
}

/// Case 20: a restore of `1.0` with `1.1` present, then an edit: the node
/// is restored and checked in, then checked out, saved and checked in as
/// `1.0.0`, `1.0`'s two successors in `HashSet` order.
#[test]
fn a_restore_then_an_edit_branches_the_version_graph() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_versionable(&staged, head);
    let head = apply(&staged, head, &[&set("/content/v", "title", "one")]);
    let head = apply(&staged, head, &[&set("/content/v", "title", "two")]);
    let history = history(&staged, head, "/content/v");
    assert_eq!(versions(&staged, head, &history), ["1.0", "1.1"]);
    let batch = run(
        &staged,
        head,
        &[
            &version_op("restore", "/content/v", r#","version":"1.0""#),
            &set("/content/v", "other", "x"),
        ],
    );
    assert_eq!(
        events(&batch, VersionEventKind::Restore),
        ["/content/v 1.0"]
    );
    assert_eq!(
        events(&batch, VersionEventKind::Checkin),
        ["/content/v 1.0.0"]
    );
    let head = batch.head_after.unwrap();
    assert_eq!(
        value(&staged, head, "/content/v", "title").as_deref(),
        Some("one")
    );
    assert_eq!(
        value(&staged, head, "/content/v", "jcr:isCheckedOut").as_deref(),
        Some("false")
    );
    let successors = values(&staged, head, &format!("{history}/1.0"), "jcr:successors");
    let mut expected = vec![
        value(&staged, head, &format!("{history}/1.1"), "jcr:uuid").unwrap(),
        value(&staged, head, &format!("{history}/1.0.0"), "jcr:uuid").unwrap(),
    ];
    let mut set = crate::java_hash::JavaHashSet::new();
    for identifier in &expected {
        set.insert(identifier.clone());
    }
    expected = set.iter().map(str::to_owned).collect();
    assert_eq!(successors, expected);
}

/// The trial run that decides which nodes to check out first (§5.2)
/// writes into memory of its own: a batch that must check its node out
/// sends the batch's sink no more segments than the same edit on a node
/// already checked out, so `apply` publishes none of the trial's records.
#[test]
fn the_trial_run_writes_nothing_into_the_batch_sink() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let checked_out = with_versionable(&staged, head);
    let checked_in = apply(
        &staged,
        checked_out,
        &[&version_op("checkin", "/content/v", "")],
    );
    let written = |head| {
        let (before, _) = staged.counts();
        let batch = run(&staged, head, &[&set("/content/v", "title", "t")]);
        assert_eq!(events(&batch, VersionEventKind::Checkin).len(), 1);
        staged.counts().0 - before
    };
    let (from_checked_in, from_checked_out) = (written(checked_in), written(checked_out));
    assert!(
        from_checked_in <= from_checked_out,
        "{from_checked_in} segments after a check-out, {from_checked_out} without"
    );
}

/// A replay (`--generated`): the values a batch drew — the new
/// versionable's identifier, its history's and root version's, the
/// check-in's version, frozen node and times — fed back over the same head
/// with another clock are drawn again exactly, through the trial run that
/// automatic versioning makes first, and written.
#[test]
fn a_replay_draws_every_versioning_value_again() {
    use crate::writer::content_edit::session::values::GeneratedKind;

    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_versionable(&staged, head);
    let lines = [
        add_versionable("/content/w"),
        set("/content/v", "title", "t"),
    ];
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let first = run(&staged, head, &lines);
    for kind in [GeneratedKind::Identifier, GeneratedKind::Time] {
        assert!(
            first.generated.iter().any(|value| value.kind == kind),
            "{:?}",
            first.generated
        );
    }
    let replay = stage(
        &staged,
        head,
        &operations(&lines),
        crate::writer::content_edit::pipeline::NewBinaries::Segments,
        &SessionValues::new("admin", "2030-06-07T08:09:10.011Z".to_owned())
            .with_pins(&first.generated),
        true,
        &mut || {
            Ok(RecordWriter::new(
                staged.sink(),
                crate::writer::content_edit::fixture::GENERATION,
            ))
        },
    )
    .unwrap();
    assert_eq!(replay.generated, first.generated);
    let (before, after) = (first.head_after.unwrap(), replay.head_after.unwrap());
    for at in ["/content/v", "/content/w"] {
        assert_eq!(
            value(&staged, after, at, "jcr:uuid"),
            value(&staged, before, at, "jcr:uuid")
        );
        assert_eq!(history(&staged, after, at), history(&staged, before, at));
    }
    let version = format!("{}/1.0", history(&staged, after, "/content/v"));
    assert_eq!(
        value(&staged, after, &version, "jcr:created"),
        value(&staged, before, &version, "jcr:created")
    );
    let created = value(&staged, after, &version, "jcr:created").unwrap();
    assert!(created.starts_with("2026-01-02T03:04:05."), "{created}");
}

/// Case 9 with the ABORT item already there: a COPY property changed
/// beside it still alters the frozen state, so the check-in Oak would
/// fail is reached and the batch refused (task 1210, interop V-9).
#[test]
fn a_kept_abort_item_still_refuses_a_versioned_edit_beside_it() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(&staged, head, &[&add_opv("/content/o")]);
    let head = stage_lines(&staged, head, &[&set("/content/o", "abort", "x")], false)
        .unwrap()
        .head_after
        .unwrap();
    let (code, details) = refusal(stage_lines(
        &staged,
        head,
        &[&set("/content/o", "copy", "y")],
        true,
    ));
    assert_eq!(code, "OakVersion0003", "{details}");
    // An IGNORE property beside it is no versioned edit.
    let batch = run(&staged, head, &[&set("/content/o", "ignore", "y")]);
    assert_eq!(batch.versioning, Vec::new());
}

/// A redundant binary assignment avoids a property change. The session
/// still needs a checkout for a checked-in parent (§5.2, set R).
#[test]
fn external_retry_preserves_the_checked_in_session_rule() {
    use crate::writer::content_edit::operation_tests::{Scratch, set_binary_file};
    use crate::writer::content_edit::pipeline::NewBinaries;
    use crate::writer::content_edit::{DataStore, DataStoreOptions};
    let scratch = Scratch::new("versionable-retry");
    let input = scratch.0.join("input");
    std::fs::write(&input, vec![9; 20_000]).unwrap();
    let data = DataStore::open(&DataStoreOptions::new(&scratch.0), &[]).unwrap();
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_versionable(&staged, head);
    let assign = |head| {
        stage(
            &staged,
            head,
            &[set_binary_file("/content/v", "data", &input)],
            NewBinaries::DataStore(&data),
            &SessionValues::new("admin", NOW.to_owned()),
            true,
            &mut || {
                Ok(RecordWriter::new(
                    staged.sink(),
                    crate::writer::content_edit::fixture::GENERATION,
                ))
            },
        )
        .unwrap()
    };
    let head = assign(head).head_after.unwrap();
    assert!(assign(head).head_after.is_none());
    let checked = apply(&staged, head, &[&version_op("checkin", "/content/v", "")]);
    let retry = assign(checked);
    assert_eq!(events(&retry, VersionEventKind::Checkout), ["/content/v"]);
    assert_eq!(events(&retry, VersionEventKind::Checkin).len(), 1);
}
