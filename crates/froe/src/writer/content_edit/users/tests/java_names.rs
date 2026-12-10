//! An absolute intermediate path cut inside a supplementary character
//! (`write-user-management.md` §2.3): the folder's name keeps a lone
//! surrogate, and the commit settles it as Oak's does. Every expectation
//! was observed in the pinned image (Oak 1.90.0) with
//! `createUser(…, "/home/users😀abc")` and
//! `createGroup(…, "/home/groups😀abc")`.

use crate::writer::content_edit::fixture::Node;
use crate::writer::content_edit::pipeline::{StagedBatch, StagedSegments};
use crate::writer::content_edit::problem::{EditError, EditProblem, EditResult};

use crate::content::map::{MapLayout, map_layout};
use crate::hashing::map_entry_hash;
use crate::writer::content_edit::system::tests::node;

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

/// `createGroup`/`createUser` with an explicit node name below `path`.
pub(super) fn create(kind: &str, id: &str, path: Option<&str>) -> String {
    let name: String = id.repeat(21).chars().take(21).collect();
    match path {
        Some(path) => format!(
            r#"{{"op":"create-{kind}","id":"{id}","intermediatePath":"{path}","nodeName":"{name}"}}"#
        ),
        None => format!(r#"{{"op":"create-{kind}","id":"{id}","nodeName":"{name}"}}"#),
    }
}

/// The store with an empty groups root.
fn empty_groups(
    staged: &StagedSegments<'_>,
    head: crate::segment::record::RecordIdentifier,
) -> crate::segment::record::RecordIdentifier {
    let head = bootstrap(staged, head);
    grafted(
        staged,
        head,
        "/home",
        "groups",
        &Node::typed("rep:AuthorizableFolder"),
    )
}

#[test]
fn a_second_creation_under_the_cut_fails_on_the_mirror() {
    // The image (plain Oak 1.90.0, JspRun S1 and S8): the second
    // creation's `getAuthorizable` query flushes the root, after which the
    // Java string finds nothing and the creation makes a second folder.
    // The commit writes the first folder where "?abc" finds it (the
    // template's single child, or a rebuilt leaf) and the second under the
    // Java string's hash; `VersionEditor` mirrors the second into the
    // first, and `TypeEditor` refuses the empty node below the added
    // folder: "OakConstraint0001: /home/groups/?abc/two[[]]: The primary
    // type null does not exist".
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = empty_groups(&staged, head);
    for (kind, root) in [("group", "/home/groups"), ("user", "/home/users")] {
        let cut = format!("{root}😀abc");
        let (rule, path, details) = refused(run(
            &staged,
            head,
            &[
                &create(kind, "one", Some(&cut)),
                &create(kind, "two", Some(&cut)),
            ],
        ));
        assert_eq!(rule, "TypeEditor");
        assert_eq!(path, format!("{root}/?abc/twotwotwotwotwotwotwo"));
        assert!(
            details == "constraint 1: the primary type null does not exist",
            "{details}"
        );
    }
}

#[test]
fn a_lookup_flush_lets_a_later_write_store_the_cut_where_it_is_found() {
    // JspRun S6 and S7: a creation in an ordinary folder after the cut
    // flushes the root first, and the commit's write rebuilds the leaf,
    // hashing the cut folder's entry from its stored key (or the
    // template stored it): both saved, the cut folder found as "?abc".
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = empty_groups(&staged, head);
    for (kind, root) in [("group", "/home/groups"), ("user", "/home/users")] {
        let cut = format!("{root}😀abc");
        let (batch, after) = apply(
            &staged,
            head,
            &[
                &create(kind, "one", Some(&cut)),
                &create(kind, "plain", None),
            ],
        );
        assert_eq!(batch.users.len(), 2);
        assert!(exists(
            &staged,
            after,
            &format!("{root}/?abc/oneoneoneoneoneoneone")
        ));
        assert!(exists(
            &staged,
            after,
            &format!("{root}/p/plainplainplainplainp")
        ));
    }
}

#[test]
fn an_emptied_second_cut_folder_fails_the_diff_of_a_map_root() {
    // JspRun S9map (a users root of several children, as here): the second
    // cut folder, emptied by removing its user, mirrors nothing; the commit
    // writes it under the Java string's hash, below every other entry's,
    // and `MapRecord.compare` merges the leaves by the hash of each stored
    // key ("?abc" hashes high), so the diff reports the old entries deleted
    // and added anew: `UserValidator` refuses the administrator's
    // "deletion" with "OakConstraint0027: The admin user cannot be
    // removed.". (Over a template root, S9tpl, the save goes through with
    // two `?abc` entries.)
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = empty_groups(&staged, head);
    let (rule, path, details) = refused(run(
        &staged,
        head,
        &[
            &create("user", "uone", Some("/home/users😀abc")),
            &create("user", "utwo", None),
            r#"{"op":"remove-authorizable","id":"utwo"}"#,
            &create("user", "uthree", Some("/home/users😀abc")),
            r#"{"op":"remove-authorizable","id":"uthree"}"#,
        ],
    ));
    assert_eq!(
        (rule, path.as_str(), details.as_str()),
        (
            "R-user-validator",
            "/home/users/a/admin",
            "OakConstraint0027: The admin user cannot be removed."
        )
    );
}

#[test]
fn a_lookup_flush_disconnects_the_object_an_operation_holds() {
    // JspRun H6 and H1: the client's principal lookup before
    // `grantImpersonation`, or another operation's `getAuthorizable`,
    // flushes the root; the held user's tree is then gone.
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = empty_groups(&staged, head);
    let cut = create("user", "cut", Some("/home/users😀abc"));
    for follow in [
        vec![r#"{"op":"grant-impersonation","id":"cut","principal":"anonymous"}"#.to_owned()],
        vec![
            create("user", "plain", None),
            r#"{"op":"set-password","id":"cut","password":"secret"}"#.to_owned(),
        ],
    ] {
        let mut lines = vec![cut.as_str()];
        lines.extend(follow.iter().map(String::as_str));
        let (rule, _, details) = refused(run(&staged, head, &lines));
        assert_eq!(rule, "R-um-api");
        assert_eq!(
            details,
            "IllegalStateException: Authorizable cut: underlying tree has been disconnected."
        );
    }
}

#[test]
fn a_flush_inside_an_authorizable_property_write_fails_where_it_lands() {
    // JspRun P1-P6: `setProperty("x/y/p")` on a user below the cut makes
    // five counted writes (x, its type, y, its type, p). Moving the
    // update limit's flush from after the call to each write in turn
    // gives, in order: the commit's OakConstraint0021 (no flush, or the
    // flush at p), "Node at …/x/y has no primary type." (at y's type),
    // AccessDeniedException (at y), "The tree for …/x does not exist" (at
    // x's type), AccessDeniedException (at x).
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = empty_groups(&staged, head);
    let cut = create("user", "cut", Some("/home/users😀abc"));
    let user = "/home/users/?abc/cutcutcutcutcutcutcut";
    let outcome = |count: usize| -> (String, String) {
        let mut lines = vec![cut.clone()];
        lines.extend(flushing(count));
        lines.push(
            r#"{"op":"set-authorizable-property","id":"cut","property":"x/y/p","value":{"type":"String","value":"v"}}"#
                .to_owned(),
        );
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        let (rule, _, details) = refused(run(&staged, head, &refs));
        (rule.to_owned(), details)
    };
    // Here the operation's first counted write is the 10001st after 9988
    // property writes: one count earlier the flush comes before the call,
    // and from 9984 on it comes at p or not at all.
    let api = |details: String| ("R-um-api".to_owned(), details);
    let expected = [
        (
            9_989,
            api(
                "IllegalStateException: Authorizable cut: underlying tree has been disconnected."
                    .to_owned(),
            ),
        ),
        (9_988, api("AccessDeniedException".to_owned())),
        (
            9_987,
            api(format!(
                "IllegalStateException: The tree for {user}/x does not exist"
            )),
        ),
        (9_986, api("AccessDeniedException".to_owned())),
        (
            9_985,
            api(format!(
                "RepositoryException: Node at {user}/x/y has no primary type."
            )),
        ),
    ];
    for (count, outcome_expected) in expected {
        assert_eq!(outcome(count), outcome_expected, "{count} writes before");
    }
    for count in [9_984, 9_983] {
        let (rule, details) = outcome(count);
        assert_eq!(rule, "TypeEditor", "{count} writes before");
        assert!(details.starts_with("constraint 21"), "{details}");
    }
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
/// A users root of 43 children (a branch map) holding a committed `?abc`
/// folder (with `keep` below it when `keep`), and the batch lines that
/// cut a folder, flush, and shrink the root to one leaf: 30 removals.
pub(super) fn merged_leaf(
    staged: &StagedSegments<'_>,
    head: crate::segment::record::RecordIdentifier,
    keep: bool,
    lines: &[String],
) -> (crate::segment::record::RecordIdentifier, Vec<String>) {
    let mut head = bootstrap(staged, head);
    let folder = Node::typed("rep:AuthorizableFolder");
    let folders: Vec<String> = (0..40).map(|index| format!("f{index:02}")).collect();
    for name in &folders {
        head = grafted(staged, head, "/home/users", name, &folder);
    }
    let genuine = if keep {
        folder.clone().child("keep", folder.clone())
    } else {
        folder
    };
    head = grafted(staged, head, "/home/users", "?abc", &genuine);
    let mut batch = lines.to_vec();
    batch.extend(
        folders[..30]
            .iter()
            .map(|name| format!(r#"{{"op":"remove-node","path":"/home/users/{name}"}}"#)),
    );
    (head, batch)
}

#[test]
fn entries_of_one_name_merged_into_a_leaf_order_a_stored_value_first() {
    // A branch map's buckets merged into one leaf (`writeMapBucket`, the
    // size back to 32 or fewer) are rehashed from their stored keys: the
    // cut folder, written under the Java string's hash in one bucket, and
    // the committed "?abc" in another become two entries of one hash and
    // one key. `MapEntry.compareTo` orders them by their values' record
    // identifiers, which Oak's random segment identifiers decide; froe
    // writes the cut folder's into segments drawn after the committed
    // one's, so "?abc" finds the committed folder and `VersionEditor`
    // mirrors the cut user into it: OakConstraint0021 on the empty
    // `rep:User`. Observed in the image (JspRun TIE1-TIE6, the same batch
    // with `add-node`d folders): "OakConstraint0021:
    // /home/users/?abc/cut[[rep:User]]" every time.
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let (head, lines) = merged_leaf(
        &staged,
        head,
        false,
        &[
            create("user", "cut", Some("/home/users😀abc")),
            create("user", "plain", None),
        ],
    );
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let (rule, path, details) = refused(run(&staged, head, &refs));
    assert_eq!(
        (rule, path.as_str()),
        ("TypeEditor", "/home/users/?abc/cutcutcutcutcutcutcut")
    );
    assert!(details.starts_with("constraint 21"), "{details}");
}

#[test]
fn a_merged_leaf_keeps_both_entries_in_record_order() {
    // The cut folder emptied before the lookup's flush mirrors nothing:
    // the save keeps both `?abc` entries under one hash, the committed
    // folder's value first, and "?abc" finds it (JspRun TIES2: saved, the
    // lookup finding `[keep]`; Oak's other draw, TIES1, puts the new value
    // first and refuses).
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let (head, lines) = merged_leaf(
        &staged,
        head,
        true,
        &[
            create("user", "cut", Some("/home/users😀abc")),
            r#"{"op":"remove-authorizable","id":"cut"}"#.to_owned(),
            create("user", "plain", None),
        ],
    );
    let committed = node(&staged, head, "/home/users/?abc")
        .unwrap()
        .record_identifier();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let (_, after) = apply(&staged, head, &refs);
    let names = children(&staged, after, "/home/users");
    assert_eq!(names.iter().filter(|name| *name == "?abc").count(), 2);
    assert!(exists(&staged, after, "/home/users/?abc/keep"));
    let users = node(&staged, after, "/home/users").unwrap();
    let layout = map_layout(&staged, users.child_map_identifier().unwrap()).unwrap();
    let MapLayout::Leaf { entries, .. } = layout else {
        panic!("the merged root is one leaf: {layout:?}");
    };
    let tied: Vec<_> = entries.iter().filter(|(name, ..)| name == "?abc").collect();
    assert_eq!(tied.len(), 2);
    assert_eq!(tied[0].1, map_entry_hash("?abc"));
    assert_eq!(tied[1].1, map_entry_hash("?abc"));
    assert_eq!(tied[0].2, committed);
    assert_eq!(
        tied[0].2.oak_order(&tied[1].2),
        std::cmp::Ordering::Less,
        "the committed value's record orders first"
    );
}

#[test]
fn a_flushed_cut_is_found_only_when_the_commit_rebuilds_the_leaf() {
    // JspRun F1/F2/F3 (a groups root of the folders `x` and `y`, a leaf
    // map): the second creation's lookup flushes the root, the cut folder
    // stored under the Java string's hash. A second group in a new folder
    // makes the commit rebuild the leaf, which finds the cut folder as
    // "?abc": saved. One in an existing folder changes one child, a diff
    // record over the flushed leaf, so nothing finds the cut folder and
    // `VersionEditor` mirrors it into an empty "?abc": OakConstraint0021.
    // Where the default intermediate path lands depends on the random node
    // name, so Oak's outcome follows that draw.
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let mut head = empty_groups(&staged, head);
    let folder = Node::typed("rep:AuthorizableFolder");
    for name in ["x", "y"] {
        head = grafted(&staged, head, "/home/groups", name, &folder);
    }
    let cut = create("group", "cut3", Some("/home/groups😀abc"));
    let (rule, path, details) = refused(run(
        &staged,
        head,
        &[&cut, &create("group", "cut4", Some("/home/groups/x"))],
    ));
    assert_eq!((rule, path.as_str()), ("TypeEditor", "/home/groups/?abc"));
    assert!(details.starts_with("constraint 21"), "{details}");
    let (batch, after) = apply(
        &staged,
        head,
        &[&cut, &create("group", "cut4", Some("/home/groups/z"))],
    );
    assert_eq!(batch.users.len(), 2);
    assert_eq!(
        children(&staged, after, "/home/groups/?abc"),
        ["cut3cut3cut3cut3cut3c"]
    );
}

#[test]
fn values_generated_below_a_cut_folder_name_its_stored_form_and_replay() {
    // The generated values of a creation below a cut folder name their
    // path as Oak's store does, `?` for the lone surrogate: the log parses
    // back as `--generated` pins, and the replay lands where the first run
    // did.
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let mut head = empty_groups(&staged, head);
    let folder = Node::typed("rep:AuthorizableFolder");
    for name in ["x", "y"] {
        head = grafted(&staged, head, "/home/groups", name, &folder);
    }
    let lines = [
        r#"{"op":"create-group","id":"cut3","intermediatePath":"/home/groups😀abc"}"#,
        r#"{"op":"create-group","id":"cut4","intermediatePath":"/home/groups/z"}"#,
    ];
    let (first, _) = apply(&staged, head, &lines);
    let cut = first.users[0].path.clone();
    assert!(cut.starts_with("/home/groups/?abc/"), "{cut}");
    let mut text = String::new();
    for value in &first.generated {
        use std::fmt::Write as _;
        let _ = writeln!(
            text,
            "{{\"path\":\"{}\",\"property\":\"{}\",\"kind\":\"{}\",\"value\":\"{}\"}}",
            value.path.as_str(),
            value.property,
            value.kind.name(),
            value.value
        );
    }
    assert!(text.contains(&format!("\"path\":\"{cut}\"")), "{text}");
    let pins = crate::writer::content_edit::parse_generated(std::io::Cursor::new(text)).unwrap();
    assert_eq!(pins, first.generated);
    let again = super::creation::replay(&staged, head, &lines, &pins).unwrap();
    assert_eq!(again.generated, first.generated);
    assert_eq!(again.users[0].path, cut);
}
