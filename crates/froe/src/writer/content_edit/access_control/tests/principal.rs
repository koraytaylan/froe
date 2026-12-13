//! Principal-based policies (`write-access-control.md` §4; interop row
//! P1).

use crate::writer::content_edit::pipeline::StagedSegments;
use crate::writer::content_edit::system::tests::values;

use crate::content::property::PropertyType;
use crate::writer::content_edit::fixture::Node;

use super::{
    SERVICE, SERVICE_PATH, STORE, apply, bootstrap, children, exists, initial, initial_with_user,
    refusal, run, system_user,
};

fn add_entry(principal: &str, effective_path: &str, privileges: &str) -> String {
    format!(
        r#"{{"op":"add-principal-entry","principal":"{principal}","effectivePath":{effective_path},"privileges":{privileges}}}"#
    )
}

#[test]
fn p1_writes_the_policy_on_the_system_user() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let batch = run(
        &staged,
        head,
        &[
            &add_entry(SERVICE, r#""/content""#, r#"["jcr:read"]"#),
            &add_entry(SERVICE, "null", r#"["jcr:namespaceManagement"]"#),
        ],
    )
    .unwrap();
    assert_eq!(batch.permissions, Vec::new());
    let head = batch.head_after.unwrap();
    assert_eq!(
        values(&staged, head, SERVICE_PATH, "jcr:mixinTypes"),
        ["rep:PrincipalBasedMixin"]
    );
    let policy = format!("{SERVICE_PATH}/rep:principalPolicy");
    assert_eq!(
        values(&staged, head, &policy, "jcr:primaryType"),
        ["rep:PrincipalPolicy"]
    );
    assert_eq!(
        values(&staged, head, &policy, "rep:principalName"),
        [SERVICE]
    );
    assert_eq!(
        values(&staged, head, &policy, ":childOrder"),
        ["entry0", "entry1"]
    );
    let first = format!("{policy}/entry0");
    assert_eq!(
        values(&staged, head, &first, "rep:effectivePath"),
        ["/content"]
    );
    assert_eq!(
        values(&staged, head, &first, "rep:privileges"),
        ["jcr:read"]
    );
    let second = format!("{policy}/entry1");
    assert_eq!(values(&staged, head, &second, "rep:effectivePath"), [""]);
    assert_eq!(children(&staged, head, STORE), Vec::<String>::new());

    // Entries are not merged; removing one renumbers the rest.
    let head = apply(
        &staged,
        head,
        &[
            &add_entry(SERVICE, r#""/content""#, r#"["jcr:write"]"#),
            &format!(
                r#"{{"op":"remove-principal-entry","principal":"{SERVICE}","effectivePath":"/content","privileges":["jcr:read"]}}"#
            ),
        ],
    );
    assert_eq!(
        values(&staged, head, &policy, ":childOrder"),
        ["entry0", "entry1"]
    );
    assert_eq!(
        values(&staged, head, &format!("{policy}/entry1"), "rep:privileges"),
        ["jcr:write"]
    );
    let head = apply(
        &staged,
        head,
        &[&format!(
            r#"{{"op":"remove-principal-policy","principal":"{SERVICE}"}}"#
        )],
    );
    assert!(!exists(&staged, head, &policy));
    assert_eq!(
        values(&staged, head, SERVICE_PATH, "jcr:mixinTypes"),
        ["rep:PrincipalBasedMixin"]
    );
}

#[test]
fn principal_operations_refuse_what_oak_does_not_offer() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let (rule, _) = refusal(run(
        &staged,
        head,
        &[&add_entry("nobody", r#""/content""#, r#"["jcr:read"]"#)],
    ));
    assert_eq!(rule, "R-ac-principal");
    // A user below the filter root whose principal matches, but that is
    // not a system user: Oak's filter offers no policy for it either.
    let regular = Node::typed("rep:User").string("rep:principalName", "froe-regular");
    let (regular_segments, regular_head) = initial_with_user(regular);
    let regular_staged = StagedSegments::new(&regular_segments);
    let regular_head = bootstrap(&regular_staged, regular_head);
    let (rule, _) = refusal(run(
        &regular_staged,
        regular_head,
        &[&add_entry(
            "froe-regular",
            r#""/content""#,
            r#"["jcr:read"]"#,
        )],
    ));
    assert_eq!(rule, "R-ac-principal");
    let (rule, _) = refusal(run(
        &staged,
        head,
        &[&format!(
            r#"{{"op":"remove-principal-policy","principal":"{SERVICE}"}}"#
        )],
    ));
    assert_eq!(rule, "R-ac-api");
    let (rule, _) = refusal(run(
        &staged,
        head,
        &[&add_entry(SERVICE, r#""/content""#, r#"["jcr:nonsense"]"#)],
    ));
    assert_eq!(rule, "R-ac-api");
}

/// `Utils.hasValidRestrictions` and `Utils.readRestrictions`
/// (`oak-authorization-principalbased`): an entry without a
/// `rep:restrictions` child has no restrictions, whatever properties it
/// carries itself — so rewriting the policy gives it none.
#[test]
fn an_entry_without_a_restrictions_child_reads_no_restrictions() {
    let entry = Node::typed("rep:PrincipalEntry")
        .prop("rep:effectivePath", PropertyType::Path, "/content")
        .names("rep:privileges", &["jcr:read"])
        .string("rep:glob", "*");
    let policy = Node::typed("rep:PrincipalPolicy")
        .string("rep:principalName", SERVICE)
        .child("entry0", entry)
        .ordered();
    let user = system_user()
        .mixin("rep:PrincipalBasedMixin")
        .child("rep:principalPolicy", policy);
    let (segments, head) = initial_with_user(user);
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(
        &staged,
        head,
        &[&add_entry(SERVICE, r#""/content""#, r#"["jcr:write"]"#)],
    );
    let policy = format!("{SERVICE_PATH}/rep:principalPolicy");
    assert_eq!(
        values(&staged, head, &policy, ":childOrder"),
        ["entry0", "entry1"]
    );
    assert!(!exists(
        &staged,
        head,
        &format!("{policy}/entry0/rep:restrictions")
    ));
    assert_eq!(
        values(&staged, head, &format!("{policy}/entry0"), "rep:glob"),
        Vec::<String>::new()
    );
}
