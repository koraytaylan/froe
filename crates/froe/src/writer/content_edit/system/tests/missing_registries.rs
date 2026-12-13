//! Registration over a `/jcr:system` that lacks the registry node the call
//! writes (`write-registration-and-blobs.md` §3.1, §2.1, §4.1): the node
//! type registry Oak adds bare fails `TypeEditor`'s mandatory check, and the
//! others fail with Oak's own exceptions.

use super::{
    BUILT_INS, StagedSegments, apply, cnd_line, initial_without, operations, refusal, run, values,
};

#[test]
fn a_missing_node_type_registry_fails_the_mandatory_primary_type() {
    let (segments, head) = initial_without(&["jcr:nodeTypes"]);
    let staged = StagedSegments::new(&segments);
    // `getOrCreateNodeTypes` adds the node bare; `TypeEditor` writes
    // `rep:system`'s default for `jcr:nodeTypes` into its builder but
    // validates the after state without it: code 21.
    let (rule, _, details) = refusal(run(&staged, head, &operations(&[&cnd_line(BUILT_INS)])));
    assert_eq!(rule, "TypeEditor");
    assert!(details.contains("constraint 21"), "{details}");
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
    assert_eq!(
        values(&staged, head, all, "jcr:primaryType"),
        Vec::<String>::new()
    );
}
