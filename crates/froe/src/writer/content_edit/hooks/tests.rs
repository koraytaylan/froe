use crate::content::property::PropertyType;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::fixture::{Node, apply, standard_types, store};
use crate::writer::content_edit::problem::{EditError, EditProblem};
use crate::writer::memory_segments::MemorySegments;

use super::Hooks;

const UUID: &str = "0b2f8a39-6a5e-4c55-9b6c-3d1f0e4a7c21";

fn content() -> (MemorySegments, RecordIdentifier) {
    let index = Node::typed("nt:unstructured").child(
        "oak:index",
        Node::typed("nt:unstructured").child(
            "nested",
            Node::typed("oak:QueryIndexDefinition")
                .string("type", "property")
                .names("propertyNames", &["x"]),
        ),
    );
    let lane_only = Node::typed("nt:unstructured").child(
        "oak:index",
        Node::typed("nt:unstructured").child(
            "lucene",
            Node::typed("oak:QueryIndexDefinition")
                .string("type", "lucene")
                .multiple("async", PropertyType::String, &["async"]),
        ),
    );
    let content = Node::typed("sling:Folder")
        .child("page", Node::typed("nt:unstructured").string("title", "t"))
        .child(
            "versioned",
            Node::typed("nt:unstructured")
                .mixin("mix:versionable")
                .string("jcr:uuid", UUID)
                .boolean("jcr:isCheckedOut", false)
                .child("child", Node::typed("nt:unstructured")),
        )
        .child(
            "secured",
            Node::typed("nt:unstructured").child("rep:policy", Node::typed("rep:ACL")),
        )
        .child("user", Node::typed("rep:User"))
        .child(
            "strict",
            Node::typed("my:strict")
                .string("title", "s")
                .child("body", Node::typed("nt:folder")),
        )
        .child("typeless", Node::default())
        .child(
            "counter",
            Node::typed("nt:unstructured").mixin("mix:atomicCounter"),
        )
        .child("indexed", index)
        .child("laned", lane_only);
    store(&standard_types(), vec![("content", content)])
}

/// Applies `lines` and runs the hooks over the result.
fn check(lines: &[&str]) -> Result<(), EditError> {
    let (mut store, head) = content();
    let Some(written) = apply(&mut store, head, lines)? else {
        return Ok(());
    };
    Hooks::new(&store, written.root, written.root, false)?
        .check(&written.changes)
        .map(|_| ())
}

fn rule(lines: &[&str]) -> String {
    match check(lines) {
        Err(EditError::Refused {
            problem: EditProblem::Refused { rule, details, .. },
            ..
        }) => {
            if rule == "TypeEditor" || rule == "NameValidator" {
                format!("{rule} {}", details.split(':').next().unwrap_or(""))
            } else {
                rule.to_owned()
            }
        }
        Err(other) => format!("other: {other}"),
        Ok(()) => "accepted".to_owned(),
    }
}

#[test]
fn ordinary_edits_pass_every_hook() {
    for lines in [
        vec![
            r#"{"op":"set","path":"/content/page","property":"title","value":{"type":"String","value":"new"}}"#,
        ],
        vec![
            r#"{"op":"add-node","path":"/content/page/child","primaryType":"nt:unstructured","properties":{"jcr:title":{"type":"String","value":"x"},"ref":{"type":"Path","value":"/content/page"}}}"#,
        ],
        vec![r#"{"op":"move","from":"/content/page","to":"/content/moved"}"#],
        vec![r#"{"op":"copy","from":"/content/page","to":"/content/copied"}"#],
        vec![r#"{"op":"remove-node","path":"/content/page"}"#],
        vec![
            r#"{"op":"set","path":"/content/strict","property":"kind","value":{"type":"Name","value":"nt:folder"}}"#,
        ],
        vec![
            r#"{"op":"set","path":"/content/strict","property":"target","value":{"type":"Path","value":"/content/page"}}"#,
        ],
        vec![r#"{"op":"add-node","path":"/content/strict/content","primaryType":"nt:folder"}"#],
        vec![
            r#"{"op":"set","path":"/content/laned","property":"p","value":{"type":"String","value":"v"}}"#,
        ],
        // Oak's own hooks accept these; the session writes no lock and no
        // identifier check runs for a node that is not referenceable.
        vec![
            r#"{"op":"set","path":"/content/page","property":"jcr:lockOwner","value":{"type":"String","value":"v"}}"#,
        ],
        vec![
            r#"{"op":"set","path":"/content/page","property":"jcr:uuid","value":{"type":"String","value":"v"}}"#,
        ],
        // A version property on a node that is not versionable is an
        // ordinary property (`write-versioning.md` §4.1).
        vec![
            r#"{"op":"set","path":"/content/page","property":"jcr:isCheckedOut","value":{"type":"Boolean","value":true}}"#,
        ],
        // An increment is consolidated after the hooks (§7).
        vec![
            r#"{"op":"set","path":"/content/counter","property":"oak:increment","value":{"type":"Long","value":1}}"#,
        ],
        // A subtree holding a policy is moved or removed as any other:
        // `PermissionHook` follows it (`write-access-control.md` §3.7).
        vec![r#"{"op":"remove-node","path":"/content/secured"}"#],
        vec![r#"{"op":"move","from":"/content/secured","to":"/content/moved"}"#],
        // Authorizable, token and external-identity content is judged by
        // the user validators the pipeline runs (`write-user-management.md`
        // §5), not by a predicate here.
        vec![
            r#"{"op":"set","path":"/content/user","property":"p","value":{"type":"String","value":"v"}}"#,
        ],
        vec![
            r#"{"op":"set","path":"/content/page","property":"rep:token.key","value":{"type":"String","value":"v"}}"#,
        ],
        vec![
            r#"{"op":"set","path":"/content/page","property":"rep:externalId","value":{"type":"String","value":"v"}}"#,
        ],
    ] {
        assert_eq!(rule(&lines), "accepted", "{lines:?}");
    }
    // The default primary type `TypeEditor` writes for a moved typeless
    // node is not in the after state it validates (`write-session-semantics.md`
    // §8.2): code 21, as Oak 1.90.0 answers.
    assert_eq!(
        rule(&[r#"{"op":"move","from":"/content/typeless","to":"/content/typed"}"#]),
        "TypeEditor constraint 21"
    );
}

#[test]
fn each_refusal_predicate_fires_by_name() {
    let cases: Vec<(&str, &str)> = vec![
        (
            r#"{"op":"set","path":"/jcr:system/jcr:nodeTypes/x","property":"p","value":{"type":"String","value":"v"}}"#,
            "R-system-protected",
        ),
        (
            r#"{"op":"add-node","path":"/jcr:system/rep:permissionStore","primaryType":"nt:unstructured"}"#,
            "R-permission-store",
        ),
        (
            r#"{"op":"set-mixins","path":"/content/page","mixins":["rep:MergeConflict"]}"#,
            "R-merge-conflict",
        ),
    ];
    for (line, expected) in cases {
        assert_eq!(rule(&[line]), expected, "{line}");
    }
}

/// R-version is withdrawn: an edit on or below a checked-in versionable
/// node fails the session's checked-out precondition with Oak's
/// `VersionException` (`write-versioning.md` §5.2, §7).
#[test]
fn edits_under_a_checked_in_versionable_fail_the_session_rule() {
    for line in [
        r#"{"op":"set","path":"/content/versioned","property":"p","value":{"type":"String","value":"v"}}"#,
        r#"{"op":"set","path":"/content/versioned/child","property":"p","value":{"type":"String","value":"v"}}"#,
        r#"{"op":"set-mixins","path":"/content/versioned/child","mixins":["mix:title"]}"#,
    ] {
        match check(&[line]) {
            Err(EditError::Refused {
                problem:
                    EditProblem::CheckedIn {
                        code, checked_in, ..
                    },
                ..
            }) => {
                assert_eq!(code, "VersionException", "{line}");
                assert_eq!(checked_in, "/content/versioned", "{line}");
            }
            other => panic!("{line}: {other:?}"),
        }
    }
}

#[test]
fn index_content_and_nested_definitions_are_left_to_the_index_stage() {
    // `write-index-lifecycle.md` §3 and §4 replace R-index-content and
    // R-nested-definition: the hooks accept these, and the index stage
    // reproduces what Oak's IndexUpdate does with them.
    for line in [
        r#"{"op":"set","path":"/content/indexed/oak:index/nested","property":"p","value":{"type":"String","value":"v"}}"#,
        r#"{"op":"remove-node","path":"/content/indexed"}"#,
        r#"{"op":"move","from":"/content/indexed","to":"/content/elsewhere"}"#,
        r#"{"op":"set","path":"/content/indexed","property":"p","value":{"type":"String","value":"v"}}"#,
    ] {
        assert_eq!(rule(&[line]), "accepted", "{line}");
    }
}

#[test]
fn type_editor_checks_definitions_mandatory_items_and_constraints() {
    let cases: Vec<(&str, &str)> = vec![
        (
            r#"{"op":"add-node","path":"/content/n","primaryType":"my:strict","children":{"body":{"primaryType":"nt:folder"}}}"#,
            "TypeEditor constraint 21",
        ),
        (
            r#"{"op":"add-node","path":"/content/n","primaryType":"my:strict","properties":{"title":{"type":"String","value":"t"}}}"#,
            "TypeEditor constraint 25",
        ),
        (
            // The session finds no definition first (§10.1).
            r#"{"op":"set","path":"/content/strict","property":"undeclared","value":{"type":"String","value":"v"}}"#,
            "Session",
        ),
        (
            r#"{"op":"move","from":"/content/page","to":"/content/strict/undeclared"}"#,
            "TypeEditor constraint 1",
        ),
        (
            // Converted to the required STRING on set (§10.3).
            r#"{"op":"set","path":"/content/strict","property":"title","value":{"type":"Long","value":1}}"#,
            "accepted",
        ),
        (
            r#"{"op":"set","path":"/content/strict","property":"kind","value":{"type":"Boolean","value":true}}"#,
            "Session",
        ),
        (
            r#"{"op":"remove-property","path":"/content/strict","property":"title"}"#,
            "TypeEditor constraint 22",
        ),
        (
            r#"{"op":"remove-node","path":"/content/strict/body"}"#,
            "TypeEditor constraint 26",
        ),
        (
            r#"{"op":"add-node","path":"/content/strict/other","primaryType":"nt:folder"}"#,
            "TypeEditor constraint 1",
        ),
        (
            r#"{"op":"set","path":"/content/strict","property":"kind","value":{"type":"Name","value":"nt:unstructured"}}"#,
            "TypeEditor constraint 5",
        ),
        (
            r#"{"op":"set","path":"/content/strict","property":"target","value":{"type":"Path","value":"/elsewhere"}}"#,
            "TypeEditor constraint 5",
        ),
        (
            r#"{"op":"set","path":"/content/strict","property":"pattern","value":{"type":"String","value":"abc1"}}"#,
            "TypeEditor constraint 5",
        ),
        (
            // A supplied jcr:uuid on a referenceable node is protected.
            r#"{"op":"add-node","path":"/content/n","primaryType":"nt:unstructured","mixins":["mix:referenceable"],"properties":{"jcr:uuid":{"type":"String","value":"not-a-uuid"}}}"#,
            "Session",
        ),
        (
            // An existing one is kept by addMixin, and checked.
            r#"{"op":"set-mixins","path":"/content/page","mixins":["mix:referenceable"]}"#,
            "accepted",
        ),
    ];
    for (line, expected) in cases {
        assert_eq!(rule(&[line]), expected, "{line}");
    }
}

#[test]
fn name_validator_checks_prefixes_indexes_and_path_elements() {
    let cases: Vec<(&str, &str)> = vec![
        (
            r#"{"op":"set","path":"/content/page","property":"zz:x","value":{"type":"String","value":"v"}}"#,
            "NameValidator name 1",
        ),
        (
            r#"{"op":"add-node","path":"/content/zz:n","primaryType":"nt:unstructured"}"#,
            "NameValidator name 1",
        ),
        (
            r#"{"op":"set","path":"/content/page","property":"p","value":{"type":"Path","value":"/content/../x"}}"#,
            "NameValidator name 3",
        ),
        (
            r#"{"op":"set","path":"/content/page","property":"p","value":{"type":"Name","value":"zz:x"}}"#,
            "NameValidator name 1",
        ),
    ];
    for (line, expected) in cases {
        assert_eq!(rule(&[line]), expected, "{line}");
    }
    assert!(super::name_validator::is_valid_local_name("a b"));
    assert!(!super::name_validator::is_valid_local_name(" a"));
    assert!(!super::name_validator::is_valid_local_name("a\tb"));
    assert!(super::type_editor::is_valid_uuid(UUID));
    assert!(super::type_editor::is_valid_uuid("1-2-3-4-5"));
    assert!(!super::type_editor::is_valid_uuid("1-2-3-4"));
}

/// The value constraints whose outcome froe cannot decide are refused by
/// rule, not passed: a pattern nested past the regex port's bound
/// (**R-type-constraint**, Java's outcome depends on its stack), and a
/// `BINARY` range over an external binary whose id carries no length,
/// with no data store to measure it (**R-external-blob-store**).
#[test]
fn constraints_froe_cannot_decide_are_refused_by_rule() {
    use crate::writer::content_edit::fixture::{PropertyDef, TypeDef};
    let nested: &'static str = format!("{}a{}", "(".repeat(101), ")".repeat(101)).leak();
    let constrained = TypeDef {
        properties: vec![
            PropertyDef {
                mandatory: true,
                ..PropertyDef::new("jcr:primaryType", "NAME").protected()
            },
            PropertyDef::new("jcr:mixinTypes", "NAMES").protected(),
            PropertyDef {
                constraints: vec![nested],
                ..PropertyDef::new("nested", "STRING")
            },
            PropertyDef {
                constraints: vec!["[0,]"],
                ..PropertyDef::new("blob", "BINARY")
            },
        ],
        residual_properties: false,
        ..TypeDef::primary("my:constrained")
    };
    let mut types = standard_types();
    types.push(constrained);
    // Copy an existing opaque blob so the hook must resolve its length.
    // An explicit new reference is now rejected earlier by the session.
    let content = Node::typed("nt:unstructured")
        .child("c", Node::typed("my:constrained"))
        .child(
            "remote",
            Node::typed("my:constrained").external("blob", &["abc"], false),
        );
    let rule_of = |line: &str| {
        let (mut store, head) = store(&types, vec![("content", content.clone())]);
        let written = apply(&mut store, head, &[line])
            .expect("the session accepts the value")
            .expect("the batch changes the store");
        match Hooks::new(&store, written.root, written.root, false)
            .unwrap()
            .check(&written.changes)
        {
            Err(EditError::Refused {
                problem: EditProblem::Refused { rule, .. },
                ..
            }) => rule.to_owned(),
            Err(other) => format!("other: {other}"),
            Ok(_) => "accepted".to_owned(),
        }
    };
    assert_eq!(
        rule_of(
            r#"{"op":"set","path":"/content/c","property":"nested","value":{"type":"String","value":"a"}}"#
        ),
        "R-type-constraint"
    );
    assert_eq!(
        rule_of(r#"{"op":"copy","from":"/content/remote","to":"/content/copied"}"#),
        "R-external-blob-store"
    );
}
