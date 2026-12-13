//! The node-based operations (`write-access-control.md` §2.3–§2.6, §5.2;
//! interop rows A1–A4, A8–A10) and the session API's refusals.

use crate::writer::content_edit::pipeline::StagedSegments;
use crate::writer::content_edit::system::tests::values;

use super::{
    STORE, add_ace, add_ace_restricted, apply, bootstrap, children, entry_fields, entry_line,
    exists, hash_node, initial, refusal, run,
};

const ACL: &str = "/content/acl";
const POLICY: &str = "/content/acl/rep:policy";

/// The A1 batch: two entries for `froe-ac-a`, one for `froe-ac-b`.
pub(super) fn a1_lines() -> Vec<String> {
    vec![
        add_ace(ACL, "froe-ac-a", true, &["jcr:read", "jcr:write"]),
        add_ace_restricted(
            ACL,
            "froe-ac-b",
            false,
            &["jcr:removeNode"],
            r#"{"rep:glob":{"type":"String","value":"/x"}}"#,
        ),
        add_ace_restricted(
            ACL,
            "froe-ac-a",
            true,
            &["jcr:read"],
            r#"{"rep:ntNames":{"type":"Name","values":["nt:file"]}}"#,
        ),
    ]
}

/// The store after bootstrap and the A1 batch.
pub(super) fn with_a1(
    staged: &StagedSegments<'_>,
    head: crate::segment::record::RecordIdentifier,
) -> crate::segment::record::RecordIdentifier {
    let head = bootstrap(staged, head);
    let lines = a1_lines();
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    apply(staged, head, &lines)
}

#[test]
fn a1_writes_the_acl_and_its_permission_entries() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let lines = a1_lines();
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let batch = run(&staged, head, &lines).unwrap();
    let head = batch.head_after.unwrap();
    assert_eq!(
        values(&staged, head, ACL, "jcr:mixinTypes"),
        ["rep:AccessControllable"]
    );
    assert_eq!(
        values(&staged, head, ACL, ":childOrder"),
        ["child", "rep:policy"]
    );
    assert_eq!(
        values(&staged, head, POLICY, "jcr:primaryType"),
        ["rep:ACL"]
    );
    assert_eq!(
        values(&staged, head, POLICY, ":childOrder"),
        ["allow", "deny1", "allow2"]
    );
    let allow = format!("{POLICY}/allow");
    assert_eq!(
        values(&staged, head, &allow, "jcr:primaryType"),
        ["rep:GrantACE"]
    );
    assert_eq!(
        values(&staged, head, &allow, "rep:principalName"),
        ["froe-ac-a"]
    );
    assert_eq!(
        values(&staged, head, &allow, "rep:privileges"),
        ["jcr:write", "jcr:read"]
    );
    assert!(!exists(&staged, head, &format!("{allow}/rep:restrictions")));
    assert_a1_restrictions(&staged, head);
    assert_a1_store(&staged, head);
    for principal in ["froe-ac-a", "froe-ac-b"] {
        let principal_node = format!("{STORE}/{principal}");
        assert_eq!(
            values(&staged, head, &principal_node, "jcr:primaryType"),
            ["rep:PermissionStore"]
        );
        assert_eq!(
            values(&staged, head, &principal_node, "rep:numPermissions"),
            ["1"]
        );
    }
    assert_eq!(batch.permissions.len(), 2);
    assert!(
        batch
            .changes
            .iter()
            .any(|change| change.path.as_str().starts_with(STORE))
    );
}

fn assert_a1_restrictions(
    staged: &StagedSegments<'_>,
    head: crate::segment::record::RecordIdentifier,
) {
    let deny = format!("{POLICY}/deny1");
    assert_eq!(
        values(staged, head, &deny, "jcr:primaryType"),
        ["rep:DenyACE"]
    );
    assert_eq!(
        values(
            staged,
            head,
            &format!("{deny}/rep:restrictions"),
            "rep:glob"
        ),
        ["/x"]
    );
    let restricted = format!("{POLICY}/allow2/rep:restrictions");
    assert_eq!(
        values(staged, head, &restricted, "jcr:primaryType"),
        ["rep:Restrictions"]
    );
    assert_eq!(
        values(staged, head, &restricted, "rep:ntNames"),
        ["nt:file"]
    );
}

fn assert_a1_store(staged: &StagedSegments<'_>, head: crate::segment::record::RecordIdentifier) {
    let a = hash_node("froe-ac-a", ACL);
    assert_eq!(values(staged, head, &a, "rep:accessControlledPath"), [ACL]);
    assert_eq!(children(staged, head, &a).len(), 2);
    assert_eq!(
        values(staged, head, &format!("{a}/0"), "rep:isAllow"),
        ["true"]
    );
    assert_eq!(
        values(staged, head, &format!("{a}/0"), "rep:privileges"),
        ["255"]
    );
    assert_eq!(
        values(staged, head, &format!("{a}/2"), "rep:privileges"),
        ["3"]
    );
    assert_eq!(
        values(staged, head, &format!("{a}/2"), "rep:ntNames"),
        ["nt:file"]
    );
    let b = hash_node("froe-ac-b", ACL);
    assert_eq!(
        values(staged, head, &format!("{b}/1"), "rep:isAllow"),
        ["false"]
    );
    assert_eq!(
        values(staged, head, &format!("{b}/1"), "rep:privileges"),
        ["128"]
    );
    assert_eq!(values(staged, head, &format!("{b}/1"), "rep:glob"), ["/x"]);
}

#[test]
fn a2_merges_into_the_entry_without_restrictions() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_a1(&staged, head);
    let head = apply(
        &staged,
        head,
        &[&add_ace(ACL, "froe-ac-a", true, &["jcr:versionManagement"])],
    );
    assert_eq!(
        values(&staged, head, POLICY, ":childOrder"),
        ["allow", "deny1", "allow2"]
    );
    let mut names = values(&staged, head, &format!("{POLICY}/allow"), "rep:privileges");
    names.sort();
    assert_eq!(names, ["jcr:read", "jcr:versionManagement", "jcr:write"]);
    let entry = format!("{}/0", hash_node("froe-ac-a", ACL));
    assert_eq!(
        values(&staged, head, &entry, "rep:privileges"),
        [(255 + 2048).to_string()]
    );
}

#[test]
fn a3_adjusts_the_complementary_entry_and_appends() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_a1(&staged, head);
    let head = apply(
        &staged,
        head,
        &[&add_ace(ACL, "froe-ac-a", false, &["jcr:write"])],
    );
    assert_eq!(
        values(&staged, head, POLICY, ":childOrder"),
        ["allow", "deny1", "allow2", "deny3"]
    );
    assert_eq!(
        values(&staged, head, &format!("{POLICY}/allow"), "rep:privileges"),
        ["jcr:read"]
    );
    assert_eq!(
        values(&staged, head, &format!("{POLICY}/deny3"), "rep:privileges"),
        ["jcr:write"]
    );
    let a = hash_node("froe-ac-a", ACL);
    assert_eq!(
        values(&staged, head, &format!("{a}/3"), "rep:isAllow"),
        ["false"]
    );
}

#[test]
fn a4_repeating_an_entry_changes_nothing() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_a1(&staged, head);
    let batch = run(
        &staged,
        head,
        &[&add_ace(ACL, "froe-ac-a", true, &["jcr:read", "jcr:write"])],
    )
    .unwrap();
    assert!(batch.head_after.is_none() || batch.changes.is_empty());
    assert_eq!(batch.permissions, Vec::new());
}

#[test]
fn a8_writes_the_repository_and_the_root_policy() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(
        &staged,
        head,
        &[
            &add_ace("null", "froe-ac-a", true, &["jcr:namespaceManagement"]),
            &add_ace("/", "froe-ac-b", true, &["jcr:read"]),
        ],
    );
    let mut mixins = values(&staged, head, "/", "jcr:mixinTypes");
    mixins.sort();
    assert_eq!(
        mixins,
        ["rep:AccessControllable", "rep:RepoAccessControllable"]
    );
    assert_eq!(
        values(&staged, head, "/", ":childOrder"),
        [
            "jcr:system",
            "content",
            "home",
            "rep:repoPolicy",
            "rep:policy"
        ]
    );
    assert_eq!(
        values(&staged, head, "/rep:repoPolicy/allow", "rep:privileges"),
        ["jcr:namespaceManagement"]
    );
    let repository = format!("{STORE}/froe-ac-a/0");
    assert_eq!(
        values(&staged, head, &repository, "rep:accessControlledPath"),
        [""]
    );
    let root = format!("{STORE}/froe-ac-b/47");
    assert_eq!(
        values(&staged, head, &root, "rep:accessControlledPath"),
        ["/"]
    );
    assert_eq!(
        values(&staged, head, &format!("{root}/0"), "rep:privileges"),
        ["3"]
    );
}

#[test]
fn a9_jcr_all_is_one_name_and_stored_dynamically() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(
        &staged,
        head,
        &[&add_ace(ACL, "froe-ac-a", true, &["jcr:all"])],
    );
    assert_eq!(
        values(&staged, head, &format!("{POLICY}/allow"), "rep:privileges"),
        ["jcr:all"]
    );
    let entry = format!("{}/0", hash_node("froe-ac-a", ACL));
    assert_eq!(values(&staged, head, &entry, "rep:privileges"), ["-1"]);
}

#[test]
fn a10_principal_names_are_escaped_in_the_store() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(
        &staged,
        head,
        &[&add_ace(ACL, "froe:ac/c", true, &["jcr:read"])],
    );
    assert!(exists(&staged, head, &hash_node("froe%3Aac%2Fc", ACL)));
    assert_eq!(
        values(
            &staged,
            head,
            &format!("{POLICY}/allow"),
            "rep:principalName"
        ),
        ["froe:ac/c"]
    );
}

#[test]
fn an_operation_followed_by_its_removal_leaves_the_store_untouched() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let batch = run(
        &staged,
        head,
        &[
            &add_ace(ACL, "froe-ac-a", true, &["jcr:read"]),
            r#"{"op":"remove-acl","path":"/content/acl"}"#,
        ],
    )
    .unwrap();
    assert_eq!(batch.permissions, Vec::new());
    let head = batch.head_after.unwrap();
    assert!(!exists(&staged, head, &format!("{STORE}/froe-ac-a")));
    assert_eq!(
        values(&staged, head, ACL, "jcr:mixinTypes"),
        ["rep:AccessControllable"]
    );
}

#[test]
fn the_session_api_refuses_what_its_calls_throw() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_a1(&staged, head);
    let glob = r#"{"rep:glob":{"type":"String","value":"/x"}}"#;
    for (line, expected) in [
        (
            add_ace(ACL, "froe-ac-a", true, &["jcr:nonsense"]),
            "Unknown privilege",
        ),
        (add_ace(ACL, "froe-ac-a", true, &[]), "empty"),
        (
            add_ace(ACL, "froe-ac-a", true, &["rep:testAbstract"]),
            "abstract",
        ),
        (add_ace(ACL, "", true, &["jcr:read"]), "principal"),
        (
            add_ace_restricted("null", "froe-ac-a", true, &["jcr:read"], glob),
            "Unsupported restriction",
        ),
        (
            add_ace_restricted(
                ACL,
                "froe-ac-a",
                true,
                &["jcr:read"],
                r#"{"rep:unknown":{"type":"String","value":"x"}}"#,
            ),
            "rep:unknown",
        ),
        (
            add_ace("/content/missing", "froe-ac-a", true, &["jcr:read"]),
            "PathNotFoundException",
        ),
        (
            add_ace(POLICY, "froe-ac-a", true, &["jcr:read"]),
            "access control content",
        ),
        (
            entry_line("remove-ace", ACL, "froe-ac-c", true, &["jcr:read"], ""),
            "",
        ),
        (
            r#"{"op":"remove-acl","path":"/content/tree"}"#.to_owned(),
            "No policy to remove",
        ),
        (
            format!(
                r#"{{"op":"order-ace","path":"{ACL}","entry":{{{}}},"before":null}}"#,
                entry_fields("froe-ac-c", true, &["jcr:read"])
            ),
            "",
        ),
    ] {
        let (rule, details) = refusal(run(&staged, head, &[&line]));
        assert_eq!(rule, "R-ac-api", "{line}: {details}");
        assert!(details.contains(expected), "{line}: {details}");
    }
}

#[test]
fn a_policy_child_without_the_mixin_is_not_controllable() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(
        &staged,
        head,
        &[
            r#"{"op":"add-node","path":"/content/tree/other/rep:policy","primaryType":"nt:unstructured"}"#,
        ],
    );
    let (rule, _) = refusal(run(
        &staged,
        head,
        &[&add_ace(
            "/content/tree/other",
            "froe-ac-a",
            true,
            &["jcr:read"],
        )],
    ));
    assert_eq!(rule, "R-ac-not-controllable");
}

#[test]
fn remove_ace_and_order_ace_rename_by_position() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = with_a1(&staged, head);
    let order = format!(
        r#"{{"op":"order-ace","path":"{ACL}","entry":{{{},"restrictions":{{"rep:ntNames":{{"type":"Name","values":["nt:file"]}}}}}},"before":{{{}}}}}"#,
        entry_fields("froe-ac-a", true, &["jcr:read"]),
        entry_fields("froe-ac-a", true, &["jcr:read", "jcr:write"])
    );
    let head = apply(&staged, head, &[&order]);
    assert_eq!(
        values(&staged, head, POLICY, ":childOrder"),
        ["allow", "allow1", "deny2"]
    );
    assert_eq!(
        values(
            &staged,
            head,
            &format!("{POLICY}/allow/rep:restrictions"),
            "rep:ntNames"
        ),
        ["nt:file"]
    );
}

#[test]
fn the_internal_entry_api_writes_what_add_ace_writes() {
    use crate::writer::content_edit::fixture::{GENERATION, path};
    use crate::writer::content_edit::model::AccessControlEntry;
    use crate::writer::content_edit::system::content_root;
    use crate::writer::content_edit::tree::EditTree;
    use crate::writer::record_writer::RecordWriter;

    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let root = content_root(&staged, head).unwrap().record_identifier();
    let mut tree = EditTree::over_root(&staged, head, root).unwrap();
    tree.add_access_control_entry(
        Some(&path(ACL)),
        &AccessControlEntry {
            principal: "froe-ac-a".to_owned(),
            allow: true,
            privileges: vec!["jcr:read".to_owned()],
            restrictions: Vec::new(),
        },
    )
    .unwrap();
    let mut writer = RecordWriter::new(staged.sink(), GENERATION);
    let written = tree.write(&mut writer).unwrap().unwrap();
    writer.finish().unwrap();
    let through_operation = apply(
        &staged,
        head,
        &[&add_ace(ACL, "froe-ac-a", true, &["jcr:read"])],
    );
    for name in ["jcr:mixinTypes", ":childOrder"] {
        assert_eq!(
            values(&staged, written.head, ACL, name),
            values(&staged, through_operation, ACL, name)
        );
    }
    assert_eq!(
        values(
            &staged,
            written.head,
            &format!("{POLICY}/allow"),
            "rep:privileges"
        ),
        ["jcr:read"]
    );
}
