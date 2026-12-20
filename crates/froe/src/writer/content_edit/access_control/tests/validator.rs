//! `AccessControlValidator` (codes 1–13) and `PolicyValidator` (30–39,
//! constraint 21) (`write-access-control.md` §2.7, §4.4).
//!
//! Most invalid shapes cannot be written through the session — the items
//! are protected — so each case grafts a written subtree over the
//! bootstrapped store and runs the validators over that diff directly; the
//! shapes the session can reach are also run through the pipeline.

use crate::content::property::PropertyType;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::access_control::validator::validate;
use crate::writer::content_edit::fixture::{GENERATION, Node, write};
use crate::writer::content_edit::pipeline::StagedSegments;
use crate::writer::content_edit::problem::{EditError, EditProblem};
use crate::writer::content_edit::system::content_root;
use crate::writer::content_edit::tree::EditTree;
use crate::writer::record_writer::RecordWriter;

use super::{apply, bootstrap, initial, refusal, run};

/// The rule details the validators give when `node` is put at
/// `parent/name` over the bootstrapped store, or `None` when they accept.
fn validate_graft(parent: &str, name: &str, node: &Node) -> Option<String> {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    validate_graft_over(&staged, head, parent, name, node)
}

fn validate_graft_over(
    staged: &StagedSegments<'_>,
    head: RecordIdentifier,
    parent: &str,
    name: &str,
    node: &Node,
) -> Option<String> {
    let before = content_root(staged, head).unwrap();
    let mut writer = RecordWriter::new(staged.sink(), GENERATION);
    let record = write(&mut writer, node);
    writer.finish().unwrap();
    let mut tree = EditTree::over_root(staged, head, before.record_identifier()).unwrap();
    let segments: Vec<&str> = parent
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    tree.graft(&segments, name, record).unwrap();
    let mut writer = RecordWriter::new(staged.sink(), GENERATION);
    let written = tree.write(&mut writer).unwrap().unwrap();
    writer.finish().unwrap();
    let after = content_root(staged, written.head).unwrap();
    match validate(before, after) {
        Ok(()) => None,
        Err(EditError::Refused {
            problem: EditProblem::Refused { rule, details, .. },
            ..
        }) => {
            assert_eq!(rule, "R-ac-validator");
            Some(details)
        }
        Err(other) => panic!("unexpected error {other}"),
    }
}

fn code(details: Option<String>) -> String {
    let details = details.expect("the validators refuse");
    details.split(':').next().unwrap().to_owned()
}

fn ace(kind: &str, principal: &str, privileges: &[&str]) -> Node {
    let mut node = Node::typed(kind).names("rep:privileges", privileges);
    if !principal.is_empty() {
        node = node.string("rep:principalName", principal);
    }
    node
}

fn acl(entries: Vec<(&str, Node)>) -> Node {
    let mut node = Node::typed("rep:ACL");
    for (name, entry) in entries {
        node = node.child(name, entry);
    }
    node.ordered()
}

fn controllable() -> Node {
    Node::typed("nt:unstructured").mixin("rep:AccessControllable")
}

fn with_policy(policy: Node) -> Node {
    controllable().child("rep:policy", policy).ordered()
}

fn glob(text: &str) -> Node {
    Node::typed("rep:Restrictions").string("rep:glob", text)
}

#[test]
fn a_valid_acl_passes() {
    let valid = with_policy(acl(vec![(
        "allow",
        ace("rep:GrantACE", "a", &["jcr:read"]).child("rep:restrictions", glob("/x")),
    )]));
    assert_eq!(validate_graft("/content", "valid", &valid), None);
}

type Case = (&'static str, &'static str, Node, &'static str);

#[test]
fn access_control_validator_codes() {
    for (parent, name, node, expected) in access_control_cases().into_iter().chain(entry_cases()) {
        assert_eq!(code(validate_graft(parent, name, &node)), expected);
    }
}

fn access_control_cases() -> Vec<Case> {
    let read = ace("rep:GrantACE", "a", &["jcr:read"]);
    vec![
        (
            "/content",
            "x",
            with_policy(acl(vec![(
                "allow",
                read.clone()
                    .child("rep:restrictions", glob(&"*".repeat(21))),
            )])),
            "OakAccessControl0001",
        ),
        (
            "/content",
            "x",
            Node::typed("nt:unstructured").child("rep:restrictions", glob("/x")),
            "OakAccessControl0002",
        ),
        (
            "/content",
            "x",
            controllable().child("other", acl(Vec::new())).ordered(),
            "OakAccessControl0003",
        ),
        (
            "/content",
            "x",
            controllable()
                .child("rep:policy", Node::typed("rep:ACL"))
                .ordered(),
            "OakAccessControl0004",
        ),
        (
            "/content",
            "x",
            with_policy(acl(vec![(
                "allow",
                read.clone().child("rep:policy", acl(Vec::new())),
            )])),
            "OakAccessControl0005",
        ),
        (
            "/content",
            "x",
            Node::typed("nt:unstructured").child("rep:policy", acl(Vec::new())),
            "OakAccessControl0006",
        ),
    ]
}

fn entry_cases() -> Vec<Case> {
    let read = ace("rep:GrantACE", "a", &["jcr:read"]);
    vec![
        ("/content", "x", read.clone(), "OakAccessControl0007"),
        (
            "/content",
            "x",
            with_policy(acl(vec![("allow", ace("rep:GrantACE", "", &["jcr:read"]))])),
            "OakAccessControl0008",
        ),
        (
            "/content",
            "x",
            with_policy(acl(vec![("allow", ace("rep:GrantACE", "a", &[]))])),
            "OakAccessControl0009",
        ),
        (
            "/content",
            "x",
            with_policy(acl(vec![(
                "allow",
                ace("rep:GrantACE", "a", &["jcr:nonsense"]),
            )])),
            "OakAccessControl0010",
        ),
        (
            "/content",
            "x",
            with_policy(acl(vec![(
                "allow",
                ace("rep:GrantACE", "a", &["rep:testAbstract"]),
            )])),
            "OakAccessControl0011",
        ),
        (
            "/content",
            "x",
            Node::typed("nt:unstructured").mixin("rep:RepoAccessControllable"),
            "OakAccessControl0012",
        ),
        (
            "/content",
            "x",
            with_policy(acl(vec![
                ("allow", read.clone()),
                (
                    "allow1",
                    ace(
                        "rep:GrantACE",
                        "a",
                        &["rep:readNodes", "rep:readProperties"],
                    ),
                ),
            ])),
            "OakAccessControl0013",
        ),
    ]
}

fn entry(path: Option<&str>, privileges: &[&str]) -> Node {
    let mut node = Node::typed("rep:PrincipalEntry").names("rep:privileges", privileges);
    if let Some(path) = path {
        node = node.prop("rep:effectivePath", PropertyType::Path, path);
    }
    node
}

fn policy(entries: Vec<(&str, Node)>) -> Node {
    let mut node = Node::typed("rep:PrincipalPolicy").string("rep:principalName", "s");
    for (name, child) in entries {
        node = node.child(name, child);
    }
    node.ordered()
}

fn mixin_user(policy: Node) -> Node {
    Node::typed("rep:SystemUser")
        .mixin("rep:PrincipalBasedMixin")
        .string("rep:principalName", "other-service")
        .child("rep:principalPolicy", policy)
}

#[test]
fn policy_validator_codes() {
    for (parent, name, node, expected) in policy_cases() {
        assert_eq!(
            code(validate_graft(parent, name, &node)),
            expected,
            "{expected}"
        );
    }
    let valid = mixin_user(policy(vec![(
        "entry0",
        entry(Some("/content"), &["jcr:read"]),
    )]));
    assert_eq!(
        validate_graft("/home/users/system/sling", "other", &valid),
        None
    );
}

fn policy_cases() -> Vec<Case> {
    vec![
        ("/content", "x", policy(Vec::new()), "OakAccessControl0030"),
        (
            "/content",
            "x",
            Node::typed("nt:unstructured")
                .child("rep:principalPolicy", Node::typed("nt:unstructured")),
            "OakAccessControl0032",
        ),
        (
            "/content",
            "x",
            Node::typed("nt:unstructured").child("rep:principalPolicy", policy(Vec::new())),
            "OakAccessControl0033",
        ),
        (
            "/content",
            "x",
            Node::typed("nt:unstructured")
                .child("rep:restrictions", Node::typed("nt:unstructured")),
            "OakAccessControl0034",
        ),
        (
            "/home/users/system/sling",
            "other",
            mixin_user(policy(vec![(
                "entry0",
                entry(Some("/content"), &["jcr:read"])
                    .child("rep:restrictions", glob(&"*".repeat(21))),
            )])),
            "OakAccessControl0035",
        ),
        (
            "/content",
            "x",
            entry(Some("/content"), &["jcr:read"]),
            "OakAccessControl0036",
        ),
        (
            "/home/users/system/sling",
            "other",
            mixin_user(policy(vec![("entry0", entry(None, &["jcr:read"]))])),
            "OakConstraint0021",
        ),
        (
            "/home/users/system/sling",
            "other",
            mixin_user(policy(vec![("entry0", entry(Some("/content"), &[]))])),
            "OakAccessControl0037",
        ),
        (
            "/home/users/system/sling",
            "other",
            mixin_user(policy(vec![(
                "entry0",
                entry(Some("/content"), &["rep:testAbstract"]),
            )])),
            "OakAccessControl0038",
        ),
        (
            "/home/users/system/sling",
            "other",
            mixin_user(policy(vec![(
                "entry0",
                entry(Some("/content"), &["jcr:nonsense"]),
            )])),
            "OakAccessControl0039",
        ),
    ]
}

#[test]
fn changing_a_principal_policy_primary_type_is_code_31() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = apply(
        &staged,
        head,
        &[r#"{"op":"add-node","path":"/content/x","primaryType":"nt:unstructured"}"#],
    );
    let details = validate_graft_over(
        &staged,
        head,
        "/content",
        "x",
        &Node::typed("rep:PrincipalPolicy").string("rep:principalName", "s"),
    );
    assert_eq!(code(details), "OakAccessControl0031");
}

#[test]
fn the_pipeline_refuses_what_the_validators_refuse() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let star = "*".repeat(21);
    for (line, expected) in [
        (
            format!(
                r#"{{"op":"add-ace","path":"/content/acl","principal":"a","allow":true,"privileges":["jcr:read"],"restrictions":{{"rep:glob":{{"type":"String","value":"{star}"}}}}}}"#
            ),
            "OakAccessControl0001",
        ),
        (
            r#"{"op":"set-mixins","path":"/content/acl","mixins":["rep:RepoAccessControllable"]}"#
                .to_owned(),
            "OakAccessControl0012",
        ),
        (
            r#"{"op":"add-node","path":"/content/tree/other/rep:policy","primaryType":"rep:ACL"}"#
                .to_owned(),
            "OakAccessControl0006",
        ),
    ] {
        let (rule, details) = refusal(run(&staged, head, &[&line]));
        assert_eq!(rule, "R-ac-validator", "{line}");
        assert!(details.starts_with(expected), "{line}: {details}");
    }
}

#[test]
fn sibling_parents_use_their_own_access_control_mixins() {
    for (valid, invalid) in [("a", "b"), ("b", "a")] {
        let node = Node::typed("nt:unstructured")
            .child(valid, with_policy(acl(vec![])))
            .child(
                invalid,
                Node::typed("nt:unstructured").child("rep:policy", acl(vec![])),
            );
        assert_eq!(
            code(validate_graft("/content", "x", &node)),
            "OakAccessControl0006"
        );
    }
}

#[test]
fn validating_nested_siblings_reads_the_parents_order_once() {
    use crate::content::provider::tests::CountingSegmentProvider;
    use crate::writer::content_edit::fixture::{standard_types, store, writer};

    fn reads(width: usize) -> usize {
        let (mut segments, head) = store(&standard_types(), vec![]);
        let mut parent = Node::typed("nt:unstructured");
        for index in 0..width {
            parent = parent.child(
                &format!("child-{index}"),
                Node::typed("nt:unstructured").child("leaf", Node::typed("nt:folder")),
            );
        }
        let mut sink = writer();
        let record = write(&mut sink, &parent.ordered());
        segments.segments.extend(sink.finish().unwrap().segments);
        let mut tree = EditTree::new(&segments, head).unwrap();
        tree.graft(&[], "parent", record).unwrap();
        let mut sink = writer();
        let written = tree.write(&mut sink).unwrap().unwrap();
        segments.segments.extend(sink.finish().unwrap().segments);
        let counted = CountingSegmentProvider::new(&segments);
        validate(
            content_root(&counted, head).unwrap(),
            content_root(&counted, written.head).unwrap(),
        )
        .unwrap();
        segments
            .segments
            .keys()
            .map(|id| counted.segment_reads_for(*id))
            .sum()
    }

    // A scan for every sibling would grow sixteenfold. Nested children
    // exercise the return to a wide parent after checking a different one.
    let small = reads(128);
    let large = reads(512);
    assert!(large < small * 6, "{small} versus {large} segment reads");
}
