//! Principal-based policies (`write-access-control.md` §4; interop row
//! P1).

use crate::writer::content_edit::pipeline::StagedSegments;
use crate::writer::content_edit::system::tests::values;

use super::{
    SERVICE, SERVICE_PATH, STORE, apply, bootstrap, children, exists, initial, refusal, run,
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
    assert!(batch.permissions.is_empty());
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
    assert!(children(&staged, head, STORE).is_empty());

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
