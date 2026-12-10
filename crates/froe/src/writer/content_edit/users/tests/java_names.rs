//! An absolute intermediate path cut inside a supplementary character
//! (`write-user-management.md` §2.3): the folder's name keeps a lone
//! surrogate, and the commit settles it as Oak's does. Every expectation
//! was observed in the pinned image (Oak 1.90.0) with
//! `createUser(…, "/home/users😀abc")` and
//! `createGroup(…, "/home/groups😀abc")`.

use crate::writer::content_edit::fixture::Node;
use crate::writer::content_edit::pipeline::{StagedBatch, StagedSegments};
use crate::writer::content_edit::problem::{EditError, EditProblem, EditResult};

use super::{apply, bootstrap, children, exists, grafted, initial, run, texts};

/// The rule, path and details of a refusal.
fn refused(result: EditResult<StagedBatch>) -> (&'static str, String, String) {
    match result {
        Err(EditError::Refused {
            problem:
                EditProblem::Refused {
                    rule,
                    path,
                    details,
                },
            ..
        }) => (rule, path, details),
        Err(other) => panic!("expected a rule's refusal, got {other}"),
        Ok(_) => panic!("expected a refusal, the batch was accepted"),
    }
}

#[test]
fn a_cut_among_several_children_fails_the_commit_on_the_mirror() {
    // `VersionEditor`'s `child("?x")` misses the entry stored under the
    // hash of "\uDE00x" and adds an empty "?x", whose default type below
    // a `rep:AuthorizableFolder` is `rep:User`: OakConstraint0021 at
    // /home/users/?x, `[rep:User]`, the mandatory jcr:uuid,
    // jcr:primaryType and rep:principalName missing.
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let (rule, path, details) = refused(run(
        &staged,
        head,
        &[
            r#"{"op":"create-user","id":"cut","intermediatePath":"/home/users😀x","nodeName":"cutcutcutcutcutcutcut"}"#,
        ],
    ));
    assert_eq!(rule, "TypeEditor");
    assert_eq!(path, "/home/users/?x");
    assert!(details.starts_with("constraint 21"), "{details}");
    for mandatory in [
        "jcr:uuid",
        "jcr:primaryType",
        "rep:principalName",
        "[rep:User]",
    ] {
        assert!(details.contains(mandatory), "{details}");
    }
    // A group among the groups root's children fails the same way.
    let (rule, path, _) = refused(run(
        &staged,
        head,
        &[r#"{"op":"create-group","id":"cutg","intermediatePath":"/home/groups😀x"}"#],
    ));
    assert_eq!((rule, path.as_str()), ("TypeEditor", "/home/groups/?x"));
}

#[test]
fn the_mirror_enters_a_folder_already_named_by_the_stored_form() {
    // A folder "?x" exists: `child("?x")` enters it, and the first node
    // the mirror adds below it — the new user's — fails:
    // OakConstraint0021 at /home/users/?x/<the user's node name>.
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let (_, head) = apply(
        &staged,
        head,
        &[
            r#"{"op":"create-user","id":"genuine","intermediatePath":"?x","nodeName":"genuinegenuinegenuine"}"#,
        ],
    );
    assert!(exists(
        &staged,
        head,
        "/home/users/?x/genuinegenuinegenuine"
    ));
    let (rule, path, details) = refused(run(
        &staged,
        head,
        &[
            r#"{"op":"create-user","id":"cut","intermediatePath":"/home/users😀x","nodeName":"cutcutcutcutcutcutcut"}"#,
        ],
    ));
    assert_eq!(rule, "TypeEditor");
    assert_eq!(path, "/home/users/?x/cutcutcutcutcutcutcut");
    assert!(details.starts_with("constraint 21"), "{details}");
}

#[test]
fn a_cut_that_is_the_only_child_is_stored_by_its_stored_form() {
    // An empty groups root: the folder is the template's single child,
    // stored as "?x" and found by it; the commit goes through, and a later
    // batch finds the group through the `uuid` index's path.
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = grafted(
        &staged,
        head,
        "/home",
        "groups",
        &Node::typed("rep:AuthorizableFolder"),
    );
    let (batch, head) = apply(
        &staged,
        head,
        &[
            r#"{"op":"create-group","id":"cutg","intermediatePath":"/home/groups😀x","nodeName":"cutgcutgcutgcutgcutgc"}"#,
        ],
    );
    assert_eq!(batch.users[0].path, "/home/groups/?x/cutgcutgcutgcutgcutgc");
    assert_eq!(children(&staged, head, "/home/groups"), ["?x"]);
    assert_eq!(
        texts(&staged, head, "/home/groups/?x", "jcr:primaryType"),
        ["rep:AuthorizableFolder"]
    );
    let (_, head) = apply(
        &staged,
        head,
        &[r#"{"op":"remove-authorizable","id":"cutg"}"#],
    );
    assert!(!exists(
        &staged,
        head,
        "/home/groups/?x/cutgcutgcutgcutgcutgc"
    ));
    assert!(exists(&staged, head, "/home/groups/?x"));
}

#[test]
fn a_cut_name_is_its_own_java_string_in_the_session() {
    // The same cut twice finds the one folder Oak's session holds under
    // that Java string; the stored form "?x" names a different node, so a
    // folder of that name is created beside it, and the commit fails.
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = grafted(
        &staged,
        head,
        "/home",
        "groups",
        &Node::typed("rep:AuthorizableFolder"),
    );
    let (batch, head) = apply(
        &staged,
        head,
        &[
            r#"{"op":"create-group","id":"one","intermediatePath":"/home/groups😀x","nodeName":"oneoneoneoneoneoneone"}"#,
            r#"{"op":"create-group","id":"two","intermediatePath":"/home/groups😀x","nodeName":"twotwotwotwotwotwotwo"}"#,
        ],
    );
    assert_eq!(batch.users.len(), 2);
    assert_eq!(children(&staged, head, "/home/groups"), ["?x"]);
    assert_eq!(
        children(&staged, head, "/home/groups/?x"),
        ["oneoneoneoneoneoneone", "twotwotwotwotwotwotwo"]
    );
    let (rule, path, _) = refused(run(
        &staged,
        head,
        &[
            r#"{"op":"create-group","id":"three","intermediatePath":"/home/groups😀y","nodeName":"threethreethreethreet"}"#,
            r#"{"op":"create-group","id":"four","intermediatePath":"?y","nodeName":"fourfourfourfourfourf"}"#,
        ],
    ));
    assert_eq!(rule, "TypeEditor");
    assert_eq!(path, "/home/groups/?y/threethreethreethreet");
}

/// `count` property writes on a new `/content/flush`: past 10000 updates
/// the session's root flushes.
fn flushing(count: usize) -> Vec<String> {
    let mut lines = vec![
        r#"{"op":"add-node","path":"/content/flush","primaryType":"nt:unstructured"}"#.to_owned(),
    ];
    lines.extend((0..count).map(|index| {
        format!(
            r#"{{"op":"set","path":"/content/flush","property":"p{index}","value":{{"type":"Long","value":{index}}}}}"#
        )
    }));
    lines
}

#[test]
fn a_root_flush_disconnects_what_was_created_below_a_cut() {
    // FlushProbe3 in the image: `createUser("u1", …,
    // "/home/users😀abc")`, 10005 `setProperty` calls, then any
    // call on the user throws "IllegalStateException: Authorizable u1:
    // underlying tree has been disconnected."; the save still fails with
    // OakConstraint0021 at /home/users/?abc.
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let create = r#"{"op":"create-user","id":"u1","intermediatePath":"/home/users😀abc","nodeName":"u1u1u1u1u1u1u1u1u1u1u"}"#;
    let mut lines = vec![create.to_owned()];
    lines.extend(flushing(10_005));
    let mut disabling = lines.clone();
    disabling.push(r#"{"op":"disable-user","id":"u1","reason":"r"}"#.to_owned());
    let refs: Vec<&str> = disabling.iter().map(String::as_str).collect();
    let (rule, _, details) = refused(run(&staged, head, &refs));
    assert_eq!(rule, "R-um-api");
    assert_eq!(
        details,
        "IllegalStateException: Authorizable u1: underlying tree has been disconnected."
    );
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let (rule, path, details) = refused(run(&staged, head, &refs));
    assert_eq!((rule, path.as_str()), ("TypeEditor", "/home/users/?abc"));
    assert!(details.starts_with("constraint 21"), "{details}");
}

#[test]
fn a_root_flush_reads_a_single_cut_folder_back_by_its_stored_form() {
    // FlushProbe3 with an empty groups root: the save stores
    // /home/groups/?abc/g1.
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let head = grafted(
        &staged,
        head,
        "/home",
        "groups",
        &Node::typed("rep:AuthorizableFolder"),
    );
    let create = r#"{"op":"create-group","id":"g1","intermediatePath":"/home/groups😀abc","nodeName":"g1g1g1g1g1g1g1g1g1g1g"}"#;
    let mut lines = vec![create.to_owned()];
    lines.extend(flushing(10_005));
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let (_, head) = apply(&staged, head, &refs);
    assert_eq!(children(&staged, head, "/home/groups"), ["?abc"]);
    assert_eq!(
        children(&staged, head, "/home/groups/?abc"),
        ["g1g1g1g1g1g1g1g1g1g1g"]
    );
}
