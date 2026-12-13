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
    assert_eq!(
        texts(&staged, emptied, INTEROP_GROUP_PATH, "rep:members"),
        Vec::<String>::new()
    );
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
    assert_eq!(batch.users, Vec::new());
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
    assert_eq!(children(&staged, removed, &list), Vec::<String>::new());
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
    assert_eq!(
        texts(&staged, head, path, "rep:members"),
        Vec::<String>::new()
    );
}

/// `MembershipWriter.addMembers` visits `rep:membersList` in
/// `getChildren()` order, the session builder's: of two nodes tied at 98
/// values the first in that order takes the new member. A group looked up
/// by ID is found by a query, which flushes the root first, so what the
/// batch touched before no longer counts.
#[test]
fn a_tie_between_overflow_nodes_follows_the_session_child_order() {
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
                .child("1", references(&keys("b", 98))),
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
    let list = "/home/groups/t/tiedtiedtiedtiedtiedt/rep:membersList";
    // Stored order, no tie: `1` holds fewer.
    let (_, stored) = apply(
        &staged,
        head,
        &[&members_line("add-members", "tied", &["new"])],
    );
    let second = texts(&staged, stored, &format!("{list}/1"), "rep:members");
    assert_eq!(second.last(), Some(&content_identifier("new")));
    // The removal touches `0` (and the group node), but the next
    // operation's `getAuthorizable("tied")` is a query, which flushes the
    // root and drops what the builder touched: `getChildren()` yields the
    // stored order again, and of the two tied at 98 `0` takes the member
    // (observed in the image: plain Oak 1.90.0 with `importBehavior`
    // `besteffort`, JspRun T1 — `0` ends with 99 values and the new one).
    let (batch, after) = apply(
        &staged,
        head,
        &[
            &members_line("remove-members", "tied", &["a0"]),
            &members_line("add-members", "tied", &["new"]),
        ],
    );
    assert_eq!(batch.users, Vec::new());
    let first = texts(&staged, after, &format!("{list}/0"), "rep:members");
    let second = texts(&staged, after, &format!("{list}/1"), "rep:members");
    assert_eq!(first[..98], keys("a", 99)[1..]);
    assert_eq!(first.last(), Some(&content_identifier("new")));
    assert_eq!(second.len(), 98);
    // Each lookup flushes again: the stored order puts `0` first.
    let (_, both) = apply(
        &staged,
        head,
        &[
            &members_line("remove-members", "tied", &["a0", "b0"]),
            &members_line("remove-members", "tied", &["a1"]),
            &members_line("add-members", "tied", &["new"]),
        ],
    );
    let first = texts(&staged, both, &format!("{list}/0"), "rep:members");
    let second = texts(&staged, both, &format!("{list}/1"), "rep:members");
    assert_eq!(first.len(), 98);
    assert_eq!(first.last(), Some(&content_identifier("new")));
    assert_eq!(second.len(), 97);
}

/// The positions in `ids` of the content identifiers `values`.
fn positions(ids: &[&str], values: &[String]) -> Vec<usize> {
    values
        .iter()
        .map(|value| {
            ids.iter()
                .position(|id| content_identifier(id) == *value)
                .expect("a named member")
        })
        .collect()
}

/// Member IDs `m0`, `m1`, … of which `crowded` share one bucket of
/// `buckets` (the lowest bucket holding that many of the first 4000),
/// followed by IDs each in a bucket of its own until there are `count`.
fn colliding_members(count: usize, crowded: usize, buckets: i32) -> Vec<String> {
    let bucket = |id: &str| spread_hash(&content_identifier(id)) & (buckets - 1);
    let pool: Vec<String> = (0..4000).map(|number| format!("m{number}")).collect();
    let target = (0..buckets)
        .find(|candidate| pool.iter().filter(|id| bucket(id) == *candidate).count() >= crowded)
        .expect("some bucket holds enough of the pool");
    let mut ids: Vec<String> = pool
        .iter()
        .filter(|id| bucket(id) == target)
        .take(crowded)
        .cloned()
        .collect();
    let mut used = BTreeSet::from([target]);
    for id in &pool {
        if ids.len() == count {
            break;
        }
        if used.insert(bucket(id)) {
            ids.push(id.clone());
        }
    }
    assert_eq!(ids.len(), count);
    ids
}

/// Nine of sixty member IDs share a bucket of `updateMembers`' `HashMap`
/// (128 buckets for 60 IDs), which Java turns into a tree bin: the values
/// follow its links — the balanced root first, later entries after their
/// tree parents. The expected order is what the pinned image's JDK 21
/// iterated for the same `HashMap` (`MembershipWriter.addMembers`'s
/// `propertyBuilder.addValues(memberIds.keySet())`).
#[test]
fn members_that_treeify_a_bucket_follow_the_tree_bin_order() {
    let ids = colliding_members(60, 9, 128);
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let (_, head) = apply(
        &staged,
        head,
        &[&members_line("add-members", INTEROP_GROUP, &refs)],
    );
    let values = texts(&staged, head, INTEROP_GROUP_PATH, "rep:members");
    assert_eq!(positions(&refs, &values), TREE_BIN_SIXTY);
}

/// A hundred and fifty IDs, twelve sharing a bucket of 256: the
/// `HashMap` and the first overflow chunk's `HashSet` (which reaches 256
/// buckets at its 97th key) both hold a tree bin. The group node takes the
/// first hundred keys in `HashMap` order, each chunk in `HashSet` order;
/// the expected values are the image's JDK 21's.
#[test]
fn overflow_chunks_that_treeify_a_bucket_follow_the_tree_bin_order() {
    let ids = colliding_members(150, 12, 256);
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = bootstrap(&staged, head);
    let (_, head) = apply(
        &staged,
        head,
        &[&members_line("add-members", INTEROP_GROUP, &refs)],
    );
    let list = format!("{INTEROP_GROUP_PATH}/rep:membersList/0");
    let on_group = texts(&staged, head, INTEROP_GROUP_PATH, "rep:members");
    let overflow = texts(&staged, head, &list, "rep:members");
    assert_eq!(positions(&refs, &on_group), TREE_BIN_GROUP);
    assert_eq!(positions(&refs, &overflow), TREE_BIN_OVERFLOW);
}

// Printed by the pinned image's JDK 21.0.10 replaying `updateMembers` and
// `MembershipWriter.addMembers` over the same IDs (positions in `ids`).
#[rustfmt::skip]
const TREE_BIN_SIXTY: [usize; 60] = [1, 0, 2, 3, 4, 5, 6, 7, 8, 33, 19, 50, 22, 35, 25, 52, 39, 57, 29, 31, 48, 55, 11, 43, 23, 26, 9, 56, 38, 37, 40, 42, 17, 12, 47, 46, 44, 45, 16, 59, 20, 54, 58, 18, 34, 36, 14, 49, 15, 24, 41, 51, 21, 32, 13, 27, 30, 28, 10, 53];
#[rustfmt::skip]
const TREE_BIN_GROUP: [usize; 100] = [7, 1, 0, 8, 9, 2, 3, 4, 5, 11, 6, 10, 129, 56, 77, 132, 39, 78, 102, 128, 135, 94, 50, 88, 138, 53, 98, 71, 14, 146, 26, 86, 104, 92, 65, 142, 89, 96, 87, 44, 108, 121, 20, 103, 63, 51, 93, 90, 111, 49, 107, 105, 99, 68, 126, 23, 62, 21, 70, 116, 38, 134, 17, 130, 119, 61, 27, 84, 45, 82, 117, 123, 55, 125, 30, 112, 118, 33, 37, 76, 122, 110, 60, 106, 114, 140, 139, 36, 22, 83, 25, 124, 145, 115, 28, 59, 43, 66, 100, 32];
#[rustfmt::skip]
const TREE_BIN_OVERFLOW: [usize; 50] = [72, 34, 64, 57, 47, 85, 109, 29, 113, 12, 127, 42, 101, 41, 91, 143, 75, 69, 46, 15, 52, 48, 131, 19, 141, 80, 133, 97, 67, 136, 147, 144, 95, 73, 40, 149, 54, 81, 18, 58, 79, 24, 35, 16, 120, 137, 148, 31, 13, 74];
