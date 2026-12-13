//! `PermissionHook`'s removals, counters and collisions
//! (`write-access-control.md` §3.4, §3.5; interop rows A5–A7, A11) and the
//! refusal SCOPE decided (R-ac-workspace).

use crate::segment::record::RecordIdentifier;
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
    assert_eq!(children(&staged, head, POLICY), Vec::<String>::new());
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

/// Four paths whose `String.hashCode` collide, so their entries share
/// one hash node of `froe-ac-a`.
const COLLIDING: [&str; 4] = [
    "/content/AaAa",
    "/content/BBBB",
    "/content/AaBB",
    "/content/BBAa",
];

/// The colliding paths, each with its own `froe-ac-a` entry, saved at once.
fn with_collisions(staged: &StagedSegments<'_>, head: RecordIdentifier) -> RecordIdentifier {
    let head = bootstrap(staged, head);
    let mut lines = Vec::new();
    for path in COLLIDING {
        lines.push(format!(
            r#"{{"op":"add-node","path":"{path}","primaryType":"nt:unstructured"}}"#
        ));
        lines.push(add_ace(path, "froe-ac-a", true, &["jcr:read"]));
    }
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    apply(staged, head, &lines)
}

/// A hash node's own path, its children, and its principal's count.
type Layout = (String, Vec<String>, String);

/// The hash node's own path and its collision children's, each as
/// `name=rep:accessControlledPath`, sorted, with the principal's count.
fn collision_layout(staged: &StagedSegments<'_>, head: RecordIdentifier) -> Layout {
    let hash = hash_node("froe-ac-a", COLLIDING[0]);
    let own = values(staged, head, &hash, "rep:accessControlledPath").remove(0);
    let mut children: Vec<String> = children(staged, head, &hash)
        .into_iter()
        .map(|name| {
            if name.starts_with('c') {
                let acp = values(
                    staged,
                    head,
                    &format!("{hash}/{name}"),
                    "rep:accessControlledPath",
                );
                format!("{name}={}", acp[0])
            } else {
                name
            }
        })
        .collect();
    children.sort();
    let count = values(
        staged,
        head,
        &format!("{STORE}/froe-ac-a"),
        "rep:numPermissions",
    )
    .remove(0);
    (own, children, count)
}

fn remove_acls(paths: &[&str]) -> Vec<String> {
    paths
        .iter()
        .map(|path| format!(r#"{{"op":"remove-acl","path":"{path}"}}"#))
        .collect()
}

fn layout(own: &str, children: &[&str], count: &str) -> Layout {
    (
        own.to_owned(),
        children.iter().map(|child| (*child).to_owned()).collect(),
        count.to_owned(),
    )
}

/// `removePermissionEntries` promotes the hash node's first collision
/// child in enumeration order and re-attaches the others below it, in one
/// commit or across several. Every expected layout is the image's
/// (`PermissionHook` on a segment store, Oak 1.90.0).
#[test]
fn removing_a_hash_node_promotes_its_first_collision_child_as_oak_does() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_collisions(&staged, head);
    assert_eq!(
        collision_layout(&staged, head),
        layout(
            "/content/AaAa",
            &[
                "0",
                "c0=/content/AaBB",
                "c1=/content/BBAa",
                "c2=/content/BBBB"
            ],
            "4"
        )
    );
    let cases: [(&[&str], Layout); 4] = [
        (
            &["/content/AaAa"],
            layout(
                "/content/AaBB",
                &["0", "c1=/content/BBAa", "c2=/content/BBBB"],
                "3",
            ),
        ),
        (
            &["/content/AaAa", "/content/BBBB"],
            layout("/content/AaBB", &["0", "c1=/content/BBAa"], "2"),
        ),
        (
            &["/content/AaAa", "/content/BBBB", "/content/AaBB"],
            layout("/content/BBAa", &["0"], "1"),
        ),
        (
            &["/content/BBAa", "/content/AaBB"],
            layout("/content/AaAa", &["0", "c2=/content/BBBB"], "2"),
        ),
    ];
    for (removed, expected) in cases {
        let lines = remove_acls(removed);
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let after = apply(&staged, head, &lines);
        assert_eq!(collision_layout(&staged, after), expected, "{removed:?}");
    }
    // A promoted hash node, saved, loses a collision child as any other.
    let first = apply(&staged, head, &[&remove_acls(&["/content/AaAa"])[0]]);
    let second = apply(&staged, first, &[&remove_acls(&["/content/BBBB"])[0]]);
    assert_eq!(
        collision_layout(&staged, second),
        layout("/content/AaBB", &["0", "c1=/content/BBAa"], "2")
    );
}

/// The root's policy and the repository policy losing principals in one
/// commit both put their removal under the key `""`; Oak's diff reports
/// `rep:repoPolicy` after `rep:policy`, so only the repository policy's
/// removal runs and the root's lost entry stays (as in the image).
#[test]
fn losing_principals_at_the_root_and_the_repository_together_keeps_the_later_removal() {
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
    let both = apply(
        &staged,
        head,
        &[
            &keep_a("\"/\"", "jcr:read"),
            &keep_a("null", "jcr:namespaceManagement"),
        ],
    );
    assert!(exists(&staged, both, &hash_node("froe-ac-b", "/")));
    assert!(!exists(&staged, both, &hash_node("froe-ac-b", "")));
    assert_eq!(
        values(
            &staged,
            both,
            &format!("{STORE}/froe-ac-b"),
            "rep:numPermissions"
        ),
        ["1"]
    );
    assert!(exists(&staged, both, &hash_node("froe-ac-a", "/")));
    assert!(exists(&staged, both, &hash_node("froe-ac-a", "")));
    // One of them alone removes its own lost entry.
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
