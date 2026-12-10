//! `add-members` and `remove-members` (`write-user-management.md` §3).

use std::collections::BTreeSet;

use crate::content::property::PropertyType;
use crate::java_hash::spread_hash;
use crate::writer::content_edit::fixture::Node;
use crate::writer::content_edit::pipeline::StagedSegments;
use crate::writer::content_edit::system::tests::node;
use crate::writer::content_edit::users::content_identifier;

use super::{
    INTEROP_GROUP, INTEROP_GROUP_PATH, apply, bootstrap, children, events, initial, texts,
};

/// An `add-members` or `remove-members` line.
fn members_line(op: &str, group: &str, members: &[&str]) -> String {
    let members: Vec<String> = members
        .iter()
        .map(|member| format!("\"{member}\""))
        .collect();
    format!(
        r#"{{"op":"{op}","group":"{group}","members":[{}]}}"#,
        members.join(",")
    )
}

#[test]
fn members_are_weak_references_in_hash_map_order() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let ids = ["alice", "bob", "carol", "dave", "erin"];
    let mut line_ids = ids.to_vec();
    line_ids.push(INTEROP_GROUP);
    let (batch, head) = apply(
        &staged,
        head,
        &[&members_line("add-members", INTEROP_GROUP, &line_ids)],
    );
    // The group's own ID stays failed; the others need not exist.
    assert_eq!(
        events(&batch),
        [format!(
            "members-not-added {INTEROP_GROUP} {INTEROP_GROUP_PATH} {INTEROP_GROUP}"
        )]
    );
    // `new HashMap<>(1 + (int) (6 / 0.75f))`: 16 buckets, none resized.
    let mut expected: Vec<(i32, usize, String)> = ids
        .iter()
        .enumerate()
        .map(|(position, id)| {
            let key = content_identifier(id);
            (spread_hash(&key) & 15, position, key)
        })
        .collect();
    expected.sort();
    let expected: Vec<String> = expected.into_iter().map(|(_, _, key)| key).collect();
    assert_eq!(
        texts(&staged, head, INTEROP_GROUP_PATH, "rep:members"),
        expected
    );
    let property = node(&staged, head, INTEROP_GROUP_PATH)
        .unwrap()
        .property("rep:members")
        .unwrap()
        .unwrap();
    assert_eq!(property.property_type, PropertyType::WeakReference);

    // Already a member: failed, nothing written. Removing a non-member:
    // failed; the rest of the values keep their order.
    let (batch, after) = apply(
        &staged,
        head,
        &[
            &members_line("add-members", INTEROP_GROUP, &["bob"]),
            &members_line("remove-members", INTEROP_GROUP, &["carol", "nobody"]),
        ],
    );
    assert_eq!(
        events(&batch),
        [
            format!("members-not-added {INTEROP_GROUP} {INTEROP_GROUP_PATH} bob"),
            format!("members-not-removed {INTEROP_GROUP} {INTEROP_GROUP_PATH} nobody"),
        ]
    );
    let carol = content_identifier("carol");
    let remaining: Vec<String> = expected
        .iter()
        .filter(|key| **key != carol)
        .cloned()
        .collect();
    assert_eq!(
        texts(&staged, after, INTEROP_GROUP_PATH, "rep:members"),
        remaining
    );

    // Removing every member removes the property from the group node.
    let (_, emptied) = apply(
        &staged,
        head,
        &[&members_line("remove-members", INTEROP_GROUP, &ids)],
    );
    assert!(texts(&staged, emptied, INTEROP_GROUP_PATH, "rep:members").is_empty());
}

#[test]
fn more_than_a_hundred_members_overflow_into_the_members_list() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let ids: Vec<String> = (0..150).map(|number| format!("member-{number}")).collect();
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    let (batch, head) = apply(
        &staged,
        head,
        &[&members_line("add-members", INTEROP_GROUP, &refs)],
    );
    assert!(batch.users.is_empty());
    let on_group = texts(&staged, head, INTEROP_GROUP_PATH, "rep:members");
    assert_eq!(on_group.len(), 100);
    let list = format!("{INTEROP_GROUP_PATH}/rep:membersList");
    assert_eq!(
        texts(&staged, head, &list, "jcr:primaryType"),
        ["rep:MemberReferencesList"]
    );
    assert_eq!(children(&staged, head, &list), ["0"]);
    let overflow = texts(&staged, head, &format!("{list}/0"), "rep:members");
    assert_eq!(overflow.len(), 50);
    let all: BTreeSet<String> = on_group.iter().chain(&overflow).cloned().collect();
    let expected: BTreeSet<String> = ids.iter().map(|id| content_identifier(id)).collect();
    assert_eq!(all, expected);

    // The next member goes to the overflow node, the one with fewest.
    let (_, added) = apply(
        &staged,
        head,
        &[&members_line("add-members", INTEROP_GROUP, &["late"])],
    );
    let overflow_after = texts(&staged, added, &format!("{list}/0"), "rep:members");
    assert_eq!(overflow_after.len(), 51);
    assert_eq!(overflow_after.last(), Some(&content_identifier("late")));

    // An emptied overflow node is removed; the list stays.
    let overflowed: Vec<&str> = ids
        .iter()
        .filter(|id| overflow.contains(&content_identifier(id)))
        .map(String::as_str)
        .collect();
    let (_, removed) = apply(
        &staged,
        head,
        &[&members_line("remove-members", INTEROP_GROUP, &overflowed)],
    );
    assert!(children(&staged, removed, &list).is_empty());
    assert_eq!(
        texts(&staged, removed, INTEROP_GROUP_PATH, "rep:members").len(),
        100
    );
}

#[test]
fn the_everyone_group_takes_no_members() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let (batch, head) = apply(
        &staged,
        head,
        &[
            r#"{"op":"create-group","id":"all","principal":"everyone","nodeName":"everyoneeveryoneevery"}"#,
            &members_line("add-members", "all", &["alice", "alice", "bob"]),
        ],
    );
    let path = "/home/groups/e/everyoneeveryoneevery";
    assert_eq!(
        events(&batch)[1],
        format!("members-not-added all {path} alice,bob")
    );
    assert!(texts(&staged, head, path, "rep:members").is_empty());
}

#[test]
fn a_tie_between_overflow_nodes_the_session_reordered_is_refused() {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let keys = |prefix: &str, count: usize| -> Vec<String> {
        (0..count)
            .map(|number| content_identifier(&format!("{prefix}{number}")))
            .collect()
    };
    let references = |keys: &[String]| -> Node {
        let refs: Vec<&str> = keys.iter().map(String::as_str).collect();
        Node::typed("rep:MemberReferences").multiple(
            "rep:members",
            PropertyType::WeakReference,
            &refs,
        )
    };
    let on_group = keys("g", 100);
    let group_refs: Vec<&str> = on_group.iter().map(String::as_str).collect();
    let group = super::authorizable("rep:Group", "tied", "tied")
        .multiple("rep:members", PropertyType::WeakReference, &group_refs)
        .child(
            "rep:membersList",
            Node::typed("rep:MemberReferencesList")
                .child("0", references(&keys("a", 99)))
                .child("1", references(&keys("b", 99))),
        );
    // Created, so the `uuid` index finds it; then given its members.
    let (_, head) = apply(
        &staged,
        head,
        &[r#"{"op":"create-group","id":"tied","nodeName":"tiedtiedtiedtiedtiedt"}"#],
    );
    let head = super::grafted(
        &staged,
        head,
        "/home/groups/t",
        "tiedtiedtiedtiedtiedt",
        &group,
    );
    // Stored order breaks the tie.
    apply(
        &staged,
        head,
        &[&members_line("add-members", "tied", &["new"])],
    );
    let (rule, _) = super::refusal(super::run(
        &staged,
        head,
        &[
            &members_line("remove-members", "tied", &["a0"]),
            &members_line("remove-members", "tied", &["b0"]),
            &members_line("add-members", "tied", &["new"]),
        ],
    ));
    assert_eq!(rule, "R-um-member-tiebreak");
}

/// **R-um-hash-order**: member IDs whose content identifiers put nine
/// keys in one bucket of `updateMembers`' `HashMap` (128 buckets for 60
/// IDs), which Java turns into a tree bin whose order froe does not
/// reproduce.
#[test]
fn members_that_would_treeify_a_bucket_are_refused() {
    const MEMBERS: usize = 60;
    const BUCKETS: i32 = 128;
    let bucket = |id: &str| spread_hash(&content_identifier(id)) & (BUCKETS - 1);
    let pool: Vec<String> = (0..4000).map(|number| format!("m{number}")).collect();
    let crowded = (0..BUCKETS)
        .find(|candidate| pool.iter().filter(|id| bucket(id) == *candidate).count() >= 9)
        .expect("some bucket holds nine of the pool");
    let mut ids: Vec<&str> = pool
        .iter()
        .filter(|id| bucket(id) == crowded)
        .take(9)
        .map(String::as_str)
        .collect();
    let mut used = BTreeSet::from([crowded]);
    for id in &pool {
        if ids.len() == MEMBERS {
            break;
        }
        if used.insert(bucket(id)) {
            ids.push(id);
        }
    }
    assert_eq!(ids.len(), MEMBERS);
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let (rule, _) = super::refusal(super::run(
        &staged,
        head,
        &[&members_line("add-members", INTEROP_GROUP, &ids)],
    ));
    assert_eq!(rule, "R-um-hash-order");
}
