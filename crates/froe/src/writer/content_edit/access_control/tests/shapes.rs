//! Generic operations on access-control content
//! (`write-access-control.md` §3.7, §5.1; interop rows S1–S6 and the
//! session's refusals).

use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::pipeline::StagedSegments;
use crate::writer::content_edit::system::tests::values;

use super::policies::with_a1;
use super::{STORE, add_ace, apply, bootstrap, exists, hash_node, initial, refusal, run};

/// The store with policies on `/content/tree/a` and `/content/tree/a/b`.
fn with_tree(staged: &StagedSegments<'_>, head: RecordIdentifier) -> RecordIdentifier {
    let head = bootstrap(staged, head);
    apply(
        staged,
        head,
        &[
            &add_ace("/content/tree/a", "froe-ac-a", true, &["jcr:read"]),
            &add_ace("/content/tree/a/b", "froe-ac-a", false, &["jcr:write"]),
        ],
    )
}

fn count(staged: &StagedSegments<'_>, head: RecordIdentifier) -> Vec<String> {
    values(
        staged,
        head,
        &format!("{STORE}/froe-ac-a"),
        "rep:numPermissions",
    )
}

/// Asserts the store holds entries for exactly `present` and none for
/// `absent`.
fn assert_store(
    staged: &StagedSegments<'_>,
    head: RecordIdentifier,
    present: &[&str],
    absent: &[&str],
) {
    for path in present {
        let hash = hash_node("froe-ac-a", path);
        assert_eq!(
            values(staged, head, &hash, "rep:accessControlledPath"),
            [*path],
            "{path}"
        );
        assert!(exists(staged, head, &format!("{hash}/0")), "{path}");
    }
    for path in absent {
        assert!(
            !exists(staged, head, &hash_node("froe-ac-a", path)),
            "{path}"
        );
    }
}

#[test]
fn s1_a_move_rewrites_the_store_at_the_new_paths() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_tree(&staged, head);
    assert_eq!(count(&staged, head), ["2"]);
    let head = apply(
        &staged,
        head,
        &[r#"{"op":"move","from":"/content/tree","to":"/content/moved"}"#],
    );
    assert_store(
        &staged,
        head,
        &["/content/moved/a", "/content/moved/a/b"],
        &["/content/tree/a", "/content/tree/a/b"],
    );
    assert_eq!(count(&staged, head), ["2"]);
}

#[test]
fn s2_a_rename_rewrites_the_store_and_keeps_the_position() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_tree(&staged, head);
    let head = apply(
        &staged,
        head,
        &[r#"{"op":"rename","path":"/content/tree/a","name":"z"}"#],
    );
    assert_eq!(
        values(&staged, head, "/content/tree", ":childOrder"),
        ["z", "other"]
    );
    assert_store(
        &staged,
        head,
        &["/content/tree/z", "/content/tree/z/b"],
        &["/content/tree/a", "/content/tree/a/b"],
    );
}

#[test]
fn s3_a_copy_writes_entries_at_the_copy() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_tree(&staged, head);
    let head = apply(
        &staged,
        head,
        &[r#"{"op":"copy","from":"/content/tree","to":"/content/tree-copy"}"#],
    );
    assert_eq!(
        values(
            &staged,
            head,
            "/content/tree-copy/a/rep:policy",
            ":childOrder"
        ),
        ["allow"]
    );
    assert_store(
        &staged,
        head,
        &[
            "/content/tree/a",
            "/content/tree/a/b",
            "/content/tree-copy/a",
            "/content/tree-copy/a/b",
        ],
        &[],
    );
    assert_eq!(count(&staged, head), ["4"]);
}

#[test]
fn s4_removing_a_subtree_removes_its_entries() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_tree(&staged, head);
    let head = apply(
        &staged,
        head,
        &[r#"{"op":"remove-node","path":"/content/tree"}"#],
    );
    assert_store(
        &staged,
        head,
        &[],
        &["/content/tree/a", "/content/tree/a/b"],
    );
    assert_eq!(count(&staged, head), ["0"]);
}

#[test]
fn s5_dropping_the_mixin_drops_the_policy() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_tree(&staged, head);
    let head = apply(
        &staged,
        head,
        &[r#"{"op":"set-mixins","path":"/content/tree/a","mixins":[]}"#],
    );
    assert!(!exists(&staged, head, "/content/tree/a/rep:policy"));
    assert_store(&staged, head, &["/content/tree/a/b"], &["/content/tree/a"]);
}

#[test]
fn s6_a_bare_policy_node_is_accepted_without_store_change() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_a1(&staged, head);
    let head = apply(
        &staged,
        head,
        &[r#"{"op":"remove-acl","path":"/content/acl"}"#],
    );
    let batch = run(
        &staged,
        head,
        &[r#"{"op":"add-node","path":"/content/acl/rep:policy","primaryType":"rep:ACL"}"#],
    )
    .unwrap();
    assert_eq!(batch.permissions, Vec::new());
    let head = batch.head_after.unwrap();
    assert_eq!(
        values(&staged, head, "/content/acl/rep:policy", ":childOrder"),
        Vec::<String>::new()
    );
    assert!(exists(&staged, head, "/content/acl/rep:policy"));
}

#[test]
fn the_session_refuses_generic_operations_on_protected_items() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_a1(&staged, head);
    for line in [
        r#"{"op":"set","path":"/content/acl/rep:policy/allow","property":"rep:principalName","value":{"type":"String","value":"x"}}"#,
        r#"{"op":"remove-property","path":"/content/acl/rep:policy/allow","property":"rep:principalName"}"#,
        r#"{"op":"remove-node","path":"/content/acl/rep:policy"}"#,
        r#"{"op":"add-node","path":"/content/acl/rep:policy/allow9","primaryType":"rep:GrantACE"}"#,
        r#"{"op":"move","from":"/content/acl/rep:policy/allow","to":"/content/acl/allow"}"#,
        r#"{"op":"rename","path":"/content/acl/rep:policy","name":"other"}"#,
        r#"{"op":"order-before","path":"/content/acl/rep:policy/allow2","before":"allow"}"#,
    ] {
        let (rule, details) = refusal(run(&staged, head, &[line]));
        assert_eq!(rule, "Session", "{line}: {details}");
        assert!(details.contains("protected"), "{line}: {details}");
    }
}

#[test]
fn ordering_the_policy_among_its_siblings_is_accepted() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_a1(&staged, head);
    let head = apply(
        &staged,
        head,
        &[r#"{"op":"order-before","path":"/content/acl/rep:policy","before":"child"}"#],
    );
    assert_eq!(
        values(&staged, head, "/content/acl", ":childOrder"),
        ["rep:policy", "child"]
    );
}

#[test]
fn the_permission_store_stays_closed_to_operations() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_a1(&staged, head);
    // As in the image: the session finds the principal's node protected,
    // and the access-control manager refuses a policy on the store.
    let (rule, details) = refusal(run(
        &staged,
        head,
        &[r#"{"op":"remove-node","path":"/jcr:system/rep:permissionStore/default/froe-ac-a"}"#],
    ));
    assert_eq!(rule, "Session", "{details}");
    assert!(
        details.contains("ConstraintViolationException"),
        "{details}"
    );
    let (rule, details) = refusal(run(
        &staged,
        head,
        &[&add_ace(
            "/jcr:system/rep:permissionStore/default",
            "froe-ac-a",
            true,
            &["jcr:read"],
        )],
    ));
    assert!(
        details.contains("AccessControlException: Tree /jcr:system/rep:permissionStore/default defines access control content."),
        "{rule}: {details}"
    );
}
