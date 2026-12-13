//! What `VersionHook` and `VersionablePathHook` write for the shapes of
//! §4.4 (cases 1, 2, 10–12, 14, 19, 21, 22).

use super::*;

/// Case 1: an added versionable gets its history and root version, its
/// path, and index entries — and no version.
#[test]
fn an_added_versionable_gets_a_history_and_no_version() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let batch = run(&staged, head, &[&add_versionable("/content/v")]);
    let head = batch.head_after.unwrap();
    let history = history(&staged, head, "/content/v");
    assert_eq!(
        value(&staged, head, &history, "jcr:primaryType").as_deref(),
        Some("nt:versionHistory")
    );
    assert_eq!(
        value(&staged, head, &history, "jcr:versionableUuid"),
        value(&staged, head, "/content/v", "jcr:uuid")
    );
    assert_eq!(
        values(&staged, head, &history, "jcr:mixinTypes"),
        ["rep:VersionablePaths"]
    );
    assert_eq!(
        value(&staged, head, &history, "default").as_deref(),
        Some("/content/v")
    );
    let root = format!("{history}/jcr:rootVersion");
    assert_eq!(
        value(&staged, head, &root, "jcr:created").as_deref(),
        Some(NOW)
    );
    assert_eq!(
        value(&staged, head, "/content/v", "jcr:isCheckedOut").as_deref(),
        Some("true")
    );
    assert_eq!(
        value(&staged, head, "/content/v", "jcr:baseVersion"),
        value(&staged, head, &root, "jcr:uuid")
    );
    assert_eq!(
        values(&staged, head, "/content/v", "jcr:predecessors"),
        values(&staged, head, &root, "jcr:uuid")
    );
    assert_eq!(
        value(
            &staged,
            head,
            &format!("{root}/jcr:frozenNode"),
            "jcr:frozenUuid"
        ),
        value(&staged, head, "/content/v", "jcr:uuid")
    );
    assert_eq!(versions(&staged, head, &history), Vec::<String>::new());
    assert_eq!(
        events(&batch, VersionEventKind::HistoryCreated),
        ["/content/v"]
    );
    assert_eq!(
        events(&batch, VersionEventKind::Checkin),
        Vec::<String>::new()
    );
    let uuid = value(&staged, head, &history, "jcr:uuid").unwrap();
    assert!(indexed_uuid(&staged, head, &uuid));
    let root_uuid = value(&staged, head, &root, "jcr:uuid").unwrap();
    assert!(indexed_uuid(&staged, head, &root_uuid));
    // §6.1: nodetype entries for the new version-storage nodes, none for
    // `rep:VersionablePaths` (§6.3, case 22).
    assert!(exists_at(
        &staged,
        head,
        &["oak:index", "nodetype", ":index", "nt%3AversionHistory"]
    ));
    assert!(exists_at(
        &staged,
        head,
        &["oak:index", "nodetype", ":index", "nt%3Aversion"]
    ));
    assert!(!exists_at(
        &staged,
        head,
        &["oak:index", "nodetype", ":index", "rep%3AVersionablePaths"]
    ));
    // §6.2: the versionable's references are indexed.
    assert!(exists_at(
        &staged,
        head,
        &["oak:index", "reference", ":references", &root_uuid]
    ));
}

/// Case 2: `set-mixins` adding `mix:versionable` keeps an existing
/// identifier and autocreates a missing one; either way a history and no
/// version.
#[test]
fn a_mixin_makes_a_node_versionable() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(
        &staged,
        head,
        &[
            r#"{"op":"add-node","path":"/content/r","primaryType":"nt:unstructured","mixins":["mix:referenceable"]}"#,
            r#"{"op":"add-node","path":"/content/p","primaryType":"nt:unstructured"}"#,
        ],
    );
    let uuid = value(&staged, head, "/content/r", "jcr:uuid").unwrap();
    let batch = run(
        &staged,
        head,
        &[
            r#"{"op":"set-mixins","path":"/content/r","mixins":["mix:referenceable","mix:versionable"]}"#,
            r#"{"op":"set-mixins","path":"/content/p","mixins":["mix:versionable"]}"#,
        ],
    );
    let head = batch.head_after.unwrap();
    assert_eq!(value(&staged, head, "/content/r", "jcr:uuid"), Some(uuid));
    assert!(value(&staged, head, "/content/p", "jcr:uuid").is_some());
    assert_eq!(
        events(&batch, VersionEventKind::HistoryCreated),
        ["/content/p", "/content/r"]
    );
    assert_eq!(
        events(&batch, VersionEventKind::Checkin),
        Vec::<String>::new()
    );
    for at in ["/content/p", "/content/r"] {
        let history = history(&staged, head, at);
        assert_eq!(
            value(&staged, head, &history, "default").as_deref(),
            Some(at)
        );
    }
}

/// Case 10: removing a versionable removes its history when it is empty
/// and keeps it otherwise; the intermediates stay.
#[test]
fn a_removed_versionable_loses_an_empty_history_only() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(
        &staged,
        head,
        &[
            &add_versionable("/content/empty"),
            &add_versionable("/content/kept"),
            r#"{"op":"add-node","path":"/content/tree","primaryType":"nt:unstructured"}"#,
            &add_versionable("/content/tree/a"),
            &add_versionable("/content/tree/b"),
        ],
    );
    let head = apply(
        &staged,
        head,
        &[&version_op("checkpoint", "/content/kept", "")],
    );
    let empty = history(&staged, head, "/content/empty");
    let kept = history(&staged, head, "/content/kept");
    let a = history(&staged, head, "/content/tree/a");
    let b = history(&staged, head, "/content/tree/b");
    let batch = run(
        &staged,
        head,
        &[
            r#"{"op":"remove-node","path":"/content/empty"}"#,
            r#"{"op":"remove-node","path":"/content/kept"}"#,
            r#"{"op":"remove-node","path":"/content/tree"}"#,
        ],
    );
    let head = batch.head_after.unwrap();
    assert!(node(&staged, head, &empty).is_none());
    assert!(node(&staged, head, &a).is_none());
    assert!(node(&staged, head, &b).is_none());
    assert!(node(&staged, head, &kept).is_some());
    let intermediate = &empty[..empty.rfind('/').unwrap()];
    assert!(node(&staged, head, intermediate).is_some());
    assert_eq!(events(&batch, VersionEventKind::HistoryRemoved).len(), 3);
}

/// Case 11: removing `mix:versionable` drops the version properties and
/// an empty history; a checked-in node is checked out first.
#[test]
fn removing_the_mixin_unversions_a_node() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_versionable(&staged, head);
    let history = history(&staged, head, "/content/v");
    let unversion = r#"{"op":"set-mixins","path":"/content/v","mixins":[]}"#;
    let batch = run(&staged, head, &[unversion]);
    let after = batch.head_after.unwrap();
    for property in [
        "jcr:isCheckedOut",
        "jcr:versionHistory",
        "jcr:baseVersion",
        "jcr:predecessors",
    ] {
        assert_eq!(
            value(&staged, after, "/content/v", property),
            None,
            "{property}"
        );
    }
    assert!(node(&staged, after, &history).is_none());
    let head = apply(&staged, head, &[&version_op("checkin", "/content/v", "")]);
    let batch = run(&staged, head, &[unversion]);
    assert_eq!(events(&batch, VersionEventKind::Checkout), ["/content/v"]);
    assert_eq!(
        events(&batch, VersionEventKind::Checkin),
        Vec::<String>::new()
    );
    let after = batch.head_after.unwrap();
    assert!(node(&staged, after, &history).is_some());
}

/// Case 12: a move or rename of a checked-in versionable makes no
/// version; its history's `default` path follows it.
#[test]
fn a_moved_versionable_keeps_its_history_and_gets_its_new_path() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_versionable(&staged, head);
    let head = apply(&staged, head, &[&version_op("checkin", "/content/v", "")]);
    let history = history(&staged, head, "/content/v");
    for (line, to) in [
        (
            r#"{"op":"move","from":"/content/v","to":"/content/moved"}"#,
            "/content/moved",
        ),
        (
            r#"{"op":"rename","path":"/content/v","name":"renamed"}"#,
            "/content/renamed",
        ),
    ] {
        let batch = run(&staged, head, &[line]);
        assert!(
            events(&batch, VersionEventKind::Checkin).is_empty(),
            "{line}"
        );
        assert!(
            events(&batch, VersionEventKind::Checkout).is_empty(),
            "{line}"
        );
        let after = batch.head_after.unwrap();
        assert_eq!(
            value(&staged, after, &history, "default").as_deref(),
            Some(to)
        );
        assert_eq!(versions(&staged, after, &history), ["1.0"]);
    }
}

/// Case 14: a copy of a versionable gets a new history carrying
/// `jcr:copiedFrom` (indexed as a weak reference), which the versionable
/// ancestor's history gets too; the ancestor is versioned.
#[test]
fn a_copy_of_a_versionable_records_where_it_came_from() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_versionable(&staged, head);
    let head = apply(&staged, head, &[&add_versionable("/content/w")]);
    let base = value(&staged, head, "/content/v", "jcr:baseVersion").unwrap();
    let batch = run(
        &staged,
        head,
        &[r#"{"op":"copy","from":"/content/v","to":"/content/w/copy"}"#],
    );
    let head = batch.head_after.unwrap();
    let copy = history(&staged, head, "/content/w/copy");
    assert_ne!(copy, history(&staged, head, "/content/v"));
    assert_eq!(
        value(&staged, head, &copy, "jcr:copiedFrom"),
        Some(base.clone())
    );
    let ancestor = history(&staged, head, "/content/w");
    assert_eq!(
        value(&staged, head, &ancestor, "jcr:copiedFrom"),
        Some(base.clone())
    );
    assert_eq!(
        events(&batch, VersionEventKind::Checkin),
        ["/content/w 1.0"]
    );
    assert!(exists_at(
        &staged,
        head,
        &["oak:index", "reference", ":weakreferences", &base]
    ));
}

/// Case 19: a versionable removed and another moved onto its path in
/// one save (§4.5). The old node's history stays. A checked-out node
/// moved over a checked-in one is checked out again by the save
/// (`jcr:predecessors := [jcr:baseVersion]`); a checked-in one moved over
/// a checked-out one makes the save check it in, which Oak fails with an
/// `IllegalStateException` because a checked-in node has no predecessors.
#[test]
fn a_versionable_moved_over_a_removed_one_flips_its_check_out_state() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_versionable(&staged, head);
    let head = apply(&staged, head, &[&add_versionable("/content/m")]);
    let old = history(&staged, head, "/content/v");
    let replace = [
        r#"{"op":"remove-node","path":"/content/v"}"#,
        r#"{"op":"move","from":"/content/m","to":"/content/v"}"#,
    ];
    let checked_in = apply(&staged, head, &[&version_op("checkin", "/content/v", "")]);
    let batch = run(&staged, checked_in, &replace);
    let after = batch.head_after.unwrap();
    assert!(node(&staged, after, &old).is_some());
    assert_eq!(events(&batch, VersionEventKind::Checkout), ["/content/v"]);
    assert_eq!(
        values(&staged, after, "/content/v", "jcr:predecessors"),
        values(&staged, after, "/content/v", "jcr:baseVersion")
    );
    let moved_in = apply(&staged, head, &[&version_op("checkin", "/content/m", "")]);
    let (rule, details) = refusal(stage_lines(&staged, moved_in, &replace, true));
    assert_eq!(rule, "IllegalStateException", "{details}");
    assert!(
        details.contains("Mandatory jcr:predecessors property is empty on node"),
        "{details}"
    );
}

/// Case 21: a synchronous property index sees the properties frozen into
/// version storage; a unique one refuses the check-in.
#[test]
fn property_indexes_cover_frozen_copies() {
    for unique in [false, true] {
        let definition = Node::typed("oak:QueryIndexDefinition")
            .string("type", "property")
            .names("propertyNames", &["code"])
            .boolean("unique", unique);
        let (segments, head) = initial_with(vec![("code", definition)]);
        let staged = StagedSegments::new(&segments);
        let head = with_versionable(&staged, head);
        let result = stage_lines(&staged, head, &[&set("/content/v", "code", "k")], true);
        if unique {
            let (rule, details) = refusal(result);
            assert!(details.contains("constraint 30"), "{rule}: {details}");
            continue;
        }
        let after = result.unwrap().head_after.unwrap();
        let history = history(&staged, after, "/content/v");
        let mut segments: Vec<&str> = vec!["oak:index", "code", ":index", "k"];
        segments.extend(history.split('/').filter(|part| !part.is_empty()));
        segments.extend(["1.0", "jcr:frozenNode"]);
        assert!(exists_at(&staged, after, &segments));
    }
}

/// Case 22: `VersionablePathHook` writes after the indexes, so no
/// `rep:VersionablePaths` entry reaches the `nodetype` index — neither
/// when a history is created nor when a move rewrites its path.
#[test]
fn versionable_paths_are_never_indexed() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_versionable(&staged, head);
    let key = ["oak:index", "nodetype", ":index", "rep%3AVersionablePaths"];
    assert!(!exists_at(&staged, head, &key));
    let head = apply(
        &staged,
        head,
        &[r#"{"op":"move","from":"/content/v","to":"/content/w"}"#],
    );
    assert!(!exists_at(&staged, head, &key));
    let history = history(&staged, head, "/content/w");
    assert_eq!(
        value(&staged, head, &history, "default").as_deref(),
        Some("/content/w")
    );
}

/// `VersionHook` runs before the whiteboard editors (`write-content-edits.md`
/// §1.6), so `TypeEditor` judges what it writes: a restore bringing back a
/// value frozen before its property gained a constraint fails the commit.
#[test]
fn type_editor_judges_what_a_restore_writes() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let strict = |constraint: &str, reregister: bool| {
        let cnd = format!(
            "<froe='http://example.com/froe/1.0'>\n[froe:strict]\n  - p (STRING){constraint}\n"
        );
        format!(
            r#"{{"op":"register-node-types","cnd":{},"reregisterExisting":{reregister}}}"#,
            crate::writer::content_edit::system::tests::quoted(&cnd)
        )
    };
    // The constraint's repository scan meets the index definitions too.
    let index_type = "<oak='http://jackrabbit.apache.org/oak/ns/1.0'>\n\
                      [oak:QueryIndexDefinition] > nt:unstructured\n";
    let head = apply(&staged, head, &[&cnd_line(index_type), &strict("", false)]);
    let head = apply(
        &staged,
        head,
        &[
            r#"{"op":"add-node","path":"/content/s","primaryType":"froe:strict","mixins":["mix:versionable"]}"#,
            &set("/content/s", "p", "x"),
        ],
    );
    let head = apply(
        &staged,
        head,
        &[&version_op("checkpoint", "/content/s", "")],
    );
    let head = stage_lines(
        &staged,
        head,
        &[r#"{"op":"remove-property","path":"/content/s","property":"p"}"#],
        false,
    )
    .unwrap()
    .head_after
    .unwrap();
    let head = apply(&staged, head, &[&strict(" < 'y'", true)]);
    let (rule, details) = refusal(stage_lines(
        &staged,
        head,
        &[&version_op("restore", "/content/s", r#","version":"1.0""#)],
        true,
    ));
    assert_eq!(rule, "TypeEditor", "{details}");
}

/// A copy out of version storage: one Oak fails — `TreeUtil.addChild`
/// cannot autocreate the version properties the copy drops from a frozen
/// node, a version or a history — is refused with Oak's failure; one Oak
/// accepts (the labels node) is copied as any node is
/// (`WorkspaceDelegate.WorkspaceCopy`), its labels with it.
#[test]
fn copies_out_of_version_storage_fail_as_oak_fails_or_copy() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_versionable(&staged, head);
    let head = apply(
        &staged,
        head,
        &[&version_op("checkpoint", "/content/v", "")],
    );
    let history = history(&staged, head, "/content/v");
    let copy = |from: &str| format!(r#"{{"op":"copy","from":"{from}","to":"/content/copied"}}"#);
    for from in [
        format!("{history}/1.0/jcr:frozenNode"),
        format!("{history}/1.0"),
        history.clone(),
    ] {
        let (rule, details) = refusal(stage_lines(&staged, head, &[&copy(&from)], true));
        assert_eq!(rule, "Session", "{from}: {details}");
        assert!(
            details.starts_with(
                "RepositoryException: Unable to auto-create value for /content/copied"
            ),
            "{from}: {details}"
        );
    }
    let head = apply(
        &staged,
        head,
        &[&version_op(
            "add-version-label",
            "/content/v",
            r#","version":"1.0","label":"live""#,
        )],
    );
    let labels = format!("{history}/jcr:versionLabels");
    let batch = run(&staged, head, &[&copy(&labels)]);
    assert_eq!(batch.versioning, Vec::new());
    let after = batch.head_after.unwrap();
    let copied = node(&staged, after, "/content/copied").unwrap();
    assert_eq!(
        copied.template().unwrap().primary_type.as_deref(),
        Some("nt:versionLabels")
    );
    assert_eq!(
        value(&staged, after, "/content/copied", "live"),
        value(&staged, after, &format!("{history}/1.0"), "jcr:uuid")
    );
}

/// `VersionEditor` on a node a move put back at a checked-in path, whose
/// path-derived identifier is unchanged: `propertyDeleted` fails with a
/// message naming no property; `propertyAdded` asks `getOPV` — which
/// fails for a property the node's type does not define — before it lets
/// a lock property through.
#[test]
fn the_read_only_rule_reads_as_oak_on_a_moved_in_node() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_versionable(&staged, head);
    let head = apply(
        &staged,
        head,
        &[
            &set("/content/v/c", "p", "x"),
            r#"{"op":"add-node","path":"/content/v/s","primaryType":"froe:opv"}"#,
            r#"{"op":"add-node","path":"/content/x","primaryType":"nt:unstructured"}"#,
            r#"{"op":"add-node","path":"/content/y","primaryType":"nt:unstructured"}"#,
            r#"{"op":"set","path":"/content/y","property":"jcr:lockIsDeep","value":{"type":"Boolean","value":true}}"#,
        ],
    );
    let head = apply(&staged, head, &[&version_op("checkin", "/content/v", "")]);
    let (code, details) = refusal(stage_lines(
        &staged,
        head,
        &[
            r#"{"op":"remove-node","path":"/content/v/c"}"#,
            r#"{"op":"move","from":"/content/x","to":"/content/v/c"}"#,
        ],
        false,
    ));
    assert_eq!(code, "OakVersion0001", "{details}");
    assert_eq!(details, "Cannot delete property on checked in node");
    let (code, details) = refusal(stage_lines(
        &staged,
        head,
        &[
            r#"{"op":"set-primary-type","path":"/content/y","primaryType":"froe:opv"}"#,
            r#"{"op":"remove-node","path":"/content/v/s"}"#,
            r#"{"op":"move","from":"/content/y","to":"/content/v/s"}"#,
        ],
        false,
    ));
    assert_eq!(code, "OakVersion0000", "{details}");
}

#[test]
fn an_identifier_split_inside_a_character_fails_on_its_format() {
    // Oak 1.90.0 in the pinned image: `VersionHook` places the history
    // under pairs keeping lone surrogates ("a\uD83D", "\uDE00b"), then
    // `TypeEditor` refuses the identifier — OakConstraint0012 at
    // /content/v, "Invalid UUID value in the jcr:uuid property".
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let (rule, details) = refusal(stage_lines(
        &staged,
        head,
        &[
            r#"{"op":"add-node","path":"/content/v","primaryType":"nt:unstructured","properties":{"jcr:uuid":{"type":"String","value":"a😀bcdefgh"}}}"#,
            r#"{"op":"set-mixins","path":"/content/v","mixins":["mix:versionable"]}"#,
        ],
        true,
    ));
    assert_eq!(rule, "TypeEditor", "{details}");
    assert!(
        details.starts_with("constraint 12: invalid UUID value"),
        "{details}"
    );
}
