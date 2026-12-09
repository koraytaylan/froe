//! `PermissionHook`'s removals, counters and collisions
//! (`write-access-control.md` §3.4, §3.5; interop rows A5–A7, A11) and the
//! refusals SCOPE decided (R-ac-root, R-ac-collision, R-ac-workspace).

use crate::writer::content_edit::access_control::permission_store::PermissionChangeKind;
use crate::writer::content_edit::pipeline::StagedSegments;
use crate::writer::content_edit::system::tests::values;

use super::policies::with_a1;
use super::{
    STORE, add_ace, apply, bootstrap, children, entry_fields, entry_line, exists, hash_node,
    initial, initial_without_workspace, refusal, run,
};

const ACL: &str = "/content/acl";
const POLICY: &str = "/content/acl/rep:policy";

#[test]
fn a5_reorders_then_removes_a_principal() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_a1(&staged, head);
    let order = format!(
        r#"{{"op":"order-ace","path":"{ACL}","entry":{{{},"restrictions":{{"rep:ntNames":{{"type":"Name","values":["nt:file"]}}}}}},"before":{{{}}}}}"#,
        entry_fields("froe-ac-a", true, &["jcr:read"]),
        entry_fields("froe-ac-a", true, &["jcr:read", "jcr:write"])
    );
    let remove = entry_line(
        "remove-ace",
        ACL,
        "froe-ac-b",
        false,
        &["jcr:removeNode"],
        r#"{"rep:glob":{"type":"String","value":"/x"}}"#,
    );
    let batch = run(&staged, head, &[&order, &remove]).unwrap();
    let head = batch.head_after.unwrap();
    assert_eq!(
        values(&staged, head, POLICY, ":childOrder"),
        ["allow", "allow1"]
    );
    let a = hash_node("froe-ac-a", ACL);
    let mut entries = children(&staged, head, &a);
    entries.sort();
    assert_eq!(entries, ["0", "1"]);
    assert_eq!(
        values(&staged, head, &format!("{a}/0"), "rep:ntNames"),
        ["nt:file"]
    );
    assert_eq!(
        values(&staged, head, &format!("{a}/1"), "rep:privileges"),
        ["255"]
    );
    assert!(!exists(&staged, head, &hash_node("froe-ac-b", ACL)));
    assert_eq!(
        values(
            &staged,
            head,
            &format!("{STORE}/froe-ac-b"),
            "rep:numPermissions"
        ),
        ["0"]
    );
    assert_eq!(
        values(
            &staged,
            head,
            &format!("{STORE}/froe-ac-a"),
            "rep:numPermissions"
        ),
        ["1"]
    );
    assert!(batch.permissions.iter().any(|change| {
        change.kind == PermissionChangeKind::Removed && change.principal == "froe-ac-b"
    }));
}

#[test]
fn a6_an_empty_acl_removes_every_principal() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_a1(&staged, head);
    let head = apply(
        &staged,
        head,
        &[r#"{"op":"set-acl","path":"/content/acl","entries":[]}"#],
    );
    assert!(exists(&staged, head, POLICY));
    assert!(children(&staged, head, POLICY).is_empty());
    for principal in ["froe-ac-a", "froe-ac-b"] {
        assert!(!exists(&staged, head, &hash_node(principal, ACL)));
        assert_eq!(
            values(
                &staged,
                head,
                &format!("{STORE}/{principal}"),
                "rep:numPermissions"
            ),
            ["0"]
        );
    }
}

#[test]
fn a7_removing_the_acl_keeps_the_mixin() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_a1(&staged, head);
    let head = apply(
        &staged,
        head,
        &[r#"{"op":"remove-acl","path":"/content/acl"}"#],
    );
    assert!(!exists(&staged, head, POLICY));
    assert_eq!(
        values(&staged, head, ACL, "jcr:mixinTypes"),
        ["rep:AccessControllable"]
    );
    assert_eq!(values(&staged, head, ACL, ":childOrder"), ["child"]);
    assert!(!exists(&staged, head, &hash_node("froe-ac-a", ACL)));
}

#[test]
fn a11_colliding_paths_share_a_hash_node_and_promote_on_removal() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(
        &staged,
        head,
        &[
            &add_ace("/content/Aa", "froe-ac-a", true, &["jcr:read"]),
            &add_ace("/content/BB", "froe-ac-a", true, &["jcr:read"]),
        ],
    );
    let hash = hash_node("froe-ac-a", "/content/Aa");
    assert_eq!(hash, hash_node("froe-ac-a", "/content/BB"));
    let at_hash = values(&staged, head, &hash, "rep:accessControlledPath");
    let at_collision = values(
        &staged,
        head,
        &format!("{hash}/c0"),
        "rep:accessControlledPath",
    );
    let mut both = [at_hash.clone(), at_collision].concat();
    both.sort();
    assert_eq!(both, ["/content/Aa", "/content/BB"]);
    assert_eq!(
        values(
            &staged,
            head,
            &format!("{STORE}/froe-ac-a"),
            "rep:numPermissions"
        ),
        ["2"]
    );
    let removed = &at_hash[0];
    let kept = if removed == "/content/Aa" {
        "/content/BB"
    } else {
        "/content/Aa"
    };
    let head = apply(
        &staged,
        head,
        &[&format!(r#"{{"op":"remove-acl","path":"{removed}"}}"#)],
    );
    assert_eq!(
        values(&staged, head, &hash, "rep:accessControlledPath"),
        [kept]
    );
    assert!(!exists(&staged, head, &format!("{hash}/c0")));
    assert!(exists(&staged, head, &format!("{hash}/0")));
    assert_eq!(
        values(
            &staged,
            head,
            &format!("{STORE}/froe-ac-a"),
            "rep:numPermissions"
        ),
        ["1"]
    );
}

#[test]
fn removing_a_hash_node_with_two_collision_children_is_refused() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let paths = ["/content/AaAa", "/content/BBBB", "/content/AaBB"];
    let mut lines = Vec::new();
    for path in paths {
        lines.push(format!(
            r#"{{"op":"add-node","path":"{path}","primaryType":"nt:unstructured"}}"#
        ));
        lines.push(add_ace(path, "froe-ac-a", true, &["jcr:read"]));
    }
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let head = apply(&staged, head, &lines);
    let hash = hash_node("froe-ac-a", paths[0]);
    assert_eq!(children(&staged, head, &hash).len(), 3);
    let at_hash = values(&staged, head, &hash, "rep:accessControlledPath");
    let (rule, _) = refusal(run(
        &staged,
        head,
        &[&format!(r#"{{"op":"remove-acl","path":"{}"}}"#, at_hash[0])],
    ));
    assert_eq!(rule, "R-ac-collision");
    let collision = values(
        &staged,
        head,
        &format!("{hash}/c0"),
        "rep:accessControlledPath",
    );
    let head = apply(
        &staged,
        head,
        &[&format!(
            r#"{{"op":"remove-acl","path":"{}"}}"#,
            collision[0]
        )],
    );
    assert!(!exists(&staged, head, &format!("{hash}/c0")));
}

#[test]
fn losing_principals_at_the_root_and_the_repository_together_is_refused() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(
        &staged,
        head,
        &[
            &add_ace("/", "froe-ac-a", true, &["jcr:read"]),
            &add_ace("/", "froe-ac-b", true, &["jcr:read"]),
            &add_ace("null", "froe-ac-a", true, &["jcr:namespaceManagement"]),
            &add_ace("null", "froe-ac-b", true, &["jcr:namespaceManagement"]),
        ],
    );
    let keep_a = |path: &str, privilege: &str| {
        format!(
            r#"{{"op":"set-acl","path":{path},"entries":[{{{}}}]}}"#,
            entry_fields("froe-ac-a", true, &[privilege])
        )
    };
    let (rule, _) = refusal(run(
        &staged,
        head,
        &[
            &keep_a("\"/\"", "jcr:read"),
            &keep_a("null", "jcr:namespaceManagement"),
        ],
    ));
    assert_eq!(rule, "R-ac-root");
    // One of them alone is accepted.
    let head = apply(&staged, head, &[&keep_a("\"/\"", "jcr:read")]);
    assert!(!exists(&staged, head, &hash_node("froe-ac-b", "/")));
    assert!(exists(&staged, head, &hash_node("froe-ac-b", "")));
}

#[test]
fn a_missing_permission_root_is_refused() {
    let (segments, head) = initial_without_workspace();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let (rule, _) = refusal(run(
        &staged,
        head,
        &[&add_ace(ACL, "froe-ac-a", true, &["jcr:read"])],
    ));
    assert_eq!(rule, "R-ac-workspace");
}

#[test]
fn a_new_hash_node_of_an_existing_principal_counts_up() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_a1(&staged, head);
    let head = apply(
        &staged,
        head,
        &[&add_ace("/content/tree", "froe-ac-a", true, &["jcr:read"])],
    );
    assert_eq!(
        values(
            &staged,
            head,
            &format!("{STORE}/froe-ac-a"),
            "rep:numPermissions"
        ),
        ["2"]
    );
}
