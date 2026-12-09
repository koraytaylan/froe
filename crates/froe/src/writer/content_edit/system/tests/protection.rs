//! What a session may edit under `/jcr:system` (§1.4) and the place of
//! registrations in a batch (§5).

use super::{StagedSegments, apply, bootstrap, initial, node, operations, refusal, run, values};

#[test]
fn protected_subtrees_and_the_permission_store_are_refused() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let cases = [
        (
            r#"{"op":"set","path":"/jcr:system/jcr:nodeTypes/nt:folder","property":"x","value":{"type":"String","value":"y"}}"#,
            "R-system-protected",
        ),
        (
            r#"{"op":"add-node","path":"/jcr:system/rep:privileges/x","primaryType":"rep:Privilege"}"#,
            "R-system-protected",
        ),
        (
            r#"{"op":"remove-node","path":"/jcr:system/jcr:versionStorage"}"#,
            "R-system-protected",
        ),
        (
            r#"{"op":"move","from":"/content","to":"/jcr:system/jcr:versionStorage/content"}"#,
            "R-system-protected",
        ),
        (
            r#"{"op":"set","path":"/jcr:system/rep:permissionStore","property":"x","value":{"type":"String","value":"y"}}"#,
            "R-permission-store",
        ),
        (
            r#"{"op":"remove-node","path":"/jcr:system/rep:permissionStore"}"#,
            "R-permission-store",
        ),
    ];
    for (line, rule) in cases {
        let (found, operation, details) = refusal(run(&staged, head, &operations(&[line])));
        assert_eq!((found, operation), (rule, Some(0)), "{line}: {details}");
    }
}

#[test]
fn unprotected_system_items_are_edited_as_content() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(
        &staged,
        head,
        &[
            r#"{"op":"set-mixins","path":"/jcr:system","mixins":["mix:title"]}"#,
            r#"{"op":"set","path":"/jcr:system","property":"jcr:title","value":{"type":"String","value":"System"}}"#,
            r#"{"op":"add-node","path":"/jcr:system/extra","primaryType":"nt:unstructured"}"#,
            r#"{"op":"add-node","path":"/jcr:system/jcr:configurations","primaryType":"nt:unstructured"}"#,
            r#"{"op":"order-before","path":"/jcr:system/extra","before":"jcr:nodeTypes"}"#,
        ],
    );
    assert_eq!(
        values(&staged, head, "/jcr:system", "jcr:title"),
        ["System"]
    );
    assert!(node(&staged, head, "/jcr:system/extra").is_some());
    assert!(node(&staged, head, "/jcr:system/jcr:configurations").is_some());
}

#[test]
fn a_registration_after_a_content_operation_is_refused() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let batch = run(
        &staged,
        head,
        &operations(&[
            r#"{"op":"test","path":"/content","exists":true}"#,
            r#"{"op":"register-namespace","prefix":"ex","uri":"http://example.com/ns/1.0"}"#,
            r#"{"op":"add-node","path":"/content/a","primaryType":"nt:unstructured"}"#,
            r#"{"op":"register-namespace","prefix":"ey","uri":"http://example.com/ns/2.0"}"#,
        ]),
    );
    let (rule, operation, _) = refusal(batch);
    assert_eq!((rule, operation), ("R-registration-order", Some(3)));
}
