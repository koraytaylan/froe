//! Registration over a `/jcr:system` that lacks the registry node the call
//! writes (`write-registration-and-blobs.md` §3.1, §2.1, §4.1): Oak creates
//! the node type registry, and fails the others with its own exceptions.

use super::{
    BUILT_INS, StagedSegments, apply, cnd_line, initial_without, node, operations, refusal, run,
    values,
};

#[test]
fn a_missing_node_type_registry_is_created_and_typed_by_the_commit() {
    let (segments, head) = initial_without(&["jcr:nodeTypes"]);
    let staged = StagedSegments::new(&segments);
    let head = apply(&staged, head, &[&cnd_line(BUILT_INS)]);
    // `getOrCreateNodeTypes` adds the node bare; `TypeEditor` gives it
    // `rep:system`'s default for `jcr:nodeTypes`.
    assert_eq!(
        values(
            &staged,
            head,
            "/jcr:system/jcr:nodeTypes",
            "jcr:primaryType"
        ),
        ["rep:nodeTypes"]
    );
    assert!(node(&staged, head, "/jcr:system/jcr:nodeTypes/nt:folder").is_some());
}

#[test]
fn unregistering_from_a_missing_node_type_registry_is_oaks_failure() {
    let (segments, head) = initial_without(&["jcr:nodeTypes"]);
    let staged = StagedSegments::new(&segments);
    let (rule, _, details) = refusal(run(
        &staged,
        head,
        &operations(&[r#"{"op":"unregister-node-types","names":["nt:folder"]}"#]),
    ));
    assert_eq!(rule, "NodeTypeManager");
    assert!(
        details.contains("NoSuchNodeTypeException: Node types can not be unregistered."),
        "{details}"
    );
}

#[test]
fn a_namespace_registration_without_its_registry_fails_as_the_tree_does() {
    let (segments, head) = initial_without(&["rep:namespaces"]);
    let staged = StagedSegments::new(&segments);
    let register = r#"{"op":"register-namespace","prefix":"ex","uri":"urn:ex"}"#;
    let (rule, _, details) = refusal(run(&staged, head, &operations(&[register])));
    assert_eq!(rule, "MutableTree");
    assert!(details.contains("IllegalStateException"), "{details}");
    // A CND declaration is not swallowed: the exception is not a
    // `RepositoryException`.
    let (rule, _, _) = refusal(run(
        &staged,
        head,
        &operations(&[&cnd_line("<ex='urn:ex'>\n[ex:T]")]),
    ));
    assert_eq!(rule, "MutableTree");
    // The empty mapping returns before touching the tree.
    let empty = r#"{"op":"register-namespace","prefix":"","uri":""}"#;
    assert!(run(&staged, head, &operations(&[empty])).is_ok());
    let unregister = r#"{"op":"unregister-namespace","prefix":"ex"}"#;
    let (rule, _, details) = refusal(run(&staged, head, &operations(&[unregister])));
    assert_eq!(rule, "NamespaceRegistry");
    assert!(details.contains("can not be unregistered"), "{details}");
}

#[test]
fn a_privilege_registration_without_its_store_is_oaks_failure() {
    let (segments, head) = initial_without(&["rep:privileges"]);
    let staged = StagedSegments::new(&segments);
    let (rule, _, details) = refusal(run(
        &staged,
        head,
        &operations(&[r#"{"op":"register-privilege","name":"ex"}"#]),
    ));
    assert_eq!(rule, "PrivilegeManager");
    assert!(
        details.contains("Privilege store does not exist."),
        "{details}"
    );
}

#[test]
fn a_privilege_store_without_jcr_all_gets_one_from_the_hook() {
    // `JcrAllCommitHook` calls `nodeBuilder.child("jcr:all")`: the node is
    // created bare and given the new privilege's name and bits.
    let (segments, head) = initial_without(&["rep:privileges/jcr:all"]);
    let staged = StagedSegments::new(&segments);
    let head = apply(
        &staged,
        head,
        &[
            &cnd_line(BUILT_INS),
            r#"{"op":"register-namespace","prefix":"ex","uri":"http://example.com/ns/1.0"}"#,
            r#"{"op":"register-privilege","name":"ex:approve","aggregates":[]}"#,
        ],
    );
    let all = "/jcr:system/rep:privileges/jcr:all";
    assert_eq!(values(&staged, head, all, "rep:aggregates"), ["ex:approve"]);
    assert_eq!(
        values(&staged, head, all, "rep:bits"),
        [(1_i64 << 21).to_string()]
    );
    assert!(values(&staged, head, all, "jcr:primaryType").is_empty());
}
