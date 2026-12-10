//! Generic operations on the permission store: the session's checks fail
//! first where the image's do, and what passes them meets
//! `PermissionStoreValidator` at the commit (`OakConstraint0041`). Each
//! expected outcome is the image's (Oak 1.90.0 `oak-jcr`, every operation
//! called as the edit probe calls it, over a store holding an entry).

use crate::writer::content_edit::pipeline::StagedSegments;

use super::policies::with_a1;
use super::{STORE, children, hash_node, refusal, run};

const ACL: &str = "/content/acl";

/// The rule and the start of the details each operation fails with, or
/// `None` where the image saves it.
fn outcome(line: &str) -> Option<(&'static str, String)> {
    let (segments, head) = super::initial();
    let staged = StagedSegments::new(&segments);
    let head = with_a1(&staged, head);
    match run(&staged, head, &[line]) {
        Ok(_) => None,
        result => Some(refusal(result)),
    }
}

#[test]
fn the_session_fails_first_and_the_validator_judges_the_rest() {
    let root = "/jcr:system/rep:permissionStore";
    let principal = format!("{STORE}/froe-ac-a");
    let hash = hash_node("froe-ac-a", ACL);
    let entry = {
        let (segments, head) = super::initial();
        let staged = StagedSegments::new(&segments);
        let head = with_a1(&staged, head);
        format!("{hash}/{}", children(&staged, head, &hash)[0])
    };
    let string = r#"{"type":"String","value":"v"}"#;
    let session = "ConstraintViolationException";
    let cases: Vec<(String, Option<(&str, &str)>)> = vec![
        (
            format!(r#"{{"op":"set","path":"{root}","property":"p","value":{string}}}"#),
            Some((
                "Session",
                "ConstraintViolationException: no matching property definition",
            )),
        ),
        (
            format!(
                r#"{{"op":"set","path":"{principal}","property":"rep:accessControlledPath","value":{string}}}"#
            ),
            Some(("Session", session)),
        ),
        (
            format!(
                r#"{{"op":"set","path":"{entry}","property":"rep:isAllow","value":{{"type":"Boolean","value":false}}}}"#
            ),
            Some(("Session", session)),
        ),
        (
            format!(r#"{{"op":"remove-node","path":"{root}"}}"#),
            Some(("R-permission-store", "Constraint 41")),
        ),
        (
            format!(r#"{{"op":"remove-node","path":"{principal}"}}"#),
            Some(("Session", session)),
        ),
        (
            format!(r#"{{"op":"remove-node","path":"{entry}"}}"#),
            Some(("Session", session)),
        ),
        (
            format!(r#"{{"op":"add-node","path":"{STORE}/x","primaryType":"nt:unstructured"}}"#),
            Some(("Session", session)),
        ),
        (
            format!(r#"{{"op":"rename","path":"{principal}","name":"renamed"}}"#),
            Some(("Session", session)),
        ),
        (
            format!(r#"{{"op":"move","from":"{principal}","to":"/content/moved"}}"#),
            Some(("Session", session)),
        ),
        (
            format!(r#"{{"op":"move","from":"/content/acl","to":"{STORE}/moved"}}"#),
            Some(("Session", session)),
        ),
        (
            format!(r#"{{"op":"copy","from":"/content/acl","to":"{STORE}/copied"}}"#),
            Some(("Session", session)),
        ),
        (
            format!(r#"{{"op":"copy","from":"{principal}","to":"/content/copied"}}"#),
            None,
        ),
        (
            format!(r#"{{"op":"set-mixins","path":"{root}","mixins":["mix:title"]}}"#),
            Some(("R-permission-store", "Constraint 41")),
        ),
        (
            format!(
                r#"{{"op":"set-primary-type","path":"{root}","primaryType":"nt:unstructured"}}"#
            ),
            Some(("R-permission-store", "Constraint 41")),
        ),
        (
            format!(r#"{{"op":"order-before","path":"{entry}","before":null}}"#),
            Some(("Session", session)),
        ),
    ];
    let mut differences = Vec::new();
    for (line, expected) in cases {
        let found = outcome(&line);
        let matches = match (&found, expected) {
            (None, None) => true,
            (Some((rule, details)), Some((expected_rule, expected_details))) => {
                *rule == expected_rule && details.contains(expected_details)
            }
            _ => false,
        };
        if !matches {
            differences.push(format!(
                "{line}\n  expected {expected:?}\n  found {found:?}"
            ));
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}
