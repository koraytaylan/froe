//! A later batch over a users root that stores two entries of one key
//! (`writer::oak_map_update`): the cut folder emptied before a lookup's
//! flush and the committed `?abc` holding `keep`, merged into one leaf
//! (`java_names::a_merged_leaf_keeps_both_entries_in_record_order`). Every
//! expectation was observed in the pinned image (Oak 1.90.0, `JspRun`
//! D1–D6: the same three batches, `add-node`d folders): Oak keeps both
//! entries where it writes a diff record over the map, and keeps the later
//! one — the emptied cut folder — where it rebuilds the leaf.

use crate::content::map::{MapLayout, map_layout};
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::pipeline::StagedSegments;
use crate::writer::content_edit::system::tests::node;

use super::java_names::{create, merged_leaf};
use super::{apply, children, exists, initial, run};
use crate::content::template::ChildNodeArity;
use crate::writer::content_edit::problem::{EditError, EditProblem, EditResult};

/// The users root after the batch that stores both `?abc` entries.
fn duplicated(staged: &StagedSegments<'_>, head: RecordIdentifier) -> RecordIdentifier {
    let (head, lines) = merged_leaf(
        staged,
        head,
        true,
        &[
            create("user", "cut", Some("/home/users😀abc")),
            r#"{"op":"remove-authorizable","id":"cut"}"#.to_owned(),
            create("user", "plain", None),
        ],
    );
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let (_, head) = apply(staged, head, &refs);
    assert_eq!(namesakes(staged, head), 2);
    assert_eq!(children(staged, head, "/home/users/?abc"), ["keep"]);
    head
}

/// The `?abc` entries of the users root.
fn namesakes(staged: &StagedSegments<'_>, head: RecordIdentifier) -> usize {
    children(staged, head, "/home/users")
        .iter()
        .filter(|name| *name == "?abc")
        .count()
}

/// The users root after `lines` over the duplicated store: its `?abc`
/// entries, the children of the one `?abc` finds, and whether
/// `?abc/keep/x` exists.
fn after(lines: &[&str]) -> (usize, Vec<String>, bool) {
    after_with_record(lines).0
}

/// [`after`], and whether the root's map is a diff record (what Oak
/// writes for one changed child of a stored map).
fn after_with_record(lines: &[&str]) -> ((usize, Vec<String>, bool), bool) {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = duplicated(&staged, head);
    let (_, head) = apply(&staged, head, lines);
    let mut found = if exists(&staged, head, "/home/users/?abc") {
        children(&staged, head, "/home/users/?abc")
    } else {
        Vec::new()
    };
    found.sort();
    let users = node(&staged, head, "/home/users").unwrap();
    let diff = matches!(
        map_layout(&staged, users.child_map_identifier().unwrap()).unwrap(),
        MapLayout::Diff { .. }
    );
    (
        (
            namesakes(&staged, head),
            found,
            exists(&staged, head, "/home/users/?abc/keep/x"),
        ),
        diff,
    )
}

const FOLDER: &str = r#""primaryType":"rep:AuthorizableFolder""#;

#[test]
fn a_rebuilt_leaf_keeps_the_later_of_two_entries_of_one_key() {
    // D1: a creation adds its folder to the root's leaf, which Oak
    // rebuilds keyed by name: the emptied cut folder replaces the
    // committed one, `keep` and all.
    let line = create("user", "other", None);
    assert_eq!(after_with_record(&[&line]), ((1, Vec::new(), false), false));
    // D5: so does any added child.
    let line = format!(r#"{{"op":"add-node","path":"/home/users/n1",{FOLDER}}}"#);
    assert_eq!(after(&[&line]), (1, Vec::new(), false));
}

#[test]
fn a_single_change_writes_a_diff_that_keeps_both_entries() {
    // D2: the found `?abc` changed below: a diff record over the map.
    let line = format!(r#"{{"op":"add-node","path":"/home/users/?abc/keep/x",{FOLDER}}}"#);
    assert_eq!(
        after_with_record(&[&line]),
        ((2, vec!["keep".to_owned()], true), true)
    );
    // D4: another child changed: a diff record too.
    let line = format!(r#"{{"op":"add-node","path":"/home/users/f35/x",{FOLDER}}}"#);
    assert_eq!(after(&[&line]), (2, vec!["keep".to_owned()], false));
}

#[test]
fn a_changed_entry_in_a_rebuilt_leaf_replaces_both() {
    // D6: the changed `?abc` is put last, over both stored entries.
    let changed = format!(r#"{{"op":"add-node","path":"/home/users/?abc/keep/x",{FOLDER}}}"#);
    let added = format!(r#"{{"op":"add-node","path":"/home/users/n1",{FOLDER}}}"#);
    assert_eq!(
        after(&[&changed, &added]),
        (1, vec!["keep".to_owned()], true)
    );
}

#[test]
fn a_creation_below_the_found_entry_keeps_both_until_a_rebuild() {
    // D7: a user created in the found `?abc` (its lookup flushes): one
    // changed child, a diff record over the map.
    let line = create("user", "u7", Some("/home/users/?abc"));
    let u7: String = "u7".repeat(11).chars().take(21).collect();
    assert_eq!(after(&[&line]), (2, vec!["keep".to_owned(), u7], false));
    // D8: and a second user in a new folder: the leaf is rebuilt, the
    // changed `?abc` put over both.
    let first = create("user", "u8", Some("/home/users/?abc"));
    let second = create("user", "u9", None);
    let u8: String = "u8".repeat(11).chars().take(21).collect();
    assert_eq!(
        after(&[&first, &second]),
        (1, vec!["keep".to_owned(), u8], false)
    );
}

#[test]
fn a_creation_in_another_folder_keeps_both_entries() {
    // D9: a user created in the existing folder `p` (the batch's flushes
    // and the save each change only `p`): diff records, both `?abc` kept.
    let line = create("user", "u10", Some("/home/users/p"));
    assert_eq!(
        after_with_record(&[&line]),
        ((2, vec!["keep".to_owned()], false), true)
    );
}

#[test]
fn removing_the_name_removes_both_entries() {
    // D3.
    assert_eq!(
        after(&[r#"{"op":"remove-node","path":"/home/users/?abc"}"#]),
        (0, Vec::new(), false)
    );
}

/// The users root after removing every distinct child name but `kept`:
/// its children, and whether it stores them in a map (a child count of 2
/// or more) rather than in the template.
fn emptied(kept: &[&str]) -> EditResult<(Vec<String>, bool)> {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = duplicated(&staged, head);
    let mut names = children(&staged, head, "/home/users");
    names.sort();
    names.dedup();
    let lines: Vec<String> = names
        .iter()
        .filter(|name| !kept.contains(&name.as_str()))
        .map(|name| format!(r#"{{"op":"remove-node","path":"/home/users/{name}"}}"#))
        .collect();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let batch = run(&staged, head, &refs)?;
    let head = batch.head_after.unwrap_or(head);
    let users = node(&staged, head, "/home/users").unwrap();
    Ok((
        children(&staged, head, "/home/users"),
        users.template().unwrap().child_arity == ChildNodeArity::Many,
    ))
}

#[test]
fn the_child_count_counts_both_entries_of_one_key() {
    // `ModifiedNodeState.getChildNodeCount`: the stored map's size, both
    // entries counted, less one per removed name. JspRun E7 (a groups
    // root): `?abc` and every name but one removed counts 2, so Oak writes
    // a map of that one entry, not the template. Here the one is `a`,
    // which holds the admin user, so the batch cannot remove it.
    assert_eq!(emptied(&["a"]).unwrap(), (vec!["a".to_owned()], true));
    // E6: `?abc` kept: its two entries count 2, and the rebuilt leaf keeps
    // the later, emptied cut folder.
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let head = duplicated(&staged, head);
    let mut names = children(&staged, head, "/home/users");
    names.retain(|name| name != "a" && name != "?abc");
    let lines: Vec<String> = names
        .iter()
        .map(|name| format!(r#"{{"op":"remove-node","path":"/home/users/{name}"}}"#))
        .collect();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let (_, head) = apply(&staged, head, &refs);
    let mut names = children(&staged, head, "/home/users");
    names.sort();
    assert_eq!(names, ["?abc", "a"]);
    assert_eq!(
        children(&staged, head, "/home/users/?abc"),
        Vec::<String>::new()
    );
}

#[test]
fn a_child_count_of_one_without_a_name_fails_as_oak_does() {
    // E5: every name removed counts 1, and `Template` takes the first of
    // no child names: `java.util.NoSuchElementException` out of the
    // segment writer fails the commit.
    match emptied(&[]) {
        Err(EditError::Refused {
            problem:
                EditProblem::Refused {
                    rule,
                    path,
                    details,
                },
            ..
        }) => assert_eq!(
            (rule, path.as_str(), details.as_str()),
            (
                "NoSuchElementException",
                "/home/users",
                "java.util.NoSuchElementException"
            )
        ),
        Err(other) => panic!("expected a rule's refusal, got {other}"),
        Ok(result) => panic!("expected a refusal, got {result:?}"),
    }
}

/// The users root after the batch that stores both `?abc` entries with
/// `more` appended to it: the child count of each `?abc` entry, the found
/// one's children,
/// and whether its map is a diff record.
fn in_one_batch(more: &[String]) -> EditResult<(Vec<usize>, Vec<String>, bool)> {
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let (head, mut lines) = merged_leaf(
        &staged,
        head,
        true,
        &[
            create("user", "cut", Some("/home/users😀abc")),
            r#"{"op":"remove-authorizable","id":"cut"}"#.to_owned(),
            create("user", "plain", None),
        ],
    );
    lines.extend(more.iter().cloned());
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let batch = run(&staged, head, &refs)?;
    let head = batch.head_after.unwrap_or(head);
    let mut found = children(&staged, head, "/home/users/?abc");
    found.sort();
    let users = node(&staged, head, "/home/users").unwrap();
    let diff = matches!(
        map_layout(&staged, users.child_map_identifier().unwrap()).unwrap(),
        MapLayout::Diff { .. }
    );
    let entries: Vec<usize> = users
        .child_node_entries()
        .unwrap()
        .into_iter()
        .filter(|(name, _)| name == "?abc")
        .map(|(_, entry)| entry.child_node_entries().unwrap().len())
        .collect();
    Ok((entries, found, diff))
}

#[test]
fn a_diff_over_the_merged_leaf_replaces_only_the_found_entry() {
    // JspRun S1/S3: users created in the found `?abc` after the lookup's
    // flush merged both entries into one leaf, in the same batch: the
    // root is a diff over that leaf, which replaces only the entry
    // `getEntry` found; the emptied cut folder stays beside it.
    let u7: String = "u7".repeat(11).chars().take(21).collect();
    let u8: String = "u8".repeat(11).chars().take(21).collect();
    let one = [create("user", "u7", Some("/home/users/?abc"))];
    assert_eq!(
        in_one_batch(&one).unwrap(),
        (vec![2, 0], vec!["keep".to_owned(), u7.clone()], true)
    );
    let two = [
        create("user", "u7", Some("/home/users/?abc")),
        create("user", "u8", Some("/home/users/?abc")),
    ];
    assert_eq!(
        in_one_batch(&two).unwrap(),
        (vec![3, 0], vec!["keep".to_owned(), u7, u8], true)
    );
}

#[test]
fn a_later_rebuild_puts_the_diff_entry_over_both() {
    // JspRun S4: the S1 store, then a folder added: Oak unwraps the diff
    // and puts its entry, the found `?abc`, last in the rebuilt leaf, so
    // it replaces the emptied cut folder.
    let (segments, head) = initial();
    let staged = StagedSegments::new(&segments);
    let (head, mut lines) = merged_leaf(
        &staged,
        head,
        true,
        &[
            create("user", "cut", Some("/home/users😀abc")),
            r#"{"op":"remove-authorizable","id":"cut"}"#.to_owned(),
            create("user", "plain", None),
        ],
    );
    lines.push(create("user", "u7", Some("/home/users/?abc")));
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let (_, head) = apply(&staged, head, &refs);
    let line = format!(r#"{{"op":"add-node","path":"/home/users/n1",{FOLDER}}}"#);
    let (_, head) = apply(&staged, head, &[&line]);
    let u7: String = "u7".repeat(11).chars().take(21).collect();
    let mut found = children(&staged, head, "/home/users/?abc");
    found.sort();
    assert_eq!(
        (namesakes(&staged, head), found),
        (1, vec!["keep".to_owned(), u7])
    );
}

#[test]
fn a_change_below_a_namesake_the_merge_leaves_unfound_is_mirrored() {
    // JspRun S2: `?abc/keep/x` added in the batch that merges both entries
    // (no lookup flushes after it): the commit's write merges them, the
    // changed `?abc` is not the one its name finds, and `VersionEditor`
    // mirrors `keep` into the found one as an empty node, typed by default
    // `rep:User`.
    let line = format!(r#"{{"op":"add-node","path":"/home/users/?abc/keep/x",{FOLDER}}}"#);
    let (rule, path, details) = match in_one_batch(&[line]) {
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
        Ok(result) => panic!("expected a refusal, got {result:?}"),
    };
    assert_eq!(
        (rule, path.as_str()),
        ("TypeEditor", "/home/users/?abc/keep")
    );
    assert!(details.starts_with("constraint 21"), "{details}");
}
